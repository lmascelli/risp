//! Host-independent Lisp primitives, grouped by domain.
//!
//! Shared macros and argument helpers live here; each submodule registers its
//! own implementations and Lisp docstrings through [`setup_base_env`].

use crate::{
    Env, EvalError, LispContext, LispExp, Parser, VARIABLE_DOCUMENTATION, arity_between,
    bind_lambda_args, eval, exact_arity, expand_macro, form_to_data, kernel, parse_definition,
    resume_frames, some_arguments,
};
use std::{
    collections::HashSet,
    ops::ControlFlow,
    sync::{Arc, RwLock},
};

macro_rules! nil {
    () => {
        LispExp::nil()
    };
}
use crate::prepared;
use crate::{LispPrimitive, SharedAtom, SharedHashTable};

// Generate function items because primitives are registered as bare function pointers.

/// A primitive answering t or nil for one argument's shape.
macro_rules! predicate {
    ($name:ident, $pattern:pat) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            _ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            exact_arity(args, 1)?;
            Ok(LispExp::boolean(matches!(&args[0], $pattern)))
        }
    };
    ($name:ident, not $pattern:pat) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            _ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            exact_arity(args, 1)?;
            Ok(LispExp::boolean(!matches!(&args[0], $pattern)))
        }
    };
}

/// A primitive taking one number and giving one back.
macro_rules! number_op {
    ($name:ident, $method:ident) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            _ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            exact_arity(args, 1)?;
            Ok(LispExp::number(expect_number(&args[0])?.$method()))
        }
    };
}

/// A primitive taking one string and giving one back.
macro_rules! string_op {
    ($name:ident, $method:ident) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            exact_arity(args, 1)?;
            let text = expect_string(&args[0])?;
            charge(ctx, text.len())?;
            Ok(LispExp::string(text.$method()))
        }
    };
}

/// A primitive folding one or more numbers down to one.
macro_rules! fold_numbers {
    ($name:ident, $function:ident) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            _ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            some_arguments(args)?;
            let mut folded = expect_number(&args[0])?;
            for arg in &args[1..] {
                folded = $function(folded, expect_number(arg)?);
            }
            Ok(LispExp::number(folded))
        }
    };
}

/// A primitive listing every name in one of the environment's namespaces.
macro_rules! name_list {
    ($name:ident, $names:ident) => {
        fn $name<T: LispContext>(
            _args: &[LispExp<T>],
            env: Arc<Env<T>>,
            _ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            Ok(LispExp::proper_list(
                env.$names().into_iter().map(LispExp::string).collect(),
            ))
        }
    };
}

/// A primitive that does nothing but raise its own kind of non-local exit.
macro_rules! raise {
    ($name:ident, $variant:ident { $first:ident, $second:ident }) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            _ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            exact_arity(args, 2)?;
            Err(EvalError::$variant {
                $first: args[0].clone(),
                $second: args[1].clone(),
            })
        }
    };
}

/// The number an argument holds.
///
/// # Errors
///
/// Returns [`EvalError::WrongArgumentType`] for any other value.
pub fn expect_number<T: LispContext>(exp: &LispExp<T>) -> Result<f64, EvalError<T>> {
    if let LispExp::Number(n) = exp {
        Ok(*n)
    } else {
        Err(EvalError::WrongArgumentType {
            expected: "Number".into(),
            got: exp.clone(),
        })
    }
}

/// The whole number an argument holds.
///
/// # Errors
///
/// Signals `wrong-type-argument` with data `(integerp VALUE)`, as Emacs does,
/// for a fraction, an infinity or NaN; a value that is not a number is
/// refused as [`expect_number`] refuses it.
pub fn expect_integer<T: LispContext>(exp: &LispExp<T>) -> Result<f64, EvalError<T>> {
    let n = expect_number(exp)?;
    if n.fract() != 0.0 || !n.is_finite() {
        return Err(EvalError::Signal {
            symbol: LispExp::symbol("wrong-type-argument".into()),
            data: LispExp::proper_list(vec![LispExp::symbol("integerp".into()), exp.clone()]),
        });
    }
    Ok(n)
}

/// The name of a symbol argument.
pub(crate) fn expect_symbol<T: LispContext>(
    exp: &LispExp<T>,
) -> Result<&Arc<String>, EvalError<T>> {
    if let LispExp::Symbol(name) = exp {
        Ok(name)
    } else {
        Err(EvalError::WrongArgumentType {
            expected: "Symbol".into(),
            got: exp.clone(),
        })
    }
}

