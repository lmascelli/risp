//! What a prepared closure does when it is called.
use super::compile::{
    Binding, Call, Form, Handler, Loop, Node, One, Order, Place, Spot, Template, Two, While,
    compile_again, compile_form, has_loop,
};
use super::slots::{Position, Slots, release};
use super::{Code, Frame, LEAST_TURNS, Prepared, Target, epoch, prepares, ready};
use crate::base::resolve_function;
use crate::environment::Name;
use crate::eval::{EvalDepthGuard, EvalStep, call_interpreted, yield_is_permitted};
use crate::store::store;
use crate::types::LispPrimitive;
use crate::{
    Env, EvalError, Lambda, LispContext, LispExp, LispVec, condition_matches, error_data,
    error_symbol, eval,
};
use std::borrow::Cow;
use std::iter::Peekable;
use std::ops::ControlFlow;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

/// How much fuel a run can owe the host. It pays before anything else runs,
/// and at the end; in between, a loop pays by so many units at a time.
const DEBT: u32 = 64;

/// An error, in a box: it is three times a value, and with it in every answer
/// none would fit in registers.
type Failure<T> = Box<EvalError<T>>;

type Answer<T> = Result<LispExp<T>, Failure<T>>;

#[cold]
fn boxed<T: LispContext>(error: EvalError<T>) -> Failure<T> {
    Box::new(error)
}

/// How a run ends.
enum End<T: LispContext> {
    Value(LispExp<T>),
    /// With a call of this closure, whose frame is pushed.
    Call(Arc<Lambda<T>>, Vec<LispExp<T>>),
    /// With a call of the same one.
    Again(Vec<LispExp<T>>),
    /// With this form, for the interpreter.
    Form(LispExp<T>, Arc<Env<T>>),
}

/// Empty vectors, for the arguments of the next calls: those of closures that
/// have returned, so that a call takes no memory of its own.
struct Spare<T: LispContext> {
    /// One of them has its place here: a primitive that calls a closure makes
    /// this anew each time, and most of those call nothing else.
    one: Vec<LispExp<T>>,
    others: Vec<Vec<LispExp<T>>>,
}

impl<T: LispContext> Spare<T> {
    fn new() -> Self {
        Self {
            one: Vec::new(),
            others: Vec::new(),
        }
    }

    #[inline]
    fn take(&mut self) -> Vec<LispExp<T>> {
        match self.others.pop() {
            Some(other) => other,
            None => std::mem::take(&mut self.one),
        }
    }

    #[inline]
    fn give(&mut self, empty: Vec<LispExp<T>>) {
        if self.one.capacity() == 0 {
            self.one = empty;
        } else {
            self.others.push(empty);
        }
    }
}

/// Call LAMBDA, whose code is CODE, and the closures that it tail-calls. FRAMED
/// says that there is a call frame for it, which stays there if it fails.
pub(crate) fn enter<T: LispContext>(
    lambda: &Arc<Lambda<T>>,
    code: &Code<T>,
    framed: bool,
    args: Vec<LispExp<T>>,
    ctx: &T,
) -> Result<EvalStep<T>, Failure<T>> {
    enter_with(lambda, code, framed, args, &mut Spare::new(), ctx)
}

fn enter_with<T: LispContext>(
    lambda: &Arc<Lambda<T>>,
    code: &Code<T>,
    framed: bool,
    args: Vec<LispExp<T>>,
    spare: &mut Spare<T>,
    ctx: &T,
) -> Result<EvalStep<T>, Failure<T>> {
    let _depth = match EvalDepthGuard::enter(ctx) {
        Ok(depth) => depth,
        Err(error) => return Err(boxed(error)),
    };
    let mut end = run(lambda, code, framed, args, spare, ctx);
    let mut called = None;
    loop {
        let args = match end {
            Ok(End::Call(next, args)) => {
                called = Some(next);
                args
            }
            Ok(End::Again(args)) => args,
            Ok(End::Value(value)) => return Ok(EvalStep::Done(value)),
            Ok(End::Form(form, env)) => return Ok(EvalStep::TailCall(form, env)),
            Err(error) => return Err(error),
        };
        let next = called.as_ref().unwrap_or(lambda);
        end = match ready(next, ctx) {
            Some(code) => run(next, code, true, args, spare, ctx),
            None => return interpret(next, &args, ctx),
        };
    }
}

/// Let the interpreter call LAMBDA, which has no code. This, and what else is
/// rare on the way of a call, is apart for a recursion not to have it on the
/// stack at each level.
#[cold]
#[inline(never)]
fn interpret<T: LispContext>(
    lambda: &Arc<Lambda<T>>,
    args: &[LispExp<T>],
    ctx: &T,
) -> Result<EvalStep<T>, Failure<T>> {
    call_interpreted(lambda, args, ctx, false).map_err(boxed)
}

/// Call LAMBDA for a primitive, without a call frame, if it has code.
pub(crate) fn call<T: LispContext>(
    lambda: &Arc<Lambda<T>>,
    args: &[LispExp<T>],
    ctx: &T,
) -> Option<Result<LispExp<T>, EvalError<T>>> {
    let code = ready(lambda, ctx)?;
    // Somebody lets the first form of the body suspend: only the interpreter
    // takes that into account.
    if yield_is_permitted() {
        return None;
    }
    let mut values = Vec::with_capacity(code.slots.max(args.len()));
    values.extend_from_slice(args);
    let answer = finish(enter(lambda, code, false, values, ctx), ctx);
    Some(answer.map_err(|error| *error))
}

/// What a form that is in no prepared closure comes to, if it was resolved.
type InPlace<T> = Option<Result<EvalStep<T>, EvalError<T>>>;

/// Do the turns that remain of FORM, a `while` that has made TURNS and passed
/// the test for the next. VALUE is that of the last.
#[inline(never)]
pub(crate) fn rest_of_while<T: LispContext>(
    form: &Arc<LispVec<T>>,
    turns: usize,
    value: &mut LispExp<T>,
    env: &Arc<Env<T>>,
    ctx: &T,
) -> InPlace<T> {
    if turns + 1 != turns_needed(env) || !prepares(ctx) {
        return None;
    }
    in_place(form, env, ctx, |run, node| match node {
        Node::While(parts) => {
            let value = std::mem::replace(value, LispExp::nil());
            Some(run.turns_of_while(parts, Some(value)))
        }
        _ => None,
    })
}

/// Do FORM, a `dolist` or `dotimes`, on ITEMS.
#[inline(never)]
pub(crate) fn loop_on<T: LispContext, I: Iterator<Item = LispExp<T>>>(
    form: &Arc<LispVec<T>>,
    items: impl Fn() -> I,
    env: &Arc<Env<T>>,
    ctx: &T,
) -> InPlace<T> {
    if !prepares(ctx) || items().nth(turns_needed(env) - 1).is_none() {
        return None;
    }
    in_place(form, env, ctx, |run, node| match node {
        Node::Dolist(parts) | Node::Dotimes(parts) => Some(run.each(parts, items())),
        _ => None,
    })
}

/// Evaluate FORM, a `let` or `let*`, if it is at the top of a program and has a
/// loop: most often it is there for the variables of that.
#[inline(never)]
pub(crate) fn let_with_loop<T: LispContext>(
    form: &Arc<LispVec<T>>,
    env: &Arc<Env<T>>,
    ctx: &T,
) -> InPlace<T> {
    if env.parent().is_some() || !prepares(ctx) || !has_loop(form.get(2..)?, 0) {
        return None;
    }
    in_place(form, env, ctx, |run, node| match node {
        Node::Let(bindings, body) => Some(run.value_of_let(bindings, body)),
        Node::LetSeq(..) => Some(run.value_of_let_seq(node)),
        _ => None,
    })
}

/// How many turns a loop in ENV has to have ahead of it to be resolved. At the
/// top of a program it is done once: whatever that costs, it costs once.
fn turns_needed<T: LispContext>(env: &Env<T>) -> usize {
    match env.parent() {
        None => 1,
        Some(_) => LEAST_TURNS,
    }
}

