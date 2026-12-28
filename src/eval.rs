//! Expression evaluation, tail calls, and resumable statement continuations.

use super::{
    Env, EvalError, FiberState, Frame, Lambda, LispContext, LispExp, LispVec,
    VARIABLE_DOCUMENTATION, bind_lambda_args, condition_matches, data_to_form, error_data,
    error_symbol, form_to_data, parse_lambda_params, push_binding, utils::is_reserved_binding_name,
};
use crate::base::resolve_function;
use crate::expansions;
#[cfg(feature = "native-kernels")]
use crate::kernel::native;
use crate::kernel::parse_kernel;
use crate::lispexp::canonical;
use crate::prepared::{self, Prepared};
use crate::store;
use std::{cell::Cell, collections::HashMap, sync::Arc};

/// Default of [`LispContext::eval_stack_budget`].
///
/// A step takes about 2 KB of stack in a release build and about 40 KB in a
/// debug build, hence the larger debug budget. Each leaves 512 KiB for the
/// host's frames and the deepest step: a release build fits the 1 MiB main
/// thread of Windows, a debug build the 2 MiB that Rust gives a new thread.
pub(crate) const DEFAULT_EVAL_STACK_BUDGET: usize = if cfg!(debug_assertions) {
    1536 * 1024
} else {
    512 * 1024
};

/// Stack that a thread started by `spawn` gets beyond the budget: the size
/// Rust gives a new thread, for the host's frames and the deepest step.
const SPAWN_STACK_RESERVE: usize = 2 * 1024 * 1024;

pub(crate) enum EvalStep<T: LispContext> {
    Done(LispExp<T>),
    TailCall(LispExp<T>, Arc<Env<T>>),
}

thread_local! {
    /// One-use permission to suspend the next evaluation on this thread.
    /// `eval_step` consumes it before evaluating subexpressions, preventing a
    /// statement's permission from leaking into an argument. Tail calls preserve it.
    static YIELD_PERMITTED: Cell<bool> = const { Cell::new(false) };

    static EVAL_DEPTH: Cell<usize> = const { Cell::new(0) };

    /// Stack position of the outermost active step, set when it starts.
    static EVAL_STACK_BASE: Cell<usize> = const { Cell::new(0) };

    /// Budget the outermost active step read from its context.
    static EVAL_STACK_BUDGET: Cell<usize> = const { Cell::new(0) };
}

/// One step of evaluation on this thread's native stack, for as long as it
/// lives: what bounds how deep they nest.
pub(crate) struct EvalDepthGuard;

impl EvalDepthGuard {
    pub(crate) fn enter<T: LispContext>(ctx: &T) -> Result<Self, EvalError<T>> {
        let here = stack_position();
        EVAL_DEPTH.with(|depth| {
            let current = depth.get();

            if current == 0 {
                EVAL_STACK_BASE.set(here);
                EVAL_STACK_BUDGET.set(ctx.eval_stack_budget());
            } else if EVAL_STACK_BASE.get().abs_diff(here) > EVAL_STACK_BUDGET.get() {
                return Err(EvalError::EvalDepthExceeded);
            }

            depth.set(current + 1);
            Ok(Self)
        })
    }
}

/// Where on this thread's native stack its budget ends, while a step is
/// active: the machine code of a kernel looks there, as `enter` does here.
#[cfg(feature = "native-kernels")]
pub(crate) fn stack_limit() -> usize {
    EVAL_STACK_BASE
        .get()
        .saturating_sub(EVAL_STACK_BUDGET.get())
}

/// Current position on the native stack: the address of a local.
fn stack_position() -> usize {
    let marker = 0u8;
    std::hint::black_box(std::ptr::from_ref(&marker)).addr()
}

impl Drop for EvalDepthGuard {
    fn drop(&mut self) {
        EVAL_DEPTH.with(|depth| {
            depth.set(depth.get() - 1);
        });
    }
}

/// Allow the next evaluation on this thread to suspend.
///
/// Only callers that can record a continuation may grant permission.
pub fn grant_yield_permission() {
    YIELD_PERMITTED.set(true);
}

/// Take the permission granted for this evaluation, leaving none for anything
/// nested inside it.
fn take_yield_permission() -> bool {
    YIELD_PERMITTED.replace(false)
}

/// Whether the next evaluation on this thread may suspend.
pub(crate) fn yield_is_permitted() -> bool {
    YIELD_PERMITTED.get()
}

/// Evaluate an expression in `env` using host services from `ctx`.
///
/// Nonconstant symbols resolve as variables; named calls resolve as special
/// forms, macros, or functions. Data cons lists are converted to code before
/// evaluation. Tail calls use a trampoline.
///
/// # Errors
///
/// Returns [`EvalError`] for invalid forms, failed lookups, rejected fuel charges,
/// callee failures, or non-local control transfers that escape their enclosing form.
///
/// Fuel is charged through [`LispContext::consume_fuel`]; this function does
/// not open or refill a metered scope. Failed calls may leave host backtrace
/// frames for the caller to report and clear.
pub fn eval<T: LispContext>(
    exp: &LispExp<T>,
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    // Most expressions are done in one step, on what the caller has: only a
    // tail call gives this function something to keep.
    let mut next_exp;
    let (mut current_exp, mut current_env) = (exp, env);
    loop {
        match eval_step(current_exp, current_env, ctx) {
            Ok(EvalStep::Done(result)) => return Ok(result),
            Ok(EvalStep::TailCall(exp, env)) => {
                next_exp = exp;
                (current_exp, current_env) = (&next_exp, env);
            }
            Err(error) => {
                note_error_origin(current_exp, &error, ctx);
                return Err(error);
            }
        }
    }
}

/// Report the nearest located form for a failure, innermost first.
///
/// Unlocated forms are skipped. Throws and yields are control transfers,
/// so they do not establish an error origin.
#[cold]
#[inline(never)]
fn note_error_origin<T: LispContext>(exp: &LispExp<T>, error: &EvalError<T>, ctx: &T) {
    match error {
        EvalError::Throw { .. } | EvalError::Yielded { .. } => {
            return;
        }
        _ => (),
    }
    if let LispExp::Form(form) = exp {
        if let Some(at) = ctx.source_map().and_then(|map| map.locate(form)) {
            ctx.note_error_origin(&at);
        }
    }
}

/// Record the source location of a failed call whose frame remains pushed.
/// Suspended calls have already popped their frame and are skipped.
#[cold]
#[inline(never)]
#[expect(
    dead_code,
    reason = "kept for the reserved `LispContext::note_call_site` hook, which the evaluator does not call yet"
)]
fn note_call_site<T: LispContext>(form: &Arc<LispVec<T>>, error: &EvalError<T>, ctx: &T) {
    if let EvalError::Yielded { .. } = error {
        return;
    }

    if let Some(at) = ctx.source_map().and_then(|map| map.locate(form)) {
        ctx.note_call_site(&at);
    }
}