/// The `args-out-of-range` condition, carrying `values` as its data.
pub(crate) fn out_of_range<T: LispContext>(values: Vec<LispExp<T>>) -> EvalError<T> {
    EvalError::Signal {
        symbol: LispExp::symbol("args-out-of-range".into()),
        data: LispExp::proper_list(values),
    }
}

/// Charge the host for `units` of work.
///
/// A count past `u32::MAX` is paid in successive charges of at most
/// `u32::MAX` units, so it never costs less than its full size.
///
/// # Errors
///
/// Returns the error of [`LispContext::consume_fuel`] when the host refuses.
pub fn charge<T: LispContext>(ctx: &T, mut units: usize) -> Result<(), EvalError<T>> {
    loop {
        let part = units.min(u32::MAX as usize);
        ctx.consume_fuel(part as u32)?;
        units -= part;
        if units == 0 {
            return Ok(());
        }
    }
}

/// The element at index `n` of a list, or nil past its end, charging one
/// fuel unit per cell when it is reached.
fn charged_nth<T: LispContext>(
    list: &LispExp<T>,
    n: usize,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    let mut tail = list;
    let mut index = 0usize;
    while let LispExp::Cons(cell) = tail {
        charge(ctx, 1)?;
        if index == n {
            return Ok(cell.car.clone());
        }
        index += 1;
        tail = &cell.cdr;
    }
    Ok(LispExp::nil())
}

/// Whether `a` and `b` are `equal`, charging one fuel unit per pair of nodes
/// compared: comparing two atoms costs one unit, two long lists one per
/// element and cell visited before they differ.
fn charged_equal<T: LispContext>(
    a: &LispExp<T>,
    b: &LispExp<T>,
    ctx: &T,
) -> Result<bool, EvalError<T>> {
    match (a, b) {
        // Most keys are atoms: there is nothing in them to be compared later.
        (LispExp::Symbol(a), LispExp::Symbol(b)) | (LispExp::String(a), LispExp::String(b)) => {
            ctx.consume_fuel(1)?;
            Ok(a == b)
        }
        _ => a.equal_visiting(b, || charge(ctx, 1)),
    }
}