/// Resolve FORM for this time only, and do WHAT with its node, right in ENV: what
/// is bound there by name is bound in ENV, as if this were the interpreter.
fn in_place<T: LispContext>(
    form: &Arc<LispVec<T>>,
    env: &Arc<Env<T>>,
    ctx: &T,
    what: impl FnOnce(&mut Run<'_, T>, &Node<T>) -> Option<Answer<T>>,
) -> InPlace<T> {
    let code = compile_form(&LispExp::Form(form.clone()), env, epoch(), ctx);
    let slots = Slots::new(Vec::new(), code.slots);
    let mut spare = Spare::new();
    let mut run = Run::new(ctx, &code, slots, env, &mut spare);
    run.inner.given = true;
    let answer = what(&mut run, &code.body[0])?;
    let answer = run.pay().and(answer);
    Some(answer.map(EvalStep::Done).map_err(|error| *error))
}

#[inline(never)]
fn finish<T: LispContext>(step: Result<EvalStep<T>, Failure<T>>, ctx: &T) -> Answer<T> {
    match step {
        Ok(EvalStep::Done(value)) => Ok(value),
        Ok(EvalStep::TailCall(form, env)) => eval(&form, env, ctx).map_err(boxed),
        Err(error) => Err(error),
    }
}

/// What a call with ARGS puts in the slots of the parameters of LAMBDA.
#[inline(never)]
fn parameters<T: LispContext>(
    lambda: &Lambda<T>,
    args: &mut Vec<LispExp<T>>,
) -> Result<(), Failure<T>> {
    let min = lambda.params.len();
    let max = min + lambda.optionals.len();
    if args.len() < min || (lambda.rest.is_none() && args.len() > max) {
        return Err(boxed(EvalError::WrongNumberOfArguments {
            expected: if args.len() < min { min } else { max },
            got: args.len(),
        }));
    }
    let rest = lambda.rest.as_ref().map(|_| {
        let from = max.min(args.len());
        LispExp::proper_list(args.split_off(from))
    });
    args.resize_with(max, LispExp::nil);
    args.extend(rest);
    Ok(())
}

/// The value of NODE where it is, if it is in view: that of a constant or a
/// variable, or a part of one. CELLS counts those that `nth` goes through.
#[inline(always)]
fn look<'r, T: LispContext>(
    slots: &'r Slots<T>,
    node: &'r Node<T>,
    cells: &mut u32,
) -> Option<&'r LispExp<T>> {
    match node {
        Node::Local(slot) => slots.here(*slot),
        Node::Constant(value) => Some(value),
        _ => look_inside(slots, node, cells),
    }
}

/// The same for the part that NODE takes from a list.
#[inline(never)]
fn look_inside<'r, T: LispContext>(
    slots: &'r Slots<T>,
    node: &'r Node<T>,
    cells: &mut u32,
) -> Option<&'r LispExp<T>> {
    match node {
        Node::One(one @ (One::Car | One::Cdr), _, parts) => {
            let list = look(slots, &parts.0, cells)?;
            match list {
                LispExp::Cons(cell) if *one == One::Car => Some(&cell.car),
                LispExp::Cons(cell) => Some(&cell.cdr),
                // A part of nil is nil.
                LispExp::Symbol(name) if name.as_str() == "nil" => Some(list),
                _ => None,
            }
        }
        Node::Two(Two::Nth, _, parts) => {
            let LispExp::Number(n) = look(slots, &parts.0, cells)? else {
                return None;
            };
            nth(*n, look(slots, &parts.1, cells)?, cells)
        }
        _ => None,
    }
}

/// The number that NODE comes to, if it is one that is computed. It stays in a
/// register, while a value takes memory.
#[inline(always)]
fn number<T: LispContext>(
    slots: &Slots<T>,
    scope: &Scope<'_, T>,
    node: &Node<T>,
    cells: &mut u32,
) -> Option<f64> {
    match node {
        Node::Local(slot) => as_number(slots.here(*slot)?),
        Node::Constant(value) => as_number(value),
        _ => number_inside(slots, scope, node, cells),
    }
}

#[inline(never)]
fn number_inside<T: LispContext>(
    slots: &Slots<T>,
    scope: &Scope<'_, T>,
    node: &Node<T>,
    cells: &mut u32,
) -> Option<f64> {
    match node {
        Node::One(one, _, parts) if one.is_arithmetic() => {
            number(slots, scope, &parts.0, cells).map(|n| one.apply(n))
        }
        Node::Two(two, _, parts) if two.is_arithmetic() => {
            let x = number(slots, scope, &parts.0, cells)?;
            let y = number(slots, scope, &parts.1, cells)?;
            arithmetic(*two, x, y)
        }
        Node::Two(Two::Aref, _, parts) => as_number(item(slots, scope, parts, cells)?),
        Node::Variable(name) => scope.number(name),
        _ => as_number(look_inside(slots, node, cells)?),
    }
}

/// The element at N of LIST where it is, if it is among the first: the
/// primitive pays for each cell before it goes on. If it is there, or past the
/// end, CELLS counts those.
#[inline]
fn nth<'l, T: LispContext>(
    n: f64,
    list: &'l LispExp<T>,
    cells: &mut u32,
) -> Option<&'l LispExp<T>> {
    if !(0.0..f64::from(DEBT)).contains(&n) {
        return None;
    }
    let n = n as u32;
    let mut tail = list;
    let mut count = 0;
    while let LispExp::Cons(cell) = tail {
        count += 1;
        if count > n {
            *cells += count;
            return Some(&cell.car);
        }
        tail = &cell.cdr;
    }
    // Past the end there is nil, which is there if the list is a proper one.
    if !matches!(tail, LispExp::Symbol(name) if name.as_str() == "nil") {
        return None;
    }
    *cells += count;
    Some(tail)
}

/// The element at N of ITEMS, if there is one.
#[inline(always)]
fn element<T: LispContext>(items: &LispVec<T>, n: f64) -> Option<&LispExp<T>> {
    let index = n as u32;
    if f64::from(index) != n {
        return None;
    }
    items.get(index as usize)
}

/// The element that `aref` of PARTS comes to where it is, if they are a vector
/// in view and an index that is computed.
#[inline(never)]
fn item<'r, T: LispContext>(
    slots: &'r Slots<T>,
    scope: &Scope<'_, T>,
    parts: &'r Operands<T>,
    cells: &mut u32,
) -> Option<&'r LispExp<T>> {
    let n = number(slots, scope, &parts.1, cells)?;
    match look(slots, &parts.0, cells)? {
        LispExp::Vector(items) => element(items, n),
        _ => None,
    }
}

/// What ONE comes to on VALUE, if it is as easy as most.
#[inline(always)]
fn easy_one<T: LispContext>(one: One, value: &LispExp<T>) -> Option<LispExp<T>> {
    Some(match (one, value) {
        (_, LispExp::Number(n)) if one.is_arithmetic() => LispExp::number(one.apply(*n)),
        (One::Car, LispExp::Cons(cell)) => cell.car.clone(),
        (One::Cdr, LispExp::Cons(cell)) => cell.cdr.clone(),
        _ => LispExp::boolean(easy_test(one, value)?),
    })
}

/// The same for an operation that answers a question.
#[inline(always)]
fn easy_test<T: LispContext>(one: One, value: &LispExp<T>) -> Option<bool> {
    Some(match (one, value) {
        (One::Not | One::NotTest, _) => value.is_nil(),
        (One::IsCons, _) => matches!(value, LispExp::Cons(_)),
        (One::IsString, _) => matches!(value, LispExp::String(_)),
        (One::IsNumber, _) => matches!(value, LispExp::Number(_)),
        (One::IsSymbol, _) => matches!(value, LispExp::Symbol(_)),
        (One::Car, LispExp::Cons(cell)) => cell.car.is_truthy(),
        (One::Cdr, LispExp::Cons(cell)) => cell.cdr.is_truthy(),
        (One::Car | One::Cdr, _) if value.is_nil() => false,
        _ => return None,
    })
}

#[inline(always)]
fn as_number<T: LispContext>(value: &LispExp<T>) -> Option<f64> {
    match value {
        LispExp::Number(n) => Some(*n),
        _ => None,
    }
}

/// The number that TWO makes of X and Y, if it does.
#[inline(always)]
fn arithmetic(two: Two, x: f64, y: f64) -> Option<f64> {
    Some(match two {
        // From zero, as the primitive adds.
        Two::Add => 0.0 + x + y,
        Two::Subtract => x - y,
        Two::Multiply => x * y,
        Two::Divide if y != 0.0 => x / y,
        Two::Max => crate::base::larger(x, y),
        Two::Min => crate::base::smaller(x, y),
        _ => return None,
    })
}

/// What TWO comes to on A and B, if it is as easy as most. OWED gets what it
/// costs besides the step.
#[inline(always)]
fn easy_two<T: LispContext>(
    two: Two,
    a: &LispExp<T>,
    b: &LispExp<T>,
    owed: &mut u32,
) -> Option<LispExp<T>> {
    if let (LispExp::Number(x), LispExp::Number(y)) = (a, b)
        && let Some(number) = arithmetic(two, *x, *y)
    {
        return Some(LispExp::number(number));
    }
    match (two, a, b) {
        (Two::Aref, LispExp::Vector(items), LispExp::Number(n)) => element(items, *n).cloned(),
        (Two::Nth, LispExp::Number(n), list) => nth(*n, list, owed).cloned(),
        _ => comparison(two, a, b, owed).map(LispExp::boolean),
    }
}

/// Whether that is non-nil, if it is an easy one to tell.
#[inline(always)]
fn comparison<T: LispContext>(
    two: Two,
    a: &LispExp<T>,
    b: &LispExp<T>,
    owed: &mut u32,
) -> Option<bool> {
    Some(match (two, a, b) {
        (Two::Compare(order), LispExp::Number(a), LispExp::Number(b)) => order.holds(*a, *b),
        (Two::Same, a, b) => crate::base::is_eq(a, b),
        // One unit for a pair of atoms, as `equal` charges.
        (Two::Equal, LispExp::Symbol(a), LispExp::Symbol(b))
        | (Two::Equal, LispExp::String(a), LispExp::String(b)) => {
            *owed += 1;
            a == b
        }
        (Two::Equal, LispExp::Number(a), LispExp::Number(b)) => {
            *owed += 1;
            a == b
        }
        (Two::Nth, LispExp::Number(n), list) => nth(*n, list, owed)?.is_truthy(),
        (Two::Aref, LispExp::Vector(items), LispExp::Number(n)) => element(items, *n)?.is_truthy(),
        _ => return None,
    })
}