fn eval_step<T: LispContext>(
    exp: &LispExp<T>,
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<EvalStep<T>, EvalError<T>> {
    let permitted = take_yield_permission();
    let _depth = EvalDepthGuard::enter(ctx)?;
    let step = eval_step_permitted(exp, env, ctx, permitted);

    // A tail call continues the same statement, so its yield permission carries over.
    if permitted && matches!(step, Ok(EvalStep::TailCall(..))) {
        grant_yield_permission();
    }

    step
}

/// Evaluate statements from `from`, recording a continuation if one yields.
///
/// `frame_at` records the next statement in a body or loop. Returns the last
/// value, or `carried` when there are no statements left.
fn run_statements<T: LispContext, F>(
    forms: &[LispExp<T>],
    from: usize,
    env: &Arc<Env<T>>,
    ctx: &T,
    permitted: bool,
    carried: LispExp<T>,
    frame_at: F,
) -> Result<LispExp<T>, EvalError<T>>
where
    F: Fn(usize) -> Frame<T>,
{
    // An empty outer block must preserve the value produced by resumed inner frames.
    let mut last = carried;
    for (index, form) in forms.iter().enumerate().skip(from) {
        // Not kept while the next one runs: `aset` copies a vector that
        // somebody else has.
        drop(std::mem::replace(&mut last, LispExp::nil()));
        if permitted {
            grant_yield_permission();
        }
        match eval(form, env.clone(), ctx) {
            Ok(value) => last = value,
            Err(EvalError::Yielded { value, mut frames }) => {
                // Append outer continuations after inner ones to preserve resumption order.
                frames.push(frame_at(index + 1));
                return Err(EvalError::Yielded { value, frames });
            }
            Err(other) => return Err(other),
        }
    }
    Ok(last)
}

/// Evaluate all but the last body form as statements; return the last as a tail call.
fn eval_body_step<T: LispContext>(
    body: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
    permitted: bool,
) -> Result<EvalStep<T>, EvalError<T>> {
    let Some((last, leading)) = body.split_last() else {
        return Ok(EvalStep::Done(LispExp::nil()));
    };
    let forms = body;
    run_statements(
        &forms[..leading.len()],
        0,
        &env,
        ctx,
        permitted,
        LispExp::nil(),
        |resume_from| Frame::Body {
            forms: forms.to_vec(),
            from: resume_from,
            env: env.clone(),
        },
    )?;
    Ok(EvalStep::TailCall(last.clone(), env))
}

/// Resume recorded blocks, innermost first, until completion or another yield.
///
/// If a block yields again, append the unvisited outer frames to the new
/// continuation. An empty stack returns nil. This consumes the supplied stack
/// without updating any fiber object or refilling fuel.
///
/// # Errors
///
/// Returns [`EvalError::Yielded`] with the new value and frames on suspension,
/// or propagates an evaluation failure. Prefer invoking the Lisp `resume`
/// function through [`crate::call_callable`] to update a fiber's stored state.
pub fn resume_frames<T: LispContext>(
    frames: Vec<Frame<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    let mut last = LispExp::nil();
    let mut outer = frames.into_iter();
    while let Some(frame) = outer.next() {
        let finished = match frame {
            Frame::Body { forms, from, env } => {
                run_statements(&forms, from, &env, ctx, true, last.clone(), |resume_from| {
                    Frame::Body {
                        forms: forms.clone(),
                        from: resume_from,
                        env: env.clone(),
                    }
                })
            }
            Frame::While {
                condition,
                forms,
                from,
                env,
            } => run_while(&condition, &forms, from, &env, ctx, last.clone()),
        };
        match finished {
            Ok(value) => last = value,
            Err(EvalError::Yielded { value, mut frames }) => {
                frames.extend(outer);
                return Err(EvalError::Yielded { value, frames });
            }
            Err(other) => return Err(other),
        }
    }
    Ok(last)
}

/// Finish the interrupted `while` iteration from `from`, then retest the condition.
fn run_while<T: LispContext>(
    condition: &LispExp<T>,
    forms: &[LispExp<T>],
    from: usize,
    env: &Arc<Env<T>>,
    ctx: &T,
    carried: LispExp<T>,
) -> Result<LispExp<T>, EvalError<T>> {
    let frame_at = |resume_from: usize| Frame::While {
        condition: condition.clone(),
        forms: forms.to_vec(),
        from: resume_from,
        env: env.clone(),
    };
    let mut last = run_statements(forms, from, env, ctx, true, carried, frame_at)?;
    loop {
        // A condition cannot yield because no continuation records a partial test.
        if eval(condition, env.clone(), ctx)?.is_nil() {
            return Ok(last);
        }
        last = run_statements(forms, 0, env, ctx, true, LispExp::nil(), frame_at)?;
    }
}

fn eval_step_permitted<T: LispContext>(
    exp: &LispExp<T>,
    env: Arc<Env<T>>,
    ctx: &T,
    permitted: bool,
) -> Result<EvalStep<T>, EvalError<T>> {
    ctx.consume_fuel(1)?;
    match exp {
        LispExp::String(_)
        | LispExp::Number(_)
        | LispExp::Atom(_)
        | LispExp::HashTable(_)
        | LispExp::Fiber(_)
        | LispExp::Lambda(_)
        | LispExp::ThreadHandle(_) => Ok(EvalStep::Done(exp.clone())),

        LispExp::Primitive { .. } | LispExp::Native { .. } => Ok(EvalStep::Done(exp.clone())),

        LispExp::Symbol(symbol) => {
            if symbol.as_str() == "nil" || symbol.as_str() == "t" || symbol.starts_with(':') {
                return Ok(EvalStep::Done(exp.clone()));
            }
            if let Some(var) = env.variable(symbol) {
                Ok(EvalStep::Done(var))
            } else {
                Err(EvalError::UnboundVariable(symbol.to_string()))
            }
        }

        LispExp::Cons(_) => Ok(EvalStep::TailCall(data_to_form(exp)?, env)),

        LispExp::Form(list) => {
            if list.is_empty() {
                Ok(EvalStep::Done(LispExp::nil()))
            } else {
                let head = &list[0];
                match head {
                    LispExp::Symbol(symbol) => eval_special_form_or_call_step(
                        symbol,
                        list,
                        &list[1..],
                        env,
                        ctx,
                        permitted,
                    ),

                    LispExp::Form(_) => {
                        let mut new_ast = vec![eval(head, env.clone(), ctx)?];
                        for arg in &list[1..] {
                            new_ast.push(arg.clone());
                        }
                        return Ok(EvalStep::TailCall(LispExp::form(new_ast), env.clone()));
                    }

                    LispExp::Lambda(lambda) => {
                        let mut evaled_args = Vec::new();
                        for arg in &list[1..] {
                            evaled_args.push(eval(arg, env.clone(), ctx)?);
                        }

                        ctx.push_call_frame("<lambda>");
                        call_lambda(lambda, evaled_args, ctx, permitted)
                    }

                    LispExp::Primitive(primitive) => {
                        let mut evaled_args = Vec::with_capacity(list.len() - 1);
                        for arg in &list[1..] {
                            evaled_args.push(eval(arg, env.clone(), ctx)?);
                        }

                        ctx.push_call_frame("<primitive>");
                        let result = (primitive.pointer)(&evaled_args, env.clone(), ctx)?;
                        ctx.pop_call_frame();
                        Ok(EvalStep::Done(result))
                    }

                    LispExp::Native(native) => {
                        let mut evaled_args = Vec::with_capacity(list.len() - 1);

                        for arg in &list[1..] {
                            evaled_args.push(eval(arg, env.clone(), ctx)?);
                        }

                        ctx.push_call_frame("<native>");

                        let result = (native.callback)(&evaled_args, env.clone(), ctx)?;

                        ctx.pop_call_frame();
                        Ok(EvalStep::Done(result))
                    }

                    _ => {
                        return Err(EvalError::UnvalidFunctionCall);
                    }
                }
            }
        }

        LispExp::Vector(vec) => {
            let mut new_vec = Vec::with_capacity(vec.len());
            for v in vec.iter() {
                new_vec.push(eval(v, env.clone(), ctx)?);
            }
            Ok(EvalStep::Done(LispExp::vec(new_vec)))
        }

        LispExp::Map(map) => {
            let mut new_map = HashMap::new();
            for (k, v) in map.iter() {
                new_map.insert(k.clone(), eval(v, env.clone(), ctx)?);
            }
            Ok(EvalStep::Done(LispExp::map(new_map)))
        }
    }
}

/// Call `lambda`, whose frame is pushed, with its prepared code if it has
/// some. That cannot suspend, so a call that may is interpreted.
fn call_lambda<T: LispContext>(
    lambda: &Arc<Lambda<T>>,
    args: Vec<LispExp<T>>,
    ctx: &T,
    permitted: bool,
) -> Result<EvalStep<T>, EvalError<T>> {
    if !permitted && let Some(code) = prepared::ready(lambda, ctx) {
        return prepared::enter(lambda, code, true, args, ctx).map_err(|error| *error);
    }
    call_interpreted(lambda, &args, ctx, permitted)
}

/// Call `lambda`, whose frame is pushed, without looking for prepared code.
#[inline(never)]
pub(crate) fn call_interpreted<T: LispContext>(
    lambda: &Arc<Lambda<T>>,
    args: &[LispExp<T>],
    ctx: &T,
    permitted: bool,
) -> Result<EvalStep<T>, EvalError<T>> {
    #[cfg(feature = "native-kernels")]
    if lambda.kernel.is_some()
        && let Some(step) = native_step(lambda, args, ctx)
    {
        return step;
    }
    let call_frame = bind_lambda_args(lambda, args)?;
    let step = eval_body_step(&lambda.body, call_frame, ctx, permitted);
    pop_unless_failed(ctx, &step);
    step
}

/// The whole call of `lambda`, whose frame is pushed, when it is a kernel and
/// its machine code answers. `None` leaves the call to the interpreter.
#[cfg(feature = "native-kernels")]
#[inline(never)]
fn native_step<T: LispContext>(
    lambda: &Arc<Lambda<T>>,
    args: &[LispExp<T>],
    ctx: &T,
) -> Option<Result<EvalStep<T>, EvalError<T>>> {
    let kernel = lambda.kernel.as_ref()?;
    let step = native::call(kernel, lambda, args, ctx)?.map(EvalStep::Done);
    pop_unless_failed(ctx, &step);
    Some(step)
}

/// Pop successful, tail-called, or suspended calls; retain failed calls for backtraces.
fn pop_unless_failed<T: LispContext>(ctx: &T, step: &Result<EvalStep<T>, EvalError<T>>) {
    if !matches!(step, Err(error) if !matches!(error, EvalError::Yielded { .. })) {
        ctx.pop_call_frame();
    }
}

/// The names `eval_special_form_or_call_step` handles itself: neither
/// functions nor macros, and what `special-form-p` and `fboundp` answer t
/// for. A test keeps this list and the index's SPECIAL FORMS the same.
pub(crate) const SPECIAL_FORMS: [&str; 31] = [
    "and",
    "aset",
    "backquote",
    "catch",
    "cond",
    "condition-case",
    "defconst",
    "defkernel",
    "defmacro",
    "defun",
    "defvar",
    "dolist",
    "dotimes",
    "fiber",
    "function",
    "if",
    "lambda",
    "let",
    "let*",
    "or",
    "prog1",
    "prog2",
    "progn",
    "quote",
    "setq",
    "spawn",
    "unless",
    "unwind-protect",
    "when",
    "while",
    "yield",
];

fn eval_special_form_or_call_step<T: LispContext>(
    head: &Arc<String>,
    form: &Arc<LispVec<T>>,
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
    permitted: bool,
) -> Result<EvalStep<T>, EvalError<T>> {
    let symbol = head.as_str();
    match symbol {
        "quote" => {
            if args.len() != 1 {
                Err(EvalError::QuoteNotOneArgument)
            } else {
                Ok(EvalStep::Done(args[0].clone()))
            }
        }

        // `#'X` reads as (function X). A lambda expression becomes a closure
        // over the current environment; anything else is returned as data,
        // as quote would return it.
        "function" => {
            if args.len() != 1 {
                return Err(EvalError::WrongNumberOfArguments {
                    expected: 1,
                    got: args.len(),
                });
            }
            let head = match &args[0] {
                LispExp::Form(items) => items.first(),
                LispExp::Cons(cell) => Some(&cell.car),
                _ => None,
            };
            if matches!(head, Some(LispExp::Symbol(name)) if name.as_str() == "lambda") {
                Ok(EvalStep::TailCall(args[0].clone(), env))
            } else {
                Ok(EvalStep::Done(form_to_data(&args[0])))
            }
        }

        "if" => {
            if args.len() < 1 {
                Err(EvalError::IfNoConditionProvided)
            } else if args.len() < 2 {
                Err(EvalError::IfNoTrueBrach)
            } else {
                let condition = eval(&args[0], env.clone(), ctx)?;
                if condition.is_truthy() {
                    Ok(EvalStep::TailCall(args[1].clone(), env.clone()))
                } else {
                    // Else forms are an implicit progn, including resumable statements.
                    eval_body_step(&args[2..], env, ctx, permitted)
                }
            }
        }

        "while" => {
            if args.is_empty() {
                return Err(EvalError::WrongNumberOfArguments {
                    expected: 1,
                    got: 0,
                });
            }

            let condition = &args[0];
            let body = &args[1..];

            // Every loop-body form may yield; the condition cannot record a continuation.
            if eval(condition, env.clone(), ctx)?.is_nil() {
                return Ok(EvalStep::Done(LispExp::nil()));
            }
            if !permitted {
                // This loop has no resumable frame, so its body cannot yield.
                let mut last_result = LispExp::nil();
                let mut turns = 0;
                loop {
                    let rest = prepared::rest_of_while(form, turns, &mut last_result, &env, ctx);
                    if let Some(step) = rest {
                        return step;
                    }
                    turns += 1;
                    for exp in body {
                        last_result = eval(exp, env.clone(), ctx)?;
                    }
                    if eval(condition, env.clone(), ctx)?.is_nil() {
                        return Ok(EvalStep::Done(last_result));
                    }
                }
            }
            Ok(EvalStep::Done(run_while(
                condition,
                body,
                0,
                &env,
                ctx,
                LispExp::nil(),
            )?))
        }

        "spawn" => {
            if args.is_empty() {
                return Err(EvalError::WrongNumberOfArguments {
                    expected: 1,
                    got: 0,
                });
            }

            let target_closure = eval(&args[0], env.clone(), ctx)?;

            if let LispExp::Lambda(lambda_data) = target_closure {
                let lambda_clone = lambda_data.clone();
                let mut thread_ctx = ctx.clone();

                let stack = ctx.eval_stack_budget().saturating_add(SPAWN_STACK_RESERVE);
                let builder = std::thread::Builder::new().stack_size(stack);
                let spawned = builder.spawn(move || {
                    thread_ctx.begin_thread_evaluation();
                    let thread_frame = Env::new_child(&lambda_clone.env);
                    let mut ret = LispExp::nil();
                    for exp in &lambda_clone.body {
                        match eval(exp, thread_frame.clone(), &mut thread_ctx) {
                            Ok(value) => {
                                ret = value;
                            }

                            Err(err) => {
                                thread_ctx.log_diagnostic(&format!("[LISP thread] {err:?}"));
                                return Err(err);
                            }
                        }
                    }

                    return Ok(ret);
                });
                // Detached: nothing joins the thread or reads its result yet
                // (RISP-28, the lifecycle of `spawn`). A thread the system
                // refuses is an error of the call, not a panic of the host.
                let _detached = spawned
                    .map_err(|error| EvalError::RuntimeMessage(format!("spawn: {error}")))?;

                // The canonical nil, so that eq, equal and null agree on it.
                Ok(EvalStep::Done(LispExp::nil()))
            } else {
                Err(EvalError::WrongArgumentType {
                    expected: "Lambda".into(),
                    got: target_closure.clone(),
                })
            }
        }

        "yield" => {
            // Reject unsupported yields before evaluating their argument to avoid partial effects.
            if !permitted {
                return Err(EvalError::YieldNotAllowed);
            }
            let value = match args.first() {
                Some(form) => eval(form, env, ctx)?,
                None => LispExp::nil(),
            };
            Err(EvalError::Yielded {
                value,
                frames: Vec::new(),
            })
        }

        "fiber" => {
            if args.is_empty() {
                return Ok(EvalStep::Done(LispExp::fiber(FiberState {
                    pending: Vec::new(),
                    status: crate::FiberStatus::Done,
                })));
            }
            // Capture the starting position and lexical environment in the same frame.
            Ok(EvalStep::Done(LispExp::fiber(FiberState {
                pending: vec![Frame::Body {
                    forms: args.to_vec(),
                    from: 0,
                    env: Env::new_child(&env),
                }],
                status: crate::FiberStatus::Suspended,
            })))
        }

        "setq" => {
            if args.len() < 2 || args.len() % 2 != 0 {
                return Err(EvalError::SetqWrongNumberOfArgs(args.len()));
            }
            let mut is_symbol = true;
            // Borrowed from the form: assigning a bound variable allocates nothing.
            let mut list_var_name = None;
            let mut value = LispExp::nil();
            for arg in args {
                if is_symbol {
                    if let LispExp::Symbol(var_name) = arg {
                        if is_reserved_binding_name(var_name) {
                            return Err(EvalError::SetqSymbolRequired);
                        }
                        list_var_name = Some(var_name);
                        is_symbol = false;
                    } else {
                        return Err(EvalError::SetqSymbolRequired);
                    }
                } else {
                    value = eval(arg, env.clone(), ctx)?;
                    let name = list_var_name.expect("a value follows its symbol");
                    if let Err(unbound) = env.assign(name, value.clone()) {
                        env.bind_root_variable(name.clone(), unbound);
                    }
                    is_symbol = true;
                }
            }
            Ok(EvalStep::Done(value))
        }

        "defun" => {
            if args.len() < 3 {
                return Err(EvalError::DefunNotCorrectExpression);
            }
            let (name, lambda) = parse_definition(args, &env)?;
            env.bind_function(name.clone(), LispExp::lambda(lambda));
            Ok(EvalStep::Done(LispExp::symbol(name.to_string())))
        }

        "defkernel" => define_kernel(args, &env),

        "aset" => set_element(args, &env, ctx),

        "lambda" => {
            if args.is_empty() {
                return Err(EvalError::DefunNotCorrectExpression);
            }

            let (params, optionals, rest) = parse_lambda_params(&args[0])?;

            let body = args[1..].to_vec();

            Ok(EvalStep::Done(LispExp::lambda(Lambda {
                params,
                optionals,
                rest,
                body,
                env: env.clone(),
                doc: None,
                #[cfg(feature = "native-kernels")]
                kernel: None,
                prepared: Prepared::default(),
            })))
        }

        "prog1" => {
            if args.is_empty() {
                Err(EvalError::WrongNumberOfArguments {
                    expected: 1,
                    got: 0,
                })
            } else {
                let first = eval(&args[0], env.clone(), ctx)?;
                for e in &args[1..] {
                    eval(e, env.clone(), ctx)?;
                }
                Ok(EvalStep::Done(first))
            }
        }

        "prog2" => {
            if args.len() < 2 {
                Err(EvalError::WrongNumberOfArguments {
                    expected: 2,
                    got: args.len(),
                })
            } else {
                eval(&args[0], env.clone(), ctx)?;
                let second = eval(&args[1], env.clone(), ctx)?;
                for e in &args[2..] {
                    eval(e, env.clone(), ctx)?;
                }
                Ok(EvalStep::Done(second))
            }
        }

        "progn" => eval_body_step(args, env, ctx, permitted),

        "let" => {
            if args.is_empty() {
                return Err(EvalError::LetNoBindingsProvided);
            }
            if !permitted && let Some(step) = prepared::let_with_loop(form, &env, ctx) {
                return step;
            }

            let mut values = Vec::new();
            if let LispExp::Form(bindings) = &args[0] {
                values.reserve_exact(bindings.len());
                for (i, binding) in bindings.iter().enumerate() {
                    let (name, value_form) = parse_let_binding(binding, i)?;
                    let val = match value_form {
                        Some(value_form) => eval(value_form, env.clone(), ctx)?,
                        None => LispExp::nil(),
                    };
                    push_binding(&mut values, name, val);
                }
            } else if !args[0].is_nil() {
                return Err(EvalError::LetUnvalidBindingList);
            }

            let let_env = Env::with_variables(&env, values);
            eval_body_step(&args[1..], let_env, ctx, permitted)
        }

        // `let*` evaluates each initializer with the preceding bindings already visible.
        "let*" => {
            if args.is_empty() {
                Err(EvalError::LetNoBindingsProvided)
            } else if !permitted && let Some(step) = prepared::let_with_loop(form, &env, ctx) {
                step
            } else {
                let let_env = Env::new_child(&env);
                if let LispExp::Form(bindings) = &args[0] {
                    for (i, binding) in bindings.iter().enumerate() {
                        let (name, value_form) = parse_let_binding(binding, i)?;
                        let val = match value_form {
                            Some(value_form) => eval(value_form, let_env.clone(), ctx)?,
                            None => LispExp::nil(),
                        };
                        let_env.bind_variable(name.clone(), val);
                    }
                } else if !args[0].is_nil() {
                    return Err(EvalError::LetUnvalidBindingList);
                }

                eval_body_step(&args[1..], let_env, ctx, permitted)
            }
        }

        "cond" => {
            for clause in args {
                let clause_list = if let LispExp::Form(clause_list) = clause {
                    clause_list
                } else {
                    return Err(EvalError::CondInvalidClause);
                };
                if clause_list.is_empty() {
                    return Err(EvalError::CondInvalidClause);
                }

                let test_val = eval(&clause_list[0], env.clone(), ctx)?;
                if test_val.is_truthy() {
                    let body = &clause_list[1..];
                    if body.is_empty() {
                        return Ok(EvalStep::Done(test_val));
                    }
                    return eval_body_step(body, env.clone(), ctx, permitted);
                }
            }
            Ok(EvalStep::Done(LispExp::nil()))
        }

        "and" => {
            if args.is_empty() {
                return Ok(EvalStep::Done(LispExp::t()));
            }
            for arg in &args[0..args.len() - 1] {
                if eval(arg, env.clone(), ctx)?.is_nil() {
                    return Ok(EvalStep::Done(LispExp::nil()));
                }
            }
            Ok(EvalStep::TailCall(
                args.last()
                    .expect("Failed to get the last and expression")
                    .clone(),
                env.clone(),
            ))
        }

        "or" => {
            if args.is_empty() {
                return Ok(EvalStep::Done(LispExp::nil()));
            }
            for arg in &args[0..args.len() - 1] {
                let val = eval(arg, env.clone(), ctx)?;
                if val.is_truthy() {
                    return Ok(EvalStep::Done(val));
                }
            }
            Ok(EvalStep::TailCall(
                args.last()
                    .expect("Failed to get the last or expression")
                    .clone(),
                env.clone(),
            ))
        }

        "when" => {
            if args.is_empty() {
                Err(EvalError::WrongNumberOfArguments {
                    expected: 1,
                    got: 0,
                })
            } else {
                if eval(&args[0], env.clone(), ctx)?.is_nil() {
                    Ok(EvalStep::Done(LispExp::nil()))
                } else {
                    eval_body_step(&args[1..], env, ctx, permitted)
                }
            }
        }

        "unless" => {
            if args.is_empty() {
                Err(EvalError::WrongNumberOfArguments {
                    expected: 1,
                    got: 0,
                })
            } else {
                if eval(&args[0], env.clone(), ctx)?.is_truthy() {
                    Ok(EvalStep::Done(LispExp::nil()))
                } else {
                    eval_body_step(&args[1..], env, ctx, permitted)
                }
            }
        }

        "dolist" => {
            if args.is_empty() {
                return Err(EvalError::WrongNumberOfArguments {
                    expected: 1,
                    got: 0,
                });
            }
            let spec = if let LispExp::Form(spec) = &args[0] {
                spec
            } else {
                return Err(EvalError::DolistInvalidBinding);
            };

            if spec.len() < 2 || spec.len() > 3 {
                return Err(EvalError::DolistInvalidBinding);
            }
            let var_name = if let LispExp::Symbol(name) = &spec[0] {
                if is_reserved_binding_name(name) {
                    return Err(EvalError::DolistInvalidBinding);
                }
                canonical(name.clone())
            } else {
                return Err(EvalError::DolistInvalidBinding);
            };

            let list_val = eval(&spec[1], env.clone(), ctx)?;

            match &list_val {
                LispExp::Cons(_) => (),
                other => {
                    if other.is_nil() {
                        ()
                    } else {
                        return Err(EvalError::WrongArgumentType {
                            expected: "List".into(),
                            got: other.clone(),
                        });
                    }
                }
            };

            if let Some(step) = prepared::loop_on(form, || list_val.iter(), &env, ctx) {
                return step;
            }
            let loop_env = Env::new_child(&env);
            loop_env.bind_variable(var_name.clone(), LispExp::nil());
            let body = &args[1..];

            for item in list_val.iter() {
                ctx.consume_fuel(1)?;

                let _ = loop_env.assign(&var_name, item);
                for e in body {
                    eval(e, loop_env.clone(), ctx)?;
                }
            }

            if spec.len() == 3 {
                Ok(EvalStep::Done(eval(&spec[2], loop_env, ctx)?))
            } else {
                Ok(EvalStep::Done(LispExp::nil()))
            }
        }

        "dotimes" => {
            if args.is_empty() {
                return Err(EvalError::WrongNumberOfArguments {
                    expected: 1,
                    got: 0,
                });
            }
            let spec = if let LispExp::Form(spec) = &args[0] {
                spec
            } else {
                return Err(EvalError::DotimesInvalidBinding);
            };
            if spec.len() < 2 || spec.len() > 3 {
                return Err(EvalError::DotimesInvalidBinding);
            }
            let var_name = if let LispExp::Symbol(name) = &spec[0] {
                if is_reserved_binding_name(name) {
                    return Err(EvalError::DotimesInvalidBinding);
                }
                canonical(name.clone())
            } else {
                return Err(EvalError::DotimesInvalidBinding);
            };

            let count_val = eval(&spec[1], env.clone(), ctx)?;
            let count = if let LispExp::Number(n) = count_val {
                n as i64
            } else {
                return Err(EvalError::WrongArgumentType {
                    expected: "Number".into(),
                    got: count_val.clone(),
                });
            };

            let numbers = || (0..count).map(|i| LispExp::number(i as f64));
            if let Some(step) = prepared::loop_on(form, numbers, &env, ctx) {
                return step;
            }
            let loop_env = Env::new_child(&env);
            loop_env.bind_variable(var_name.clone(), LispExp::number(0.0));
            let body = &args[1..];
            let mut i = 0;
            while i < count {
                ctx.consume_fuel(1)?;
                let _ = loop_env.assign(&var_name, LispExp::number(i as f64));
                for e in body {
                    eval(e, loop_env.clone(), ctx)?;
                }
                i += 1;
            }

            if spec.len() == 3 {
                Ok(EvalStep::Done(eval(&spec[2], loop_env, ctx)?))
            } else {
                Ok(EvalStep::Done(LispExp::nil()))
            }
        }

        // `defvar` preserves existing values; `defconst` always initializes.
        // Explicit docstrings replace the global property even if the value is preserved;
        // omitting a docstring leaves the previous property intact.
        "defvar" | "defconst" => {
            if args.is_empty() {
                Err(EvalError::DefvarNameMustBeASymbol)
            } else {
                let name = if let LispExp::Symbol(name) = &args[0] {
                    if is_reserved_binding_name(name) {
                        return Err(EvalError::DefvarNameMustBeASymbol);
                    }
                    name.to_string()
                } else {
                    return Err(EvalError::DefunNameMustBeASymbol);
                };
                // Validate the definition before storing a property or evaluating its initializer.
                if args.len() > 3 {
                    return Err(EvalError::WrongNumberOfArguments {
                        expected: 3,
                        got: args.len(),
                    });
                }
                if let Some(doc) = args.get(2) {
                    let LispExp::String(_) = doc else {
                        return Err(EvalError::DefvarDocMustBeAString);
                    };
                    env.put_property(&name, VARIABLE_DOCUMENTATION, doc.clone());
                }
                if args.len() < 2 {
                    Ok(EvalStep::Done(LispExp::symbol(name)))
                } else {
                    if symbol == "defconst" || env.get_variable(&name).is_none() {
                        let val = eval(&args[1], env.clone(), ctx)?;
                        env.set_variable(name.clone(), val);
                    }
                    Ok(EvalStep::Done(LispExp::symbol(name)))
                }
            }
        }

        "unwind-protect" => {
            if args.is_empty() {
                Err(EvalError::WrongNumberOfArguments {
                    expected: 1,
                    got: 0,
                })
            } else {
                let body_result = eval(&args[0], env.clone(), ctx);
                // Preserve the body's failure frames while discarding cleanup frames.
                let depth_after_body = ctx.call_frame_depth();

                let run_cleanups = || {
                    let mut cleanup_error = None;

                    for cleanup in &args[1..] {
                        if let Err(err) = eval(cleanup, env.clone(), ctx) {
                            if cleanup_error.is_none() {
                                cleanup_error = Some(err);
                            }
                        }
                    }

                    cleanup_error
                };

                let cleanup_error = if args.len() > 1 {
                    ctx.with_unwind(run_cleanups)
                } else {
                    run_cleanups()
                };

                ctx.truncate_call_frames(depth_after_body);

                // Preserve the body's error if cleanup also fails; log the cleanup error.
                match (body_result, cleanup_error) {
                    (Err(body), Some(cleanup)) => {
                        ctx.log_diagnostic(&format!(
                            "[WARNING] unwind-protect cleanup also failed: {cleanup:?}"
                        ));
                        Err(body)
                    }
                    (Err(body), None) => Err(body),
                    (Ok(_), Some(cleanup)) => Err(cleanup),
                    (Ok(value), None) => Ok(EvalStep::Done(value)),
                }
            }
        }

        // Keep the protected body inside this Rust frame so throws can reach its catch.
        "catch" => {
            if args.is_empty() {
                return Err(EvalError::WrongNumberOfArguments {
                    expected: 1,
                    got: 0,
                });
            }
            let tag = eval(&args[0], env.clone(), ctx)?;
            let depth_before = ctx.call_frame_depth();
            let mut result = LispExp::nil();
            for form in &args[1..] {
                // Evaluate inside this frame so it can catch throws;
                // a tail call would escape the catch.
                match eval(form, env.clone(), ctx) {
                    Ok(value) => result = value,
                    Err(EvalError::Throw { tag: thrown, value }) => {
                        if thrown == tag {
                            ctx.truncate_call_frames(depth_before);
                            return Ok(EvalStep::Done(value));
                        }
                        return Err(EvalError::Throw { tag: thrown, value });
                    }
                    Err(err) => return Err(err),
                }
            }
            Ok(EvalStep::Done(result))
        }

        // Each handler is `(CONDITION BODY...)`; bind non-nil VAR to `(CONDITION . DATA)`.
        "condition-case" => {
            if args.len() < 2 {
                return Err(EvalError::WrongNumberOfArguments {
                    expected: 2,
                    got: args.len(),
                });
            }
            let var = match &args[0] {
                other if other.is_nil() => None,
                LispExp::Symbol(name) => Some(name.to_string()),
                _ => return Err(EvalError::ConditionCaseInvalidVariable),
            };

            let depth_before = ctx.call_frame_depth();
            // The protected evaluation must remain inside this frame to reach its handlers.
            let err = match eval(&args[1], env.clone(), ctx) {
                Ok(value) => return Ok(EvalStep::Done(value)),
                // Throws bypass condition handlers and continue to the matching catch.
                Err(throw @ EvalError::Throw { .. }) => return Err(throw),

                // No continuation can resume this unsupported suspension.
                Err(err @ EvalError::YieldNotAllowed) => return Err(err),

                Err(err) => err,
            };

            let symbol = error_symbol(&err);
            for handler in &args[2..] {
                let clause = match handler {
                    LispExp::Form(clause) if !clause.is_empty() => clause,
                    _ => return Err(EvalError::ConditionCaseInvalidHandler),
                };
                if !condition_matches(&clause[0], &symbol) {
                    continue;
                }

                // Discard the handled failure's frames before another evaluation can fail.
                ctx.truncate_call_frames(depth_before);

                let handler_env = Env::new_child(&env);
                if let Some(name) = &var {
                    handler_env.set_variable(
                        name.clone(),
                        LispExp::cons(symbol.clone(), error_data(&err)),
                    );
                }
                if clause.len() == 1 {
                    return Ok(EvalStep::Done(LispExp::nil()));
                }
                for form in &clause[1..clause.len() - 1] {
                    eval(form, handler_env.clone(), ctx)?;
                }
                // The handler runs outside protection, so its final form can be tail-called.
                return Ok(EvalStep::TailCall(
                    clause[clause.len() - 1].clone(),
                    handler_env,
                ));
            }
            Err(err)
        }

        // Bind unevaluated syntax; evaluate the expansion in the caller's environment.
        "defmacro" => {
            if args.len() < 2 {
                return Err(EvalError::DefunNotCorrectExpression);
            }
            let (name, lambda) = parse_definition(args, &env)?;
            env.bind_macro(name.clone(), LispExp::lambda(lambda));
            Ok(EvalStep::Done(LispExp::symbol(name.to_string())))
        }

        // Comma inserts a value and comma-at splices a list at the active
        // backquote level.
        "backquote" => {
            if args.len() != 1 {
                Err(EvalError::BackquoteNotOneArgument)
            } else {
                Ok(EvalStep::Done(eval_backquote(&args[0], env.clone(), ctx)?))
            }
        }

        _ => eval_macro_or_function_call_step(head, form, args, env, ctx, permitted),
    }
}

/// The name and the closure over `env` that `args`, what follows `defun` or
/// `defmacro`, defines: `NAME PARAMETERS [DOCSTRING] BODY...`, at least the
/// first two. A leading string is the docstring when a body follows it;
/// alone it is the body.
pub(crate) fn parse_definition<'a, T: LispContext>(
    args: &'a [LispExp<T>],
    env: &Arc<Env<T>>,
) -> Result<(&'a Arc<String>, Lambda<T>), EvalError<T>> {
    let LispExp::Symbol(name) = &args[0] else {
        return Err(EvalError::DefunNameMustBeASymbol);
    };
    let (params, optionals, rest) = parse_lambda_params(&args[1])?;
    let (doc, body) = match &args[2..] {
        [LispExp::String(doc), body @ ..] if !body.is_empty() => {
            (Some(Arc::new(doc.to_string())), body)
        }
        body => (None, body),
    };
    let lambda = Lambda {
        params,
        optionals,
        rest,
        body: body.to_vec(),
        env: env.clone(),
        doc,
        #[cfg(feature = "native-kernels")]
        kernel: None,
        prepared: Prepared::default(),
    };
    Ok((name, lambda))
}