/// Whether `items` holds an element `equal` to `item`, charging each
/// comparison as `charged_equal` does: at least one unit per element.
fn charged_contains<T: LispContext>(
    items: &[LispExp<T>],
    item: &LispExp<T>,
    ctx: &T,
) -> Result<bool, EvalError<T>> {
    for candidate in items {
        if charged_equal(candidate, item, ctx)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The `eq` comparison for `find_member` and `find_assoc`: one fuel unit.
fn charged_eq<T: LispContext>(
    a: &LispExp<T>,
    b: &LispExp<T>,
    ctx: &T,
) -> Result<bool, EvalError<T>> {
    charge(ctx, 1)?;
    Ok(predicates::is_eq(a, b))
}

/// Collect a list or vector argument, charging one fuel unit per element.
///
/// # Errors
///
/// As [`expect_list`].
pub fn expect_list_or_vector<T: LispContext>(
    exp: &LispExp<T>,
    ctx: &T,
) -> Result<Vec<LispExp<T>>, EvalError<T>> {
    match exp {
        LispExp::Vector(items) => {
            charge(ctx, items.len())?;
            Ok(items.to_vec())
        }
        other => expect_list(other, ctx),
    }
}

/// Collect a list argument into a vector, charging one fuel unit per element.
///
/// Each cell is paid for when it is reached, before its element is copied, so
/// a budget that runs out stops the walk there instead of after the whole list
/// is collected. A dotted tail is ignored.
///
/// # Errors
///
/// Returns [`EvalError::WrongArgumentType`] for a value that is not a list,
/// or the host's refusal to pay for a cell.
pub fn expect_list<T: LispContext>(
    exp: &LispExp<T>,
    ctx: &T,
) -> Result<Vec<LispExp<T>>, EvalError<T>> {
    match exp {
        LispExp::Cons(_) => {
            let mut items = Vec::new();
            let mut tail = exp;
            while let LispExp::Cons(cell) = tail {
                charge(ctx, 1)?;
                items.push(cell.car.clone());
                tail = &cell.cdr;
            }
            Ok(items)
        }
        other if other.is_nil() => Ok(vec![]),
        other => Err(EvalError::WrongArgumentType {
            expected: "List".into(),
            got: other.clone(),
        }),
    }
}

/// Pay for a list or vector argument as [`expect_list_or_vector`] does, and
/// return how many elements it has, and a way through them that copies none.
///
/// # Errors
///
/// As [`expect_list`].
fn paid_elements<'s, T: LispContext>(
    sequence: &'s LispExp<T>,
    ctx: &T,
) -> Result<(usize, impl Iterator<Item = &'s LispExp<T>>), EvalError<T>> {
    let mut count = 0;
    let mut tail = sequence;
    while let LispExp::Cons(cell) = tail {
        charge(ctx, 1)?;
        count += 1;
        tail = &cell.cdr;
    }
    let mut items: &[LispExp<T>] = &[];
    match sequence {
        LispExp::Cons(_) => {}
        LispExp::Vector(vector) => {
            charge(ctx, vector.len())?;
            count = vector.len();
            items = vector;
        }
        other if other.is_nil() => {}
        other => {
            return Err(EvalError::WrongArgumentType {
                expected: "List".into(),
                got: other.clone(),
            });
        }
    }
    let mut tail = sequence;
    let cars = std::iter::from_fn(move || match tail {
        LispExp::Cons(cell) => {
            tail = &cell.cdr;
            Some(&cell.car)
        }
        _ => None,
    });
    Ok((count, items.iter().chain(cars)))
}

/// Call `visit` with each element of a proper list or a vector, in order,
/// until it breaks with a value; `None` when it never does.
///
/// Each element is paid for, one fuel unit, when it is reached, and nothing
/// is copied: a search that stops early costs what it looked at. A dotted
/// tail is an error once the walk gets there.
fn each_element<T: LispContext, R>(
    sequence: &LispExp<T>,
    ctx: &T,
    mut visit: impl FnMut(&LispExp<T>) -> Result<ControlFlow<R>, EvalError<T>>,
) -> Result<Option<R>, EvalError<T>> {
    if let LispExp::Vector(items) = sequence {
        for item in items.iter() {
            charge(ctx, 1)?;
            if let ControlFlow::Break(found) = visit(item)? {
                return Ok(Some(found));
            }
        }
        return Ok(None);
    }
    let mut tail = sequence;
    while let LispExp::Cons(cell) = tail {
        charge(ctx, 1)?;
        if let ControlFlow::Break(found) = visit(&cell.car)? {
            return Ok(Some(found));
        }
        tail = &cell.cdr;
    }
    if !tail.is_nil() {
        return Err(EvalError::WrongArgumentType {
            expected: "Proper list or vector".into(),
            got: sequence.clone(),
        });
    }
    Ok(None)
}

/// Accept cons values, including dotted lists, and nil as list-valued bindings.
fn is_list_value<T: LispContext>(exp: &LispExp<T>) -> bool {
    matches!(exp, LispExp::Cons(_)) || exp.is_nil()
}

/// Borrow a string argument's text; a caller that keeps it copies it.
///
/// # Errors
///
/// Returns [`EvalError::WrongArgumentType`] for any other value.
pub fn expect_string<T: LispContext>(exp: &LispExp<T>) -> Result<&str, EvalError<T>> {
    if let LispExp::String(s) = exp {
        Ok(s.as_str())
    } else {
        Err(EvalError::WrongArgumentType {
            expected: "String".into(),
            got: exp.clone(),
        })
    }
}

fn format_number(n: f64) -> String {
    const EXACT_INTEGER_LIMIT: f64 = 9_007_199_254_740_992.0;

    if n.is_finite() && n.fract() == 0.0 && n.abs() < EXACT_INTEGER_LIMIT {
        format!("{}", n as i64)
    } else {
        format!("{}", n)
    }
}

/// Format a value for display: strings without quotes, symbols by name, and
/// collections in Lisp notation. Numbers use the display formatter.
///
/// This is presentation text, not a serialization format.
pub fn lisp_display<T: LispContext>(exp: &LispExp<T>) -> String {
    match exp {
        LispExp::String(s) => (**s).clone(),
        LispExp::Symbol(s) => (**s).clone(),
        LispExp::Number(n) => format_number(*n),
        other if other.is_nil() => "nil".into(),
        other => format!("{:?}", other),
    }
}

/// Invoke a lambda, primitive, or symbol in the function namespace.
///
/// `call_args` must already be evaluated. A lambda runs in its captured scope;
/// native functions receive `env`. Symbol aliases resolve in `env`'s function
/// namespace. This helper does not push a backtrace frame for the target or
/// open a fuel scope. Lisp yields from these callbacks are not supported.
///
/// # Errors
///
/// Returns [`EvalError::UndefinedFunction`] for an unbound function symbol,
/// [`EvalError::UncorrectFunctionDefinition`] for a non-callable value, or
/// propagates argument and evaluation failures from the callee.
pub fn call_callable<T: LispContext>(
    func: &LispExp<T>,
    call_args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    match func {
        LispExp::Lambda(lambda) => {
            #[cfg(feature = "native-kernels")]
            if let Some(kernel) = &lambda.kernel
                && let Some(result) = kernel::native::call(kernel, lambda, call_args, ctx)
            {
                return result;
            }
            if let Some(result) = prepared::call(lambda, call_args, ctx) {
                return result;
            }
            let call_frame = bind_lambda_args(lambda, call_args)?;
            if lambda.body.is_empty() {
                return Ok(LispExp::nil());
            }
            for exp in &lambda.body[0..lambda.body.len() - 1] {
                eval(exp, call_frame.clone(), ctx)?;
            }
            eval(
                lambda
                    .body
                    .last()
                    .expect("Failed to get the last expression in the function call"),
                call_frame,
                ctx,
            )
        }
        LispExp::Primitive(primitive) => (primitive.pointer)(call_args, env, ctx),
        LispExp::Native(native) => (native.callback)(call_args, env, ctx),
        LispExp::Symbol(name) => {
            let target = resolve_function(name, &env)?;
            call_callable(&target, call_args, env, ctx)
        }
        _ => Err(EvalError::UncorrectFunctionDefinition),
    }
}

/// Look up `name` in the function namespace and follow symbol aliases.
///
/// Returns the first non-symbol binding. A missing link reports its own name;
/// a cycle reports [`EvalError::UncorrectFunctionDefinition`].
pub(crate) fn resolve_function<T: LispContext>(
    name: &Arc<String>,
    env: &Env<T>,
) -> Result<LispExp<T>, EvalError<T>> {
    let mut target = env
        .function(name)
        .ok_or_else(|| EvalError::UndefinedFunction(name.to_string()))?;

    let mut visited = HashSet::new();

    while let LispExp::Symbol(alias) = &target {
        if !visited.insert(alias.clone()) {
            return Err(EvalError::UncorrectFunctionDefinition);
        }

        target = env
            .function(alias)
            .ok_or_else(|| EvalError::UndefinedFunction(alias.to_string()))?;
    }

    Ok(target)
}

/// Return the first entry of an association list whose car matches the key.
///
/// Walks the cells in place, as `find_member` does, rather than copying the
/// list first. `matches` pays for each comparison, at least one fuel unit; an
/// entry that is not a cons cell costs one unit and is skipped, and a dotted
/// tail is not an entry.
fn find_assoc<T: LispContext>(
    args: &[LispExp<T>],
    ctx: &T,
    matches: impl Fn(&LispExp<T>, &LispExp<T>, &T) -> Result<bool, EvalError<T>>,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    if !is_list_value(&args[1]) {
        return Err(EvalError::WrongArgumentType {
            expected: "List".into(),
            got: args[1].clone(),
        });
    }
    let mut tail = &args[1];
    while let LispExp::Cons(cell) = tail {
        let hit = match &cell.car {
            LispExp::Cons(entry) => matches(&entry.car, &args[0], ctx)?,
            _ => {
                charge(ctx, 1)?;
                false
            }
        };
        if hit {
            return Ok(cell.car.clone());
        }
        tail = &cell.cdr;
    }
    Ok(LispExp::nil())
}

/// The tail of a list starting at the first element that `matches` the item;
/// `matches` pays for each comparison, at least one fuel unit per cell.
fn find_member<T: LispContext>(
    args: &[LispExp<T>],
    ctx: &T,
    matches: impl Fn(&LispExp<T>, &LispExp<T>, &T) -> Result<bool, EvalError<T>>,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    if !is_list_value(&args[1]) {
        return Err(EvalError::WrongArgumentType {
            expected: "List".into(),
            got: args[1].clone(),
        });
    }
    let mut tail = &args[1];
    while let LispExp::Cons(cell) = tail {
        if matches(&cell.car, &args[0], ctx)? {
            return Ok(tail.clone());
        }
        tail = &cell.cdr;
    }
    // As with expect_list, a dotted tail is not a searchable element.
    Ok(LispExp::nil())
}

fn compare_chain<T: LispContext>(
    args: &[LispExp<T>],
    op: fn(f64, f64) -> bool,
) -> Result<LispExp<T>, EvalError<T>> {
    some_arguments(args)?;
    // One pass, without collecting the numbers: an argument that is not a
    // number is an error even after a pair that already fails.
    let mut previous = expect_number(&args[0])?;
    let mut holds = true;
    for arg in &args[1..] {
        let current = expect_number(arg)?;
        holds = holds && op(previous, current);
        previous = current;
    }
    Ok(LispExp::boolean(holds))
}

// Submodules must follow the macros they use because `macro_rules!` has textual scope.
mod associations;
mod atoms;
mod characters;
mod cl_sequences;
mod collections;
mod comparisons;
mod fibers;
mod functions;
mod hash_tables;
mod inspect;
mod json;
mod list_tools;
mod lists;
mod math;
mod predicates;
mod prelude;
mod readable;
mod seq_functions;
mod sequences;
mod string_tools;
mod strings;
mod symbols;

#[cfg(feature = "native-kernels")]
pub(crate) use collections::filled;
pub(crate) use comparisons::{larger, smaller};
pub(crate) use inspect::documented_call;
#[cfg(feature = "native-kernels")]
pub(crate) use math::{Rounding, arithmetic_error, modulo, power, round_number};
pub(crate) use predicates::is_eq;

/// Register native functions and their Lisp docstrings in an environment.
///
/// Risp installs its own primitives through this, and a host can do the same.
///
/// # Example
///
/// ```
/// use risp::native::{Registry, expect_number};
/// use risp::{Env, EvalError, LispContext, LispExp, Parser, eval, exact_arity, setup_base_env};
/// use std::sync::Arc;
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Host;
/// impl LispContext for Host {}
///
/// fn double(
///     args: &[LispExp<Host>],
///     _env: Arc<Env<Host>>,
///     _ctx: &Host,
/// ) -> Result<LispExp<Host>, EvalError<Host>> {
///     exact_arity(args, 1)?;
///     Ok(LispExp::number(expect_number(&args[0])? * 2.0))
/// }
///
/// let env = Env::new_root();
/// setup_base_env(env.clone());
/// Registry::new(&env).function(
///     "host-double",
///     double,
///     "(host-double NUMBER): Return twice NUMBER.",
/// );
/// let form = Parser::new("(function-arglist 'host-double)").next().unwrap();
/// let arguments = LispExp::proper_list(vec![LispExp::string("NUMBER".into())]);
/// assert_eq!(eval(&form, env, &Host).unwrap(), arguments);
/// ```
pub struct Registry<'a, T: LispContext> {
    env: &'a Arc<Env<T>>,
}