/// Run CODE, that of LAMBDA, once.
fn run<T: LispContext>(
    lambda: &Arc<Lambda<T>>,
    code: &Code<T>,
    framed: bool,
    mut args: Vec<LispExp<T>>,
    spare: &mut Spare<T>,
    ctx: &T,
) -> Result<End<T>, Failure<T>> {
    let simple = lambda.optionals.is_empty() && lambda.rest.is_none();
    if !simple || args.len() != lambda.params.len() {
        parameters(lambda, &mut args)?;
    }
    let slots = Slots::new(args, code.slots);
    let mut run = Run::new(ctx, code, slots, &lambda.env, spare);
    run.lambda = Some(lambda);
    let end = run.body(framed);
    // What a failed run did has its price too. If there is no fuel for that,
    // the interpreter would not have come as far as the failure.
    let paid = run.pay();
    run.spare.give(run.slots.into_empty());
    match paid {
        Ok(()) => end,
        Err(error) => Err(error),
    }
}

/// Whether CALLEE is LAMBDA. A weak reference keeps the address from being that
/// of another.
#[inline(always)]
fn is_that<T: LispContext>(callee: &Weak<Lambda<T>>, lambda: &Arc<Lambda<T>>) -> bool {
    std::ptr::eq(callee.as_ptr(), Arc::as_ptr(lambda))
}

/// The parts of an `if`: the test, and what follows when it is true or not.
type Branches<T> = (Node<T>, Vec<Node<T>>, Vec<Node<T>>);

/// What an operation is done on, and its call for when it is not an easy one.
type Operand<T> = (Node<T>, Call<T>);
type Operands<T> = (Node<T>, Node<T>, Call<T>);

/// What a form with clauses comes to: a value, or the body of a clause.
type Chosen<'n, T> = ControlFlow<LispExp<T>, &'n [Node<T>]>;

/// That of the closure, which has it for as long as the run lasts, or one that
/// the run made in it.
type Scope<'c, T> = Cow<'c, Arc<Env<T>>>;

/// The scope that the run is in: that of the function, or that of the
/// innermost `let` or loop.
#[derive(Clone, Copy)]
struct Inner {
    /// How many scopes were added before it.
    added: usize,
    /// How many were kept before it.
    kept: usize,
    /// Whether it is the one that the run was given, and none of the code's.
    given: bool,
}

/// The scopes lent that something kept: for most runs there are none.
struct Kept<T: LispContext>(Option<Box<KeptScopes<T>>>);

struct KeptScopes<T: LispContext> {
    /// Each with how many there were before. Some are gone.
    scopes: Vec<(usize, Weak<Env<T>>)>,
    count: usize,
    /// How many to have before those that are gone are removed.
    most: usize,
}

/// A call under way.
struct Run<'c, T: LispContext> {
    ctx: &'c T,
    code: &'c Code<T>,
    /// The closure that this is a call of, if it is one. Whoever called it has
    /// it, so it calls itself without one more owner to count, which takes
    /// longer than many a node.
    lambda: Option<&'c Arc<Lambda<T>>>,
    slots: Slots<T>,
    /// What is around the variables: the scope of the closure, and inside it
    /// those with what was bound by name meanwhile, `added` of them.
    scope: Scope<'c, T>,
    added: usize,
    inner: Inner,
    kept: Kept<T>,
    /// The scope lent last, to be lent again. The run alone has it, except
    /// while it is lent.
    frame: Option<Arc<Env<T>>>,
    spare: &'c mut Spare<T>,
    /// Fuel for the nodes evaluated since it was last paid.
    owed: u32,
    /// The last change of functions and macros that was looked into.
    epoch: u64,
    /// Whether something that the code calls has changed since.
    outdated: bool,
}

impl<T: LispContext> Kept<T> {
    /// How many there ever were.
    #[inline(always)]
    fn count(&self) -> usize {
        self.0.as_ref().map_or(0, |kept| kept.count)
    }

    fn scopes(&self) -> &[(usize, Weak<Env<T>>)] {
        self.0.as_ref().map_or(&[], |kept| &kept.scopes)
    }

    fn push(&mut self, scope: &Arc<Env<T>>) {
        let kept = self.0.get_or_insert_with(|| {
            Box::new(KeptScopes {
                scopes: Vec::new(),
                count: 0,
                most: 64,
            })
        });
        if kept.scopes.len() >= kept.most {
            kept.scopes.retain(|(_, scope)| scope.strong_count() > 0);
            kept.most = 64.max(2 * kept.scopes.len());
        }
        kept.scopes.push((kept.count, Arc::downgrade(scope)));
        kept.count += 1;
    }
}

impl<'c, T: LispContext> Run<'c, T> {
    fn new(
        ctx: &'c T,
        code: &'c Code<T>,
        slots: Slots<T>,
        scope: &'c Arc<Env<T>>,
        spare: &'c mut Spare<T>,
    ) -> Self {
        Self {
            ctx,
            code,
            lambda: None,
            slots,
            scope: Cow::Borrowed(scope),
            added: 0,
            inner: Inner {
                added: 0,
                kept: 0,
                given: false,
            },
            kept: Kept(None),
            frame: None,
            spare,
            owed: 0,
            epoch: code.epoch.load(Ordering::Acquire),
            outdated: false,
        }
    }

    // ------------------------------------------------------------- the host

    /// What cannot be paid stays owed. So a loop whose body handles its own
    /// failures, this one among them, ends all the same.
    #[inline(never)]
    fn pay(&mut self) -> Result<(), Failure<T>> {
        if self.owed > 0 {
            if let Err(error) = self.ctx.consume_fuel(self.owed) {
                self.pay_what_it_can();
                return Err(boxed(error));
            }
            self.owed = 0;
        }
        Ok(())
    }

    /// Leave no fuel when there is too little: the interpreter pays for one step
    /// at a time, and fails when there is none.
    #[cold]
    fn pay_what_it_can(&mut self) {
        while self.owed > 1 && self.ctx.consume_fuel(1).is_ok() {
            self.owed -= 1;
        }
    }

    #[inline]
    fn pay_sometimes(&mut self) -> Result<(), Failure<T>> {
        if self.owed < DEBT {
            return Ok(());
        }
        self.pay()
    }

    /// Lend the variables visible at AT, as a scope. To be followed by
    /// [`Self::take_back`], once the borrower has returned.
    fn lend(&mut self, at: Position) -> Arc<Env<T>> {
        if self.inner.given {
            return Arc::clone(&self.scope);
        }
        let env = self.frame.get_or_insert_with(|| {
            Env::with_frame(&self.scope, Frame::new(self.code.locals.clone()))
        });
        let lent = Arc::get_mut(env).expect("only the run has its frame");
        lent.move_into(&self.scope);
        lent.frame()
            .expect("it was made with one")
            .lend(&mut self.slots, at);
        env.clone()
    }

    /// The variables come back from the scope that was lent, or stay there if
    /// something keeps it, and the run finds them there.
    fn take_back(&mut self) {
        if self.inner.given {
            return self.look_at_definitions();
        }
        let mut env = self.frame.take().expect("a scope was lent");
        if let Some(lent) = Arc::get_mut(&mut env) {
            let frame = lent.frame().expect("it was lent with one");
            frame.give_back(&mut self.slots);
            if lent.has_additions() {
                self.add_to_scope(&env);
            }
            self.frame = Some(env);
        } else {
            self.slots = env.with_frame_locked(|frame| frame.share(&env));
            self.kept.push(&env);
            if env.has_shared_additions() {
                self.add_to_scope(&env);
            }
        }
        self.look_at_definitions();
    }

    /// Move what was bound in LENT to where everything sees it that is, or was
    /// made, in the scope that the run is in.
    #[cold]
    fn add_to_scope(&mut self, lent: &Env<T>) {
        if self.added == self.inner.added {
            self.scope = Cow::Owned(Env::new_child(&self.scope));
            self.added += 1;
            for (number, kept) in self.kept.scopes() {
                if *number >= self.inner.kept
                    && let Some(kept) = kept.upgrade()
                {
                    kept.link(&self.scope);
                }
            }
        }
        lent.move_additions(&self.scope);
    }

    /// Enter a scope, and return the one around it.
    #[inline]
    fn enter_scope(&mut self) -> Inner {
        let inner = Inner {
            added: self.added,
            kept: self.kept.count(),
            given: false,
        };
        std::mem::replace(&mut self.inner, inner)
    }

    /// Leave the scope that the run is in for OUTER, the one around it.
    #[inline]
    fn leave_scope(&mut self, outer: Inner) {
        while self.added > self.inner.added {
            let around = self.scope.parent().expect("it was added to one").clone();
            self.scope = Cow::Owned(around);
            self.added -= 1;
        }
        self.inner = outer;
    }