/// `defkernel`: `defun`, with the types of the parameters and of the result.
///
/// Apart, so that its locals are not in the frame of every other step: they
/// would take levels from the deepest recursion.
#[cold]
#[inline(never)]
fn define_kernel<T: LispContext>(
    args: &[LispExp<T>],
    env: &Arc<Env<T>>,
) -> Result<EvalStep<T>, EvalError<T>> {
    let (name, lambda) = parse_kernel(args, env)?;
    env.bind_function(name.clone(), LispExp::lambda(lambda));
    Ok(EvalStep::Done(LispExp::symbol(name.to_string())))
}

/// `(aset PLACE INDEX VALUE)`. Apart, as `define_kernel` is.
#[inline(never)]
fn set_element<T: LispContext>(
    args: &[LispExp<T>],
    env: &Arc<Env<T>>,
    ctx: &T,
) -> Result<EvalStep<T>, EvalError<T>> {
    let [place, index, value] = args else {
        return Err(EvalError::WrongNumberOfArguments {
            expected: 3,
            got: args.len(),
        });
    };
    let (name, path) = store::place(place)?;
    let mut indices = Vec::with_capacity(path.len() + 1);
    for index in path.into_iter().chain([index]) {
        indices.push(eval(index, env.clone(), ctx)?);
    }
    let value = eval(value, env.clone(), ctx)?;
    let mut stored = None;
    env.change(name, &mut |slot| {
        stored = Some(store::store(slot, &indices, value.clone()));
    });
    let unbound = || EvalError::UnboundVariable(name.to_string());
    let (copied, _released) = stored.ok_or_else(unbound)??;
    crate::base::charge(ctx, copied)?;
    Ok(EvalStep::Done(value))
}

