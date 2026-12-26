//! Kernels: the functions `defkernel` defines, which declare the types of
//! their parameters and of their result.
//!
//! A kernel is a closure like the ones `defun` makes, and is called, printed
//! and documented as they are. Only the signature is checked when it is
//! defined; the types are a promise about the calls, not a check of them.
//!
//! With the feature `native-kernels`, a kernel also has machine code, which
//! answers the calls that keep the promise: see `native`. Without it, the
//! types serve no purpose, and nothing else is different.
//!
//! Design: `doc/architettura-interprete.typ, <kernel>`.
use crate::base::{Registry, expect_symbol, resolve_function};
use crate::environment::Name;
use crate::{
    Env, EvalError, Lambda, LispContext, LispExp, exact_arity, form_to_data, parse_definition,
};
use std::sync::Arc;

#[cfg(feature = "native-kernels")]
pub(crate) mod native;

/// The type of a parameter, or of the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Type {
    Number,
    Boolean,
    /// Of numbers, and of nothing else.
    Vector,
    String,
}

impl Type {
    const ALL: [Self; 4] = [Self::Number, Self::Boolean, Self::Vector, Self::String];

    /// What a signature calls it.
    fn name(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Vector => "vector",
            Self::String => "string",
        }
    }
}

/// What a kernel declares.
#[derive(Clone, Debug)]
#[cfg_attr(
    not(feature = "native-kernels"),
    expect(dead_code, reason = "the interpreter has no use for the types")
)]
struct Signature {
    params: Vec<Type>,
    result: Type,
}

/// The name and the closure over `env` that `args`, what follows `defkernel`,
/// defines: `NAME ((PARAMETER TYPE)...) TYPE [DOCSTRING] BODY...`.
///
/// # Errors
///
/// The errors of `defun` for what the two have in common, and
/// [`EvalError::WrongArgumentType`] for a parameter that is no pair and for a
/// type that is none of [`Type::ALL`].
pub(crate) fn parse_kernel<T: LispContext>(
    args: &[LispExp<T>],
    env: &Arc<Env<T>>,
) -> Result<(Name, Lambda<T>), EvalError<T>> {
    let [name, params, result, body @ ..] = args else {
        return Err(EvalError::DefunNotCorrectExpression);
    };
    if body.is_empty() {
        return Err(EvalError::DefunNotCorrectExpression);
    }
    let params: &[LispExp<T>] = match params {
        LispExp::Form(params) => params,
        other if other.is_nil() => &[],
        _ => return Err(EvalError::DefunParamsAreNotAList),
    };
    let params = params.iter().map(parse_param);
    let (names, params) = params.collect::<Result<(Vec<_>, Vec<_>), _>>()?;
    let result = parse_type(result)?;
    let signature = Signature { params, result };
    // Without the types it is what follows `defun`.
    let mut definition = vec![name.clone(), LispExp::form(names)];
    definition.extend_from_slice(body);
    let (name, lambda) = parse_definition(&definition, env)?;
    let lambda = with_signature(lambda, name, signature);
    Ok((name.clone(), lambda))
}

/// The closure of the kernel NAME, ready to be compiled.
#[cfg(feature = "native-kernels")]
fn with_signature<T: LispContext>(
    mut lambda: Lambda<T>,
    name: &Name,
    signature: Signature,
) -> Lambda<T> {
    lambda.kernel = Some(Arc::new(native::Kernel::new(name.clone(), signature)));
    lambda
}

/// The closure of a kernel, which this build only interprets.
#[cfg(not(feature = "native-kernels"))]
fn with_signature<T: LispContext>(lambda: Lambda<T>, _: &Name, _: Signature) -> Lambda<T> {
    lambda
}

/// The name in `(PARAMETER TYPE)`, still a symbol, and the type.
fn parse_param<T: LispContext>(param: &LispExp<T>) -> Result<(LispExp<T>, Type), EvalError<T>> {
    let pair: &[LispExp<T>] = match param {
        LispExp::Form(pair) => pair,
        _ => &[],
    };
    let [symbol @ LispExp::Symbol(name), kind] = pair else {
        return Err(unexpected("(SYMBOL TYPE)", param));
    };
    // `defun` would read `&optional` and `&rest` as markers.
    if name.starts_with('&') {
        return Err(EvalError::DefunInvalidParameterName(name.to_string()));
    }
    Ok((symbol.clone(), parse_type(kind)?))
}

fn parse_type<T: LispContext>(kind: &LispExp<T>) -> Result<Type, EvalError<T>> {
    let named = |name: &str| Type::ALL.into_iter().find(|kind| kind.name() == name);
    match kind {
        LispExp::Symbol(name) => named(name),
        _ => None,
    }
    .ok_or_else(|| unexpected("number, boolean, vector or string", kind))
}

/// A part of a signature that is not what `expected` says.
fn unexpected<T: LispContext>(expected: &str, got: &LispExp<T>) -> EvalError<T> {
    EvalError::WrongArgumentType {
        expected: expected.into(),
        got: form_to_data(got),
    }
}

const KERNEL_STATUS_DOC: &str = "(kernel-status SYMBOL): Return how the kernel named SYMBOL runs, \
     as a list that begins with a symbol, or nil if SYMBOL does not name a function that \
     `defkernel' defined.\n\n\
     (pending) is a kernel to compile: that happens the first time it is called, and again \
     after a kernel or a macro it uses is redefined. (compiled) is one that runs as machine \
     code, and (loaded) is one whose machine code was saved before, and not compiled now. \
     (refused WHY) is one that cannot be compiled, for the reason that the string WHY gives, \
     and is interpreted. (interpreted) is any kernel while the variable `kernel-compilation' \
     is nil.\n\n\
     (unavailable) is the answer of a Risp without a compiler, of any function: there kernels \
     are interpreted as the others are.\n\n\
     Example:\n\
     (defkernel twice ((n number)) number (* 2 n))\n\
     (kernel-status 'twice) => (pending)\n\
     (kernel-status 'car)   => nil";

fn primitive_kernel_status<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let name = expect_symbol(&args[0])?;
    let status = resolve_function(name, &env)
        .ok()
        .and_then(|function| status(&function));
    Ok(status.map_or_else(LispExp::nil, LispExp::proper_list))
}

/// The elements of the status of FUNCTION, if it is a kernel.
#[cfg(feature = "native-kernels")]
fn status<T: LispContext>(function: &LispExp<T>) -> Option<Vec<LispExp<T>>> {
    match function {
        LispExp::Lambda(lambda) => native::status(lambda),
        _ => None,
    }
}

/// Nothing tells a kernel from the other functions in this build.
#[cfg(not(feature = "native-kernels"))]
fn status<T: LispContext>(_: &LispExp<T>) -> Option<Vec<LispExp<T>>> {
    Some(vec![LispExp::symbol("unavailable".into())])
}

/// Register this module's primitives and Lisp docstrings.
pub(crate) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("kernel-status", primitive_kernel_status, KERNEL_STATUS_DOC);
}