    /// After a call, once its arguments are gone: the closures that kept some
    /// variables may be too.
    #[inline]
    fn look_for_slots(&mut self) {
        if self.slots.some_away() {
            self.slots.come_back();
        }
    }

    /// Something else ran: what this code calls may have been redefined.
    #[inline]
    fn look_at_definitions(&mut self) {
        let now = epoch();
        if now != self.epoch {
            self.epoch = now;
            self.outdated = self.outdated || !self.code.is_right(&self.scope);
        }
    }

    // ------------------------------------------------------------ sequences

    fn body(&mut self, framed: bool) -> Result<End<T>, Failure<T>> {
        let last = self.leading(&self.code.body)?;
        if framed {
            self.ctx.pop_call_frame();
        }
        self.end_with(last)
    }

    /// Evaluate all of NODES but the last, and return that.
    #[inline(always)]
    fn leading<'n>(&mut self, nodes: &'n [Node<T>]) -> Result<Option<&'n Node<T>>, Failure<T>> {
        let Some((last, leading)) = nodes.split_last() else {
            return Ok(None);
        };
        for node in leading {
            self.act(node)?;
        }
        Ok(Some(last))
    }

    #[inline(never)]
    fn all(&mut self, nodes: &[Node<T>]) -> Answer<T> {
        match self.leading(nodes)? {
            Some(last) => self.value(last),
            None => Ok(LispExp::nil()),
        }
    }

    #[inline]
    fn end_with(&mut self, last: Option<&Node<T>>) -> Result<End<T>, Failure<T>> {
        match last {
            Some(last) => self.end(last),
            None => Ok(End::Value(LispExp::nil())),
        }
    }

    fn end_with_all(&mut self, nodes: &[Node<T>]) -> Result<End<T>, Failure<T>> {
        let last = self.leading(nodes)?;
        self.end_with(last)
    }

    // --------------------------------------------------- four ways to a node
    //
    // These nest as deep as the expressions of the closure, for each level of
    // a recursion. So they only choose, and what has something to keep on the
    // stack is in a function of its own.

    /// Evaluate NODE for its effect.
    #[inline]
    fn act(&mut self, node: &Node<T>) -> Result<(), Failure<T>> {
        match node {
            Node::Constant(_) | Node::Local(_) => {
                self.owed += 1;
                Ok(())
            }
            Node::Set(set) => {
                self.owed += 1;
                self.set(&set.0, &set.1)
            }
            Node::If(parts) => {
                self.owed += 1;
                self.act_on_branch(parts)
            }
            Node::Progn(nodes) => {
                self.owed += 1;
                self.act_all(nodes)
            }
            _ => self.discard(node),
        }
    }

    #[inline(never)]
    fn act_on_branch(&mut self, parts: &Branches<T>) -> Result<(), Failure<T>> {
        let branch = self.branch(parts)?;
        self.act_all(branch)
    }

    #[inline(never)]
    fn act_all(&mut self, nodes: &[Node<T>]) -> Result<(), Failure<T>> {
        for node in nodes {
            self.act(node)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn set(&mut self, place: &Place, node: &Node<T>) -> Result<(), Failure<T>> {
        if self.assign_number(place, node).is_some() {
            return Ok(());
        }
        let value = self.value(node)?;
        self.assign(place, value);
        Ok(())
    }

    #[inline(never)]
    fn discard(&mut self, node: &Node<T>) -> Result<(), Failure<T>> {
        self.value(node).map(drop)
    }

    /// Whether NODE is non-nil.
    fn test(&mut self, node: &Node<T>) -> Result<bool, Failure<T>> {
        match node {
            Node::Local(slot) => {
                self.owed += 1;
                Ok(self.slots.is_truthy(*slot))
            }
            Node::And(nodes) => {
                self.owed += 1;
                self.test_all(nodes, true)
            }
            Node::Or(nodes) => {
                self.owed += 1;
                self.test_all(nodes, false)
            }
            Node::One(One::NotTest, _, parts) if !self.outdated => {
                self.owed += 1;
                self.test_not(&parts.0)
            }
            Node::One(one, steps, parts) if !self.outdated => {
                self.owed += 1;
                match steps {
                    0 => self.test_one_in_turn(*one, parts),
                    _ => self.test_one(*one, *steps, parts),
                }
            }
            Node::Two(two, steps, parts) if !self.outdated => {
                self.owed += 1;
                match two {
                    _ if *steps == 0 => self.test_two_in_turn(*two, parts),
                    Two::Compare(order) => self.test_order(*order, *steps, parts),
                    _ => self.test_two(*two, *steps, parts),
                }
            }
            _ => self.test_value(node),
        }
    }

    #[inline(never)]
    fn test_not(&mut self, node: &Node<T>) -> Result<bool, Failure<T>> {
        Ok(!self.test(node)?)
    }

    #[inline(never)]
    fn test_one(
        &mut self,
        one: One,
        mut steps: u32,
        parts: &Operand<T>,
    ) -> Result<bool, Failure<T>> {
        if let Some(value) = look(&self.slots, &parts.0, &mut steps)
            && let Some(truth) = easy_test(one, value)
        {
            self.owed += steps;
            return Ok(truth);
        }
        self.test_one_in_turn(one, parts)
    }

    /// The same when the operand has to be evaluated. It is another function to
    /// leave no more on the stack than that takes, and so are those like it.
    #[inline(never)]
    fn test_one_in_turn(&mut self, one: One, parts: &Operand<T>) -> Result<bool, Failure<T>> {
        let operand = self.value(&parts.0)?;
        self.truth_of_one(one, operand, &parts.1)
    }

    /// Whether all of NODES are non-nil, or ALL is false and one of them is.
    #[inline(never)]
    fn test_all(&mut self, nodes: &[Node<T>], all: bool) -> Result<bool, Failure<T>> {
        for node in nodes {
            if self.test(node)? != all {
                return Ok(!all);
            }
        }
        Ok(all)
    }

    /// The same for a comparison of numbers.
    #[inline(never)]
    fn test_order(
        &mut self,
        order: Order,
        mut steps: u32,
        parts: &Operands<T>,
    ) -> Result<bool, Failure<T>> {
        match self.numbers(parts, &mut steps) {
            Some((x, y)) => {
                self.owed += steps;
                Ok(order.holds(x, y))
            }
            None => self.test_two_in_turn(Two::Compare(order), parts),
        }
    }

    #[inline(never)]
    fn test_two(
        &mut self,
        two: Two,
        mut steps: u32,
        parts: &Operands<T>,
    ) -> Result<bool, Failure<T>> {
        let truth = match two {
            Two::SameText => return self.same_text(steps, parts),
            Two::Aref => item(&self.slots, &self.scope, parts, &mut steps).map(LispExp::is_truthy),
            _ => self
                .views(parts, &mut steps)
                .and_then(|(a, b)| comparison(two, a, b, &mut steps)),
        };
        if let Some(truth) = truth {
            self.owed += steps;
            return Ok(truth);
        }
        self.test_two_in_turn(two, parts)
    }

    /// Whether the two of PARTS are one text.
    #[inline(never)]
    fn same_text(&mut self, mut steps: u32, parts: &Operands<T>) -> Result<bool, Failure<T>> {
        let texts = match self.views(parts, &mut steps) {
            Some((LispExp::String(a), LispExp::String(b))) => Some((a == b, a.len() + b.len())),
            _ => None,
        };
        let Some((same, bytes)) = texts else {
            return self.test_two_in_turn(Two::SameText, parts);
        };
        self.owed += steps;
        self.pay_for_text(bytes, &parts.2)?;
        Ok(same)
    }

    /// Pay for BYTES as the primitive of CALL does, all of them or nothing: what
    /// handles the failure has the fuel that is left.
    fn pay_for_text(&mut self, bytes: usize, call: &Call<T>) -> Result<(), Failure<T>> {
        self.pay_sometimes()?;
        crate::base::charge(self.ctx, bytes).map_err(|error| {
            self.ctx.push_call_frame(&call.name);
            boxed(error)
        })
    }

    #[inline(never)]
    fn test_two_in_turn(&mut self, two: Two, parts: &Operands<T>) -> Result<bool, Failure<T>> {
        let a = self.value(&parts.0)?;
        let b = self.value(&parts.1)?;
        self.truth_of_two(two, a, b, &parts.2)
    }

    #[inline(never)]
    fn test_value(&mut self, node: &Node<T>) -> Result<bool, Failure<T>> {
        self.value(node).map(|value| value.is_truthy())
    }

    /// Evaluate NODE as the last of the closure: a call ends the run, so that
    /// a loop made of calls takes no stack.
    fn end(&mut self, node: &Node<T>) -> Result<End<T>, Failure<T>> {
        match node {
            Node::Then(node) => {
                self.owed += 1;
                self.end(node)
            }
            Node::Macro(parts) if !self.outdated => {
                self.owed += 1;
                self.end(&parts.0)
            }
            Node::Macro(parts) => self.end_with_form(&parts.1),
            Node::If(parts) => {
                self.owed += 1;
                let branch = self.branch(parts)?;
                self.end_with_all(branch)
            }
            Node::Progn(nodes) => {
                self.owed += 1;
                self.end_with_all(nodes)
            }
            Node::Cond(_) => self.end_with_clause(node),
            Node::And(nodes) => {
                self.owed += 1;
                let (last, tests) = nodes.split_last().expect("there is one at least");
                if !self.test_all(tests, true)? {
                    return Ok(End::Value(LispExp::nil()));
                }
                self.end(last)
            }
            Node::Or(nodes) => {
                self.owed += 1;
                self.end_with_first(nodes)
            }
            // The run ends in there, so that nothing has to be unbound.
            Node::Let(bindings, body) => {
                self.owed += 1;
                self.bind(bindings)?;
                self.enter_scope();
                self.end_with_all(body)
            }
            Node::LetSeq(seen, bindings, body) => {
                self.owed += 1;
                self.enter_scope();
                self.bind_in_turn(bindings, *seen)?;
                self.end_with_all(body)
            }
            Node::ConditionCase(slot, body, handlers) => {
                self.end_with_handler(*slot, body, handlers)
            }
            Node::Call(call) if !self.outdated => {
                self.owed += 1;
                self.end_with_call(call)
            }
            Node::Call(call) => self.end_with_form(&call.form),
            Node::Form(form) => self.end_with_form(form),
            _ => self.end_with_value(node),
        }
    }

    #[inline(never)]
    fn end_with_value(&mut self, node: &Node<T>) -> Result<End<T>, Failure<T>> {
        self.value(node).map(End::Value)
    }

    #[inline(never)]
    fn end_with_clause(&mut self, node: &Node<T>) -> Result<End<T>, Failure<T>> {
        match self.clause(node)? {
            ControlFlow::Break(value) => Ok(End::Value(value)),
            ControlFlow::Continue(body) => self.end_with_all(body),
        }
    }

    #[inline(never)]
    fn end_with_first(&mut self, nodes: &[Node<T>]) -> Result<End<T>, Failure<T>> {
        let (last, tests) = nodes.split_last().expect("there is one at least");
        for test in tests {
            let value = self.value(test)?;
            if value.is_truthy() {
                return Ok(End::Value(value));
            }
        }
        self.end(last)
    }

    #[inline(never)]
    fn end_with_handler(
        &mut self,
        slot: Option<usize>,
        body: &Node<T>,
        handlers: &[Handler<T>],
    ) -> Result<End<T>, Failure<T>> {
        match self.handler(slot, body, handlers)? {
            ControlFlow::Break(value) => Ok(End::Value(value)),
            ControlFlow::Continue(body) => {
                self.enter_scope();
                self.end_with_all(body)
            }
        }
    }

    #[inline(never)]
    fn end_with_form(&mut self, form: &Form<T>) -> Result<End<T>, Failure<T>> {
        self.note_expansion(form);
        Ok(End::Form(form.form.clone(), self.lend(form.at)))
    }

    #[inline(never)]
    fn end_with_call(&mut self, call: &Call<T>) -> Result<End<T>, Failure<T>> {
        if !matches!(call.target, Target::Closure(_) | Target::Unknown) {
            return self.call(call).map(End::Value);
        }
        let args = self.values(call)?;
        let callee = match &call.target {
            Target::Closure(callee) if !self.outdated => {
                if self.lambda.is_some_and(|lambda| is_that(callee, lambda)) {
                    self.pay()?;
                    self.ctx.push_call_frame(&call.name);
                    return Ok(End::Again(args));
                }
                callee.upgrade().map(LispExp::Lambda)
            }
            _ => None,
        };
        let callee = match callee {
            Some(callee) => callee,
            None => resolve_function(&call.name, &self.scope)?,
        };
        match callee {
            LispExp::Lambda(lambda) => {
                if let Some(code) = lambda.prepared.latest() {
                    call.expect_slots(code);
                }
                self.pay()?;
                self.ctx.push_call_frame(&call.name);
                Ok(End::Call(lambda, args))
            }
            callee => self.call_value(call, &callee, args).map(End::Value),
        }
    }

    /// The value of NODE. This only chooses, as those above, and whatever it
    /// calls takes its place on the stack: so it takes none.
    fn value(&mut self, node: &Node<T>) -> Answer<T> {
        self.owed += 1;
        match node {
            Node::Constant(value) => Ok(value.clone()),
            Node::Local(slot) => Ok(self.slots.get(*slot)),
            Node::Variable(name) => self.variable(name),
            Node::Then(node) => self.value(node),
            Node::Macro(parts) if !self.outdated => self.value(&parts.0),
            Node::Macro(parts) => self.value_of_form(&parts.1),
            Node::Set(set) => self.value_of_set(&set.0, &set.1),
            Node::SetAll(sets) => self.value_of_sets(sets),
            Node::Store(parts) => self.store(parts),
            Node::If(parts) => self.value_of_branch(parts),
            Node::Cond(_) => self.value_of_cond(node),
            Node::And(nodes) => self.last(nodes),
            Node::Or(nodes) => self.first(nodes),
            Node::Progn(nodes) => self.all(nodes),
            Node::Prog(kept, nodes) => self.value_among(*kept, nodes),
            Node::Let(bindings, body) => self.value_of_let(bindings, body),
            Node::LetSeq(..) => self.value_of_let_seq(node),
            Node::While(parts) => self.value_of_while(parts),
            Node::Dolist(parts) => self.dolist(parts),
            Node::Dotimes(parts) => self.dotimes(parts),
            Node::Vector(nodes) => self.vector(nodes),
            Node::Closure(template) => self.make_closure(template),
            Node::UnwindProtect(parts) => self.unwind_protect(&parts.0, &parts.1),
            Node::Catch(parts) => self.catch(&parts.0, &parts.1),
            Node::ConditionCase(..) => self.value_of_condition_case(node),
            Node::One(one, 0, parts) if !self.outdated => self.one_in_turn(*one, parts),
            Node::One(one, steps, parts) if !self.outdated => {
                self.value_of_one(*one, *steps, parts)
            }
            Node::Two(two, 0, parts) if !self.outdated => self.two_in_turn(*two, parts),
            Node::Two(two, steps, parts) if !self.outdated => match two.is_arithmetic() {
                true => self.value_of_numbers(*two, *steps, parts),
                false => self.value_of_two(*two, *steps, parts),
            },
            Node::Call(call) if !self.outdated => self.call(call),
            Node::One(_, _, parts) => self.value_of_form(&parts.1.form),
            Node::Two(_, _, parts) => self.value_of_form(&parts.2.form),
            Node::Call(call) => self.value_of_form(&call.form),
            Node::Form(form) => self.value_of_a_form(form),
        }
    }

    /// The branch of an `if` to take.
    #[inline]
    fn branch<'n>(&mut self, parts: &'n Branches<T>) -> Result<&'n [Node<T>], Failure<T>> {
        let (test, then, other) = parts;
        Ok(if self.test(test)? { then } else { other })
    }

    #[inline(never)]
    fn value_of_branch(&mut self, parts: &Branches<T>) -> Answer<T> {
        let branch = self.branch(parts)?;
        self.all(branch)
    }

    /// The last of NODES if all are non-nil, or nil.
    #[inline(never)]
    fn last(&mut self, nodes: &[Node<T>]) -> Answer<T> {
        let (last, tests) = nodes.split_last().expect("there is one at least");
        if !self.test_all(tests, true)? {
            return Ok(LispExp::nil());
        }
        self.value(last)
    }

    #[inline(never)]
    fn value_of_set(&mut self, place: &Place, node: &Node<T>) -> Answer<T> {
        if let Some(number) = self.assign_number(place, node) {
            return Ok(LispExp::number(number));
        }
        let value = self.value(node)?;
        self.assign(place, value.clone());
        Ok(value)
    }

    #[inline(never)]
    fn value_of_sets(&mut self, sets: &[(Place, Node<T>)]) -> Answer<T> {
        let mut value = LispExp::nil();
        for (place, node) in sets {
            value = self.value_of_set(place, node)?;
        }
        Ok(value)
    }

    #[inline(never)]
    fn value_of_one(&mut self, one: One, mut steps: u32, parts: &Operand<T>) -> Answer<T> {
        let answer = if one.is_arithmetic() {
            number(&self.slots, &self.scope, &parts.0, &mut steps)
                .map(|n| LispExp::number(one.apply(n)))
        } else {
            look(&self.slots, &parts.0, &mut steps).and_then(|value| easy_one(one, value))
        };
        if let Some(answer) = answer {
            self.owed += steps;
            return Ok(answer);
        }
        self.one_in_turn(one, parts)
    }

    #[inline(never)]
    fn one_in_turn(&mut self, one: One, parts: &Operand<T>) -> Answer<T> {
        let operand = self.value(&parts.0)?;
        self.one(one, operand, &parts.1)
    }

    /// The value of an operation that makes a number of two.
    #[inline(never)]
    fn value_of_numbers(&mut self, two: Two, mut steps: u32, parts: &Operands<T>) -> Answer<T> {
        if let Some((x, y)) = self.numbers(parts, &mut steps)
            && let Some(number) = arithmetic(two, x, y)
        {
            self.owed += steps;
            return Ok(LispExp::number(number));
        }
        self.two_in_turn(two, parts)
    }

    #[inline(never)]
    fn value_of_two(&mut self, two: Two, mut steps: u32, parts: &Operands<T>) -> Answer<T> {
        let answer = match two {
            Two::SameText => return self.same_text(steps, parts).map(LispExp::boolean),
            Two::Aref => item(&self.slots, &self.scope, parts, &mut steps).cloned(),
            _ => self
                .views(parts, &mut steps)
                .and_then(|(a, b)| easy_two(two, a, b, &mut steps)),
        };
        if let Some(answer) = answer {
            self.owed += steps;
            return Ok(answer);
        }
        self.two_in_turn(two, parts)
    }

    /// The operands of an operation on numbers, if they are computed.
    #[inline(always)]
    fn numbers(&self, parts: &Operands<T>, cells: &mut u32) -> Option<(f64, f64)> {
        let x = number(&self.slots, &self.scope, &parts.0, cells)?;
        let y = number(&self.slots, &self.scope, &parts.1, cells)?;
        Some((x, y))
    }

    /// Those of another, if they are in view.
    #[inline(always)]
    fn views<'r>(
        &'r self,
        parts: &'r Operands<T>,
        cells: &mut u32,
    ) -> Option<(&'r LispExp<T>, &'r LispExp<T>)> {
        let a = look(&self.slots, &parts.0, cells)?;
        let b = look(&self.slots, &parts.1, cells)?;
        Some((a, b))
    }

    #[inline(never)]
    fn two_in_turn(&mut self, two: Two, parts: &Operands<T>) -> Answer<T> {
        let a = self.value(&parts.0)?;
        let b = self.value(&parts.1)?;
        self.two(two, a, b, &parts.2)
    }

    #[inline(never)]
    fn value_of_cond(&mut self, node: &Node<T>) -> Answer<T> {
        // `clause` counts the step, which is also a way in for `end`.
        self.owed -= 1;
        match self.clause(node)? {
            ControlFlow::Break(value) => Ok(value),
            ControlFlow::Continue(body) => self.all(body),
        }
    }

    /// The first of NODES that is non-nil, or the last.
    #[inline(never)]
    fn first(&mut self, nodes: &[Node<T>]) -> Answer<T> {
        let (last, tests) = nodes.split_last().expect("there is one at least");
        for test in tests {
            let value = self.value(test)?;
            if value.is_truthy() {
                return Ok(value);
            }
        }
        self.value(last)
    }

    /// The value of the node at KEPT, with all of NODES evaluated.
    #[inline(never)]
    fn value_among(&mut self, kept: usize, nodes: &[Node<T>]) -> Answer<T> {
        let (before, rest) = nodes.split_at(kept);
        let (first, after) = rest.split_first().expect("the kept one is there");
        self.act_all(before)?;
        let value = self.value(first)?;
        self.act_all(after)?;
        Ok(value)
    }

    #[inline(never)]
    fn value_of_let(&mut self, bindings: &[Binding<T>], body: &[Node<T>]) -> Answer<T> {
        self.bind(bindings)?;
        let outer = self.enter_scope();
        let result = self.all(body);
        self.unbind(bindings, outer);
        result
    }

    #[inline(never)]
    fn value_of_let_seq(&mut self, node: &Node<T>) -> Answer<T> {
        let Node::LetSeq(seen, bindings, body) = node else {
            unreachable!("it is a `let*`");
        };
        let outer = self.enter_scope();
        let result = match self.bind_in_turn(bindings, *seen) {
            Ok(()) => self.all(body),
            Err(error) => Err(error),
        };
        self.unbind(bindings, outer);
        result
    }

    #[inline(never)]
    fn value_of_while(&mut self, parts: &While<T>) -> Answer<T> {
        self.turns_of_while(parts, None)
    }

    /// The turns of a `while` from here on. UNDER_WAY is the value of the last
    /// one, if the test for the next has been passed.
    #[inline(never)]
    fn turns_of_while(&mut self, parts: &While<T>, under_way: Option<LispExp<T>>) -> Answer<T> {
        let body = parts.body.split_last();
        let mut late = 0;
        let mut tested = under_way.is_some();
        let mut value = under_way.unwrap_or_else(LispExp::nil);
        while tested || self.test(&parts.test)? {
            if self.is_late(&parts.spot, &mut late) {
                return self.go_on(&parts.spot, |run, node| match node {
                    Node::While(parts) => run.turns_of_while(parts, Some(value)),
                    _ => unreachable!("it is the same loop"),
                });
            }
            tested = false;
            self.pay_sometimes()?;
            if let Some((last, leading)) = body {
                self.act_all(leading)?;
                let new = match last {
                    Node::Set(set) => {
                        self.owed += 1;
                        self.value_of_set(&set.0, &set.1)
                    }
                    _ => self.value(last),
                };
                release(std::mem::replace(&mut value, new?));
            }
        }
        Ok(value)
    }

    #[inline(never)]
    fn vector(&mut self, nodes: &[Node<T>]) -> Answer<T> {
        let mut items = Vec::with_capacity(nodes.len());
        for node in nodes {
            items.push(self.value(node)?);
        }
        Ok(LispExp::vec(items))
    }

    #[inline(never)]
    fn make_closure(&mut self, template: &Template<T>) -> Answer<T> {
        let env = self.lend(template.at);
        let closure = LispExp::lambda(Lambda {
            params: template.params.clone(),
            optionals: template.optionals.clone(),
            rest: template.rest.clone(),
            body: template.body.clone(),
            env,
            doc: None,
            #[cfg(feature = "native-kernels")]
            kernel: None,
            prepared: Prepared::shared(&template.prepared),
        });
        self.take_back();
        Ok(closure)
    }

    #[inline(never)]
    fn value_of_condition_case(&mut self, node: &Node<T>) -> Answer<T> {
        let Node::ConditionCase(slot, body, handlers) = node else {
            unreachable!("it is a `condition-case`");
        };
        let slot = *slot;
        self.owed -= 1;
        let body = match self.handler(slot, body, handlers)? {
            ControlFlow::Break(value) => return Ok(value),
            ControlFlow::Continue(body) => body,
        };
        let outer = self.enter_scope();
        let result = self.all(body);
        self.leave_scope(outer);
        if let Some(slot) = slot {
            self.slots.unbind(slot);
        }
        result
    }

    // ------------------------------------------------------------ variables

    #[inline(never)]
    fn variable(&self, name: &Name) -> Answer<T> {
        self.scope
            .variable(name)
            .ok_or_else(|| boxed(EvalError::UnboundVariable(name.to_string())))
    }

    /// Assign a variable of the closure the number that NODE makes of others, if
    /// that is what it does.
    #[inline(always)]
    fn assign_number(&mut self, place: &Place, node: &Node<T>) -> Option<f64> {
        let (Place::Slot(slot), false) = (place, self.outdated) else {
            return None;
        };
        let mut steps = match node {
            Node::One(one, steps, _) if one.is_arithmetic() && *steps > 0 => steps + 1,
            Node::Two(two, steps, _) if two.is_arithmetic() && *steps > 0 => steps + 1,
            _ => return None,
        };
        let number = number_inside(&self.slots, &self.scope, node, &mut steps)?;
        self.owed += steps;
        self.slots.set(*slot, LispExp::number(number));
        Some(number)
    }

    fn assign(&mut self, place: &Place, value: LispExp<T>) {
        match place {
            Place::Slot(slot) => self.slots.set(*slot, value),
            Place::Outside(name) => {
                if let Err(unbound) = self.scope.assign(name, value) {
                    self.scope.bind_root_variable(name.clone(), unbound);
                }
            }
        }
    }

    #[inline(never)]
    fn store(&mut self, parts: &(Place, Vec<Node<T>>, Node<T>)) -> Answer<T> {
        let (place, path, value) = parts;
        let mut indices = Vec::with_capacity(path.len());
        for index in path {
            indices.push(self.value(index)?);
        }
        let value = self.value(value)?;
        let put = |slot: &mut LispExp<T>| store(slot, &indices, value.clone());
        let stored = match place {
            Place::Slot(slot) => Some(self.slots.change(*slot, put)),
            Place::Outside(name) => {
                let mut stored = None;
                self.scope
                    .change(name, &mut |slot| stored = Some(put(slot)));
                stored
            }
        };
        let unbound = || match place {
            Place::Outside(name) => EvalError::UnboundVariable(name.to_string()),
            Place::Slot(_) => unreachable!("a slot has a value"),
        };
        let (copied, _released) = stored.ok_or_else(unbound)??;
        crate::base::charge(self.ctx, copied)?;
        Ok(value)
    }

    fn initial(&mut self, binding: &Binding<T>) -> Answer<T> {
        match &binding.value {
            Some(value) => self.value(value),
            None => Ok(LispExp::nil()),
        }
    }

    fn bind(&mut self, bindings: &[Binding<T>]) -> Result<(), Failure<T>> {
        for binding in bindings {
            let value = self.initial(binding)?;
            self.slots.bind(binding.slot, value);
        }
        Ok(())
    }

    /// Bind one after the other. If they can be SEEN meanwhile, each is
    /// unbound until its turn, and then gets its value where it is.
    fn bind_in_turn(&mut self, bindings: &[Binding<T>], seen: bool) -> Result<(), Failure<T>> {
        if !seen {
            return self.bind(bindings);
        }
        for binding in bindings {
            self.slots.unbind(binding.slot);
        }
        for binding in bindings {
            let value = self.initial(binding)?;
            self.slots.set(binding.slot, value);
        }
        Ok(())
    }

    /// Release the values at the end of their scope, not at that of the run.
    fn unbind(&mut self, bindings: &[Binding<T>], outer: Inner) {
        self.leave_scope(outer);
        for binding in bindings {
            self.slots.unbind(binding.slot);
        }
    }

    // --------------------------------------------------------- control forms

    /// What a `cond` comes to.
    fn clause<'n>(&mut self, node: &'n Node<T>) -> Result<Chosen<'n, T>, Failure<T>> {
        let Node::Cond(clauses) = node else {
            unreachable!("only a `cond` has clauses");
        };
        self.owed += 1;
        for clause in clauses {
            if clause.body.is_empty() {
                let value = self.value(&clause.test)?;
                if value.is_truthy() {
                    return Ok(ControlFlow::Break(value));
                }
            } else if self.test(&clause.test)? {
                return Ok(ControlFlow::Continue(&clause.body));
            }
        }
        Ok(ControlFlow::Break(LispExp::nil()))
    }

    /// Before a turn of the loop at SPOT, whether to go on with better code: the
    /// macros in it have been expanded, or what it calls has been redefined.
    /// LATE counts the turns for which that was so.
    #[inline]
    fn is_late(&self, spot: &Spot<T>, late: &mut u32) -> bool {
        let improvable = spot.expands && self.code.improvable.load(Ordering::Relaxed);
        if !improvable && !self.outdated {
            return false;
        }
        *late += 1;
        *late >= spot.patience
    }

    /// Resolve the loop at SPOT, which is under way, again, and do REST in a
    /// run with that code and all that this one has.
    #[inline(never)]
    fn go_on<R>(&mut self, spot: &Spot<T>, rest: impl FnOnce(&mut Run<'_, T>, &Node<T>) -> R) -> R {
        let scope = Arc::clone(&self.scope);
        let code = compile_again(spot, &self.code.locals, &scope, epoch(), self.ctx);
        let mut slots = std::mem::replace(&mut self.slots, Slots::none());
        slots.make_room(code.slots);
        let mut run = Run {
            added: self.added,
            inner: self.inner,
            kept: Kept(self.kept.0.take()),
            owed: self.owed,
            ..Run::new(self.ctx, &code, slots, &scope, self.spare)
        };
        let result = rest(&mut run, &code.body[0]);
        self.slots = run.slots;
        if let Cow::Owned(scope) = run.scope {
            self.scope = Cow::Owned(scope);
        }
        self.added = run.added;
        self.kept = run.kept;
        self.owed = run.owed;
        self.look_at_definitions();
        result
    }

    #[inline(never)]
    fn dolist(&mut self, parts: &Loop<T>) -> Answer<T> {
        let list = self.value(&parts.over)?;
        if !matches!(list, LispExp::Cons(_)) && !list.is_nil() {
            return Err(boxed(EvalError::WrongArgumentType {
                expected: "List".into(),
                got: list,
            }));
        }
        self.slots.bind(parts.slot, LispExp::nil());
        // The list lasts as long as the loop, so its cells can be borrowed.
        let mut tail = &list;
        let items = std::iter::from_fn(|| match tail {
            LispExp::Cons(cell) => {
                tail = &cell.cdr;
                Some(cell.car.clone())
            }
            _ => None,
        });
        self.each(parts, items)
    }

    #[inline(never)]
    fn dotimes(&mut self, parts: &Loop<T>) -> Answer<T> {
        let count = match self.value(&parts.over)? {
            LispExp::Number(count) => count as i64,
            got => {
                return Err(boxed(EvalError::WrongArgumentType {
                    expected: "Number".into(),
                    got,
                }));
            }
        };
        self.slots.bind(parts.slot, LispExp::number(0.0));
        self.each(parts, (0..count).map(|i| LispExp::number(i as f64)))
    }

    /// The loop on ITEMS, in a scope that has its variable.
    #[inline]
    fn each(&mut self, parts: &Loop<T>, items: impl Iterator<Item = LispExp<T>>) -> Answer<T> {
        let outer = self.enter_scope();
        let turns = self.turns(parts, &mut items.peekable());
        let result = match (turns, &parts.result) {
            (Err(error), _) => Err(error),
            (Ok(()), Some(result)) => self.value(result),
            (Ok(()), None) => Ok(LispExp::nil()),
        };
        self.leave_scope(outer);
        self.slots.unbind(parts.slot);
        result
    }

    /// The turns of a loop from here on. Its variable is the same in all.
    #[inline(never)]
    fn turns<I: Iterator<Item = LispExp<T>>>(
        &mut self,
        parts: &Loop<T>,
        items: &mut Peekable<I>,
    ) -> Result<(), Failure<T>> {
        let mut late = 0;
        while let Some(item) = items.next() {
            self.owed += 1;
            self.pay_sometimes()?;
            self.slots.set(parts.slot, item);
            self.act_all(&parts.body)?;
            if self.is_late(&parts.spot, &mut late) && items.peek().is_some() {
                return self.go_on(&parts.spot, |run, node| match node {
                    Node::Dolist(parts) | Node::Dotimes(parts) => run.turns(parts, items),
                    _ => unreachable!("it is the same loop"),
                });
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn unwind_protect(&mut self, body: &Node<T>, cleanups: &[Node<T>]) -> Answer<T> {
        let ctx = self.ctx;
        let result = self.value(body);
        // What the body did is paid for before the cleanups, which may have
        // fuel of their own.
        let paid = self.pay();
        let owed = std::mem::take(&mut self.owed);
        let result = result.and_then(|value| paid.map(|()| value));
        // Preserve the body's failure frames while discarding cleanup frames.
        let depth_after_body = ctx.call_frame_depth();
        let mut clean_up = || {
            let mut failure = None;
            for cleanup in cleanups {
                let done = self.act(cleanup);
                if let Err(error) = self.pay().and(done) {
                    failure.get_or_insert(error);
                }
            }
            failure
        };
        let failure = match cleanups {
            [] => None,
            _ => ctx.with_unwind(&mut clean_up),
        };
        // What the cleanups could not pay was their failure, not the body's.
        self.owed = owed;
        ctx.truncate_call_frames(depth_after_body);
        match (result, failure) {
            (Err(error), Some(cleanup)) => {
                ctx.log_diagnostic(&format!(
                    "[WARNING] unwind-protect cleanup also failed: {cleanup:?}"
                ));
                Err(error)
            }
            (Ok(_), Some(cleanup)) => Err(cleanup),
            (result, None) => result,
        }
    }

    #[inline(never)]
    fn catch(&mut self, tag: &Node<T>, body: &[Node<T>]) -> Answer<T> {
        let tag = self.value(tag)?;
        let depth_before = self.ctx.call_frame_depth();
        match self.all(body) {
            Err(error) => match *error {
                EvalError::Throw { tag: thrown, value } if thrown == tag => {
                    self.ctx.truncate_call_frames(depth_before);
                    Ok(value)
                }
                error => Err(boxed(error)),
            },
            result => result,
        }
    }

    /// Evaluate BODY: its value, or the body of the handler of its failure,
    /// which is then in SLOT.
    fn handler<'n>(
        &mut self,
        slot: Option<usize>,
        body: &Node<T>,
        handlers: &'n [Handler<T>],
    ) -> Result<Chosen<'n, T>, Failure<T>> {
        self.owed += 1;
        let depth_before = self.ctx.call_frame_depth();
        let error = match self.value(body) {
            Ok(value) => return Ok(ControlFlow::Break(value)),
            Err(error)
                if matches!(*error, EvalError::Throw { .. } | EvalError::YieldNotAllowed) =>
            {
                return Err(error);
            }
            Err(error) => error,
        };
        let symbol = error_symbol(&error);
        let matching = |handler: &&Handler<T>| condition_matches(&handler.condition, &symbol);
        let Some(handler) = handlers.iter().find(matching) else {
            return Err(error);
        };
        // Discard the handled failure's frames before another evaluation can fail.
        self.ctx.truncate_call_frames(depth_before);
        if let Some(slot) = slot {
            let data = LispExp::cons(symbol, error_data(&error));
            self.slots.bind(slot, data);
        }
        Ok(ControlFlow::Continue(&handler.body))
    }

    // ----------------------------------------------------------------- calls

    /// Let the interpreter evaluate FORM, and pay for it.
    #[inline(never)]
    fn value_of_form(&mut self, form: &Form<T>) -> Answer<T> {
        self.owed -= 1;
        self.pay()?;
        let env = self.lend(form.at);
        let result = eval(&form.form, env, self.ctx);
        self.take_back();
        self.look_for_slots();
        result.map_err(boxed)
    }

    /// The same for a form that has no other node.
    #[inline(never)]
    fn value_of_a_form(&mut self, form: &Form<T>) -> Answer<T> {
        self.note_expansion(form);
        self.value_of_form(form)
    }

    /// After this, a macro will have an expansion for the next version.
    fn note_expansion(&self, form: &Form<T>) {
        if form.expands {
            self.code.improvable.store(true, Ordering::Relaxed);
        }
    }

    fn values(&mut self, call: &Call<T>) -> Result<Vec<LispExp<T>>, Failure<T>> {
        let room = call.room.load(Ordering::Relaxed);
        let mut args = self.spare.take();
        args.reserve(call.args.len().max(room));
        for arg in &call.args {
            args.push(self.value(arg)?);
        }
        Ok(args)
    }

    #[inline]
    fn call(&mut self, call: &Call<T>) -> Answer<T> {
        match (&call.target, &call.args[..]) {
            // The operands of a primitive are only borrowed: a few of them
            // need no vector.
            (Target::Plain(_) | Target::Primitive(_), []) => self.call_with_none(call),
            (Target::Plain(_) | Target::Primitive(_), [a]) => self.call_with_one(call, a),
            (Target::Plain(_) | Target::Primitive(_), [a, b]) => self.call_with_two(call, a, b),
            _ => self.call_with_all(call),
        }
    }

    #[inline(never)]
    fn call_with_none(&mut self, call: &Call<T>) -> Answer<T> {
        self.primitive(call, &[])
    }

    #[inline(never)]
    fn call_with_one(&mut self, call: &Call<T>, a: &Node<T>) -> Answer<T> {
        let args = [self.value(a)?];
        let result = self.primitive(call, &args);
        drop(args);
        self.look_for_slots();
        result
    }

    #[inline(never)]
    fn call_with_two(&mut self, call: &Call<T>, a: &Node<T>, b: &Node<T>) -> Answer<T> {
        let args = [self.value(a)?, self.value(b)?];
        let result = self.primitive(call, &args);
        drop(args);
        self.look_for_slots();
        result
    }

    #[inline(never)]
    fn call_with_all(&mut self, call: &Call<T>) -> Answer<T> {
        let args = self.values(call)?;
        let result = match &call.target {
            Target::Closure(callee) if !self.outdated => match self.lambda {
                Some(lambda) if is_that(callee, lambda) => self.closure(call, lambda, args),
                // It has no owner here once it has returned: if something
                // redefines it, it is gone at once, with what it alone kept.
                _ => match callee.upgrade() {
                    Some(callee) => self.closure(call, &callee, args),
                    None => self.call_again(call, args),
                },
            },
            _ => self.call_with_values(call, args),
        };
        self.look_for_slots();
        result
    }

    #[inline(never)]
    fn call_with_values(&mut self, call: &Call<T>, mut args: Vec<LispExp<T>>) -> Answer<T> {
        let result = match &call.target {
            _ if self.outdated => return self.call_again(call, args),
            Target::Plain(_) | Target::Primitive(_) => self.primitive(call, &args),
            Target::Native(native) => self.native(call, &native.callback, &args),
            Target::Closure(_) | Target::Unknown => return self.call_again(call, args),
        };
        args.clear();
        self.spare.give(args);
        result
    }

    /// Call what the name of CALL means now: a redefinition came in the way of
    /// the arguments, or there was nothing to call before.
    #[cold]
    #[inline(never)]
    fn call_again(&mut self, call: &Call<T>, args: Vec<LispExp<T>>) -> Answer<T> {
        let callee = resolve_function(&call.name, &self.scope)?;
        self.call_value(call, &callee, args)
    }

    fn call_value(
        &mut self,
        call: &Call<T>,
        callee: &LispExp<T>,
        args: Vec<LispExp<T>>,
    ) -> Answer<T> {
        match callee {
            LispExp::Lambda(lambda) => self.closure(call, lambda, args),
            LispExp::Primitive(primitive) => self.host(call, &args, primitive.pointer),
            LispExp::Native(native) => self.native(call, &native.callback, &args),
            _ => {
                self.ctx.push_call_frame(&call.name);
                Err(boxed(EvalError::UncorrectFunctionDefinition))
            }
        }
    }

    fn closure(
        &mut self,
        call: &Call<T>,
        callee: &Arc<Lambda<T>>,
        args: Vec<LispExp<T>>,
    ) -> Answer<T> {
        let ctx = self.ctx;
        self.pay()?;
        ctx.push_call_frame(&call.name);
        let step = match ready(callee, ctx) {
            Some(code) => {
                call.expect_slots(code);
                enter_with(callee, code, true, args, self.spare, ctx)
            }
            None => interpret(callee, &args, ctx),
        };
        let result = match step {
            Ok(EvalStep::Done(value)) => Ok(value),
            step => finish(step, ctx),
        };
        self.look_at_definitions();
        result
    }

    #[inline]
    fn primitive(&mut self, call: &Call<T>, args: &[LispExp<T>]) -> Answer<T> {
        match &call.target {
            _ if self.outdated => self.call_again(call, args.to_vec()),
            Target::Plain(pointer) => self.plain(call, args, *pointer),
            Target::Primitive(pointer) => self.host(call, args, *pointer),
            _ => unreachable!("only for primitives"),
        }
    }

    fn plain(
        &mut self,
        call: &Call<T>,
        args: &[LispExp<T>],
        pointer: LispPrimitive<T>,
    ) -> Answer<T> {
        self.pay_sometimes()?;
        let result = pointer(args, Arc::clone(&self.scope), self.ctx);
        if result.is_err() {
            self.ctx.push_call_frame(&call.name);
        }
        result.map_err(boxed)
    }

    fn host(
        &mut self,
        call: &Call<T>,
        args: &[LispExp<T>],
        pointer: LispPrimitive<T>,
    ) -> Answer<T> {
        self.lending(call, |env, ctx| pointer(args, env, ctx))
    }

    fn native(
        &mut self,
        call: &Call<T>,
        callback: &crate::LispNative<T>,
        args: &[LispExp<T>],
    ) -> Answer<T> {
        self.lending(call, |env, ctx| callback(args, env, ctx))
    }

    fn lending(
        &mut self,
        call: &Call<T>,
        callee: impl FnOnce(Arc<Env<T>>, &T) -> Result<LispExp<T>, EvalError<T>>,
    ) -> Answer<T> {
        self.pay()?;
        self.ctx.push_call_frame(&call.name);
        let env = self.lend(call.form.at);
        let result = callee(env, self.ctx);
        self.take_back();
        if result.is_ok() {
            self.ctx.pop_call_frame();
        }
        result.map_err(boxed)
    }

    // ------------------------------------------------------------ operations

    /// What ONE comes to on OPERAND.
    #[inline(never)]
    fn one(&mut self, one: One, operand: LispExp<T>, call: &Call<T>) -> Answer<T> {
        if self.outdated {
            return self.call_again(call, vec![operand]);
        }
        if let Some(answer) = easy_one(one, &operand) {
            release(operand);
            return Ok(answer);
        }
        if let (One::Length, LispExp::Vector(items)) = (one, &operand) {
            self.owed = self
                .owed
                .saturating_add(u32::try_from(items.len()).unwrap_or(u32::MAX));
            return Ok(LispExp::number(items.len() as f64));
        }
        let Target::Plain(pointer) = call.target else {
            unreachable!("operations are plain primitives");
        };
        self.plain(call, &[operand], pointer)
    }

    /// Whether that is non-nil.
    #[inline(never)]
    fn truth_of_one(
        &mut self,
        one: One,
        operand: LispExp<T>,
        call: &Call<T>,
    ) -> Result<bool, Failure<T>> {
        if !self.outdated
            && let Some(truth) = easy_test(one, &operand)
        {
            release(operand);
            return Ok(truth);
        }
        self.one(one, operand, call).map(|value| value.is_truthy())
    }

    /// What TWO comes to on A and B.
    #[inline(never)]
    fn two(&mut self, two: Two, a: LispExp<T>, b: LispExp<T>, call: &Call<T>) -> Answer<T> {
        if self.outdated {
            return self.call_again(call, vec![a, b]);
        }
        if two == Two::Cons {
            return Ok(LispExp::cons(a, b));
        }
        if let Some(answer) = easy_two(two, &a, &b, &mut self.owed) {
            release(a);
            release(b);
            return Ok(answer);
        }
        if let (Two::SameText, LispExp::String(a), LispExp::String(b)) = (two, &a, &b) {
            self.pay_for_text(a.len() + b.len(), call)?;
            return Ok(LispExp::boolean(a == b));
        }
        let Target::Plain(pointer) = call.target else {
            unreachable!("operations are plain primitives");
        };
        self.plain(call, &[a, b], pointer)
    }

    #[inline(never)]
    fn truth_of_two(
        &mut self,
        two: Two,
        a: LispExp<T>,
        b: LispExp<T>,
        call: &Call<T>,
    ) -> Result<bool, Failure<T>> {
        if !self.outdated
            && let Some(truth) = comparison(two, &a, &b, &mut self.owed)
        {
            release(a);
            release(b);
            return Ok(truth);
        }
        self.two(two, a, b, call).map(|value| value.is_truthy())
    }
}