/// What the macro `definition` turns `args`, unevaluated data, into.
pub(crate) fn expand_macro<T: LispContext>(
    definition: &Lambda<T>,
    args: &[LispExp<T>],
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    let frame = bind_lambda_args(definition, args)?;
    let mut expansion = LispExp::nil();
    for form in &definition.body {
        expansion = eval(form, frame.clone(), ctx)?;
    }
    Ok(expansion)
}

/// Parses a single `let`/`let*` binding, which is either `(SYMBOL
/// VALUE-FORM)` or a bare `SYMBOL` (which binds to `nil`).
/// Returns the bound name and the value-form to evaluate, if any.
pub(crate) fn parse_let_binding<T: LispContext>(
    binding: &LispExp<T>,
    index: usize,
) -> Result<(&Arc<String>, Option<&LispExp<T>>), EvalError<T>> {
    match binding {
        LispExp::Form(pair) if pair.len() == 2 => {
            if let LispExp::Symbol(name) = &pair[0] {
                if is_reserved_binding_name(name) {
                    return Err(EvalError::LetUnvalidBindingAt(index));
                }
                Ok((name, Some(&pair[1])))
            } else {
                Err(EvalError::LetUnvalidBindingAt(index))
            }
        }
        LispExp::Symbol(name) if !is_reserved_binding_name(name) => Ok((name, None)),
        _ => Err(EvalError::LetUnvalidBindingAt(index)),
    }
}