impl<'a, T: LispContext> Registry<'a, T> {
    /// A registry whose functions are bound in `env`.
    pub fn new(env: &'a Arc<Env<T>>) -> Self {
        Self { env }
    }

    /// Register a primitive with documentation starting `(name ARGS): ...`.
    ///
    /// That call is the primitive's declared signature: a function pointer
    /// has no parameter names, so `function-arglist` reads them there, with
    /// `&optional` and `&rest` as in a Lisp parameter list.
    pub fn function(&self, name: &str, pointer: LispPrimitive<T>, doc: &'static str) {
        self.env
            .set_function(name.into(), LispExp::primitive(pointer, Some(doc.into())));
    }
}

/// Install the standard Lisp primitives and macros into `env`.
///
/// Existing function and macro bindings with the same names are replaced.
pub fn setup_base_env<T: LispContext>(env: Arc<Env<T>>) {
    let into = Registry::new(&env);
    associations::install(&into);
    atoms::install(&into);
    cl_sequences::install(&into);
    collections::install(&into);
    comparisons::install(&into);
    fibers::install(&into);
    functions::install(&into);
    hash_tables::install(&into);
    inspect::install(&into);
    json::install(&into);
    list_tools::install(&into);
    lists::install(&into);
    math::install(&into);
    predicates::install(&into);
    readable::install(&into);
    seq_functions::install(&into);
    sequences::install(&into);
    string_tools::install(&into);
    strings::install(&into);
    symbols::install(&into);
    kernel::install(&into);
    prepared::know_primitives(&env);
    // After the primitives: the macros expand with some of them.
    prelude::install(&env);
}