/// Dispatches a call whose head is a bare symbol: if the symbol names a
/// macro, expand it (with its arguments left unevaluated) and evaluate the
/// expansion in the *calling* environment; otherwise fall back to a normal
/// function call. A host that caches expansions has `form` keep its own,
/// in this thread's table of call sites.
fn eval_macro_or_function_call_step<T: LispContext>(
    symbol: &Arc<String>,
    form: &Arc<LispVec<T>>,
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
    permitted: bool,
) -> Result<EvalStep<T>, EvalError<T>> {
    if let Some(LispExp::Lambda(macro_lambda)) = env.macro_binding(symbol) {
        let cache = ctx.cache_macro_expansions();
        if cache && let Some(expansion) = expansions::get(form, &macro_lambda) {
            return Ok(EvalStep::TailCall(expansion, env));
        }
        let macro_args: Vec<_> = args.iter().map(form_to_data).collect();
        let mut expansion = expand_macro(&macro_lambda, &macro_args, ctx)?;

        if cache {
            // Kept as code: evaluating a data list would convert it again,
            // and the macro calls inside it would be new call sites each time.
            if matches!(expansion, LispExp::Cons(_)) {
                expansion = data_to_form(&expansion)?;
            }
            expansions::set(form, macro_lambda, expansion.clone());
        }
        Ok(EvalStep::TailCall(expansion, env))
    } else {
        eval_function_call_step(symbol, args, env, ctx, permitted)
    }
}

/// Expand a backquoted template without recursive structural traversal.
/// Unquotes run left to right (map values by sorted key); only list elements splice.
fn eval_backquote<T: LispContext>(
    exp: &LispExp<T>,
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    enum Task<'a, T: LispContext> {
        Visit(&'a LispExp<T>, usize),
        ListItem(&'a LispExp<T>, usize),
        Splice(&'a LispExp<T>),
        FinishList(usize),
        FinishCons(usize),
        FinishVector(usize),
        FinishMap(Vec<String>),
    }

    fn is_tagged<T: LispContext>(list: &[LispExp<T>], tag: &str) -> bool {
        list.len() == 2 && matches!(&list[0], LispExp::Symbol(name) if name.as_str() == tag)
    }

    if !matches!(
        exp,
        LispExp::Form(_) | LispExp::Cons(_) | LispExp::Vector(_) | LispExp::Map(_)
    ) {
        return Ok(exp.clone());
    }

    let mut pending = vec![Task::Visit(exp, 1)];
    let mut converted = Vec::new();

    while let Some(task) = pending.pop() {
        match task {
            Task::Visit(value, depth) => match value {
                LispExp::Form(items) => {
                    let unquote = is_tagged(items, "unquote");
                    let splice = is_tagged(items, "unquote-splicing");
                    if unquote && depth == 1 {
                        converted.push(eval(&items[1], env.clone(), ctx)?);
                        continue;
                    }
                    if splice && depth == 1 {
                        return Err(EvalError::RuntimeMessage(
                            "unquote-splicing is only allowed as a list element".into(),
                        ));
                    }

                    let child_depth = if is_tagged(items, "backquote") {
                        Some(depth + 1)
                    } else if unquote || splice {
                        Some(depth - 1)
                    } else {
                        None
                    };
                    if let Some(child_depth) = child_depth {
                        // Preserve the prefix; its operand is not a splice position.
                        pending.push(Task::FinishList(converted.len()));
                        converted.push(items[0].clone());
                        pending.push(Task::Visit(&items[1], child_depth));
                        continue;
                    }

                    // A splice has a variable size, so remember the output
                    // boundary rather than the number of input elements.
                    pending.push(Task::FinishList(converted.len()));

                    pending.extend(items.iter().rev().map(|item| Task::ListItem(item, depth)));
                }

                LispExp::Cons(cell) => {
                    pending.push(Task::FinishCons(converted.len()));
                    pending.push(Task::Visit(&cell.cdr, depth));
                    pending.push(Task::ListItem(&cell.car, depth));
                }

                LispExp::Vector(items) => {
                    pending.push(Task::FinishVector(converted.len()));
                    pending.extend(items.iter().rev().map(|item| Task::Visit(item, depth)));
                }

                LispExp::Map(items) => {
                    let mut entries: Vec<_> = items.iter().collect();
                    entries.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
                    let (keys, values): (Vec<_>, Vec<_>) = entries
                        .into_iter()
                        .map(|(key, value)| (key.clone(), value))
                        .unzip();
                    pending.push(Task::FinishMap(keys));
                    pending.extend(
                        values
                            .into_iter()
                            .rev()
                            .map(|value| Task::Visit(value, depth)),
                    );
                }

                other => converted.push(other.clone()),
            },

            Task::ListItem(value, depth) => {
                pending.push(match value {
                    LispExp::Form(items) if depth == 1 && is_tagged(items, "unquote-splicing") => {
                        Task::Splice(&items[1])
                    }
                    _ => Task::Visit(value, depth),
                });
            }

            Task::Splice(form) => {
                let spliced = eval(form, env.clone(), ctx)?;
                match &spliced {
                    LispExp::Cons(_) => {
                        let (items, tail) = spliced.split_list();
                        if !tail.is_nil() {
                            return Err(EvalError::WrongArgumentType {
                                expected: "List".into(),
                                got: spliced.clone(),
                            });
                        }
                        converted.extend(items);
                    }
                    LispExp::Form(items) => {
                        converted.extend(items.iter().cloned());
                    }
                    other if other.is_nil() => {}
                    other => {
                        return Err(EvalError::WrongArgumentType {
                            expected: "List".into(),
                            got: other.clone(),
                        });
                    }
                }
            }

            Task::FinishList(start) => {
                let items = converted.split_off(start);
                converted.push(LispExp::proper_list(items));
            }

            Task::FinishCons(start) => {
                let tail = converted.pop().expect("cons tail was expanded");
                let items = converted.split_off(start);
                converted.push(LispExp::improper_list(items, tail));
            }

            Task::FinishVector(start) => {
                let items = converted.split_off(start);
                converted.push(LispExp::vec(items));
            }

            Task::FinishMap(keys) => {
                let values = converted.split_off(converted.len() - keys.len());
                converted.push(LispExp::map(keys.into_iter().zip(values).collect()));
            }
        }
    }

    Ok(converted.pop().expect("backquote produces one root value"))
}

fn eval_function_call_step<T: LispContext>(
    symbol: &Arc<String>,
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
    permitted: bool,
) -> Result<EvalStep<T>, EvalError<T>> {
    let mut evaled_args = Vec::with_capacity(args.len());
    for arg in args {
        evaled_args.push(eval(arg, env.clone(), ctx)?);
    }

    let func = resolve_function(symbol, &env)?;
    ctx.push_call_frame(symbol.as_str());
    if let LispExp::Lambda(lambda) = func {
        call_lambda(&lambda, evaled_args, ctx, permitted)
    } else if let LispExp::Primitive(primitive) = func {
        let result = (primitive.pointer)(&evaled_args[..], env.clone(), ctx)?;
        ctx.pop_call_frame();
        Ok(EvalStep::Done(result))
    } else if let LispExp::Native(native) = func {
        let result = (native.callback)(&evaled_args, env.clone(), ctx)?;
        ctx.pop_call_frame();
        Ok(EvalStep::Done(result))
    } else {
        Err(EvalError::UncorrectFunctionDefinition)
    }
}
