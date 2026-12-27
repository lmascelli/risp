//! Variadic numeric comparisons.
use super::*;

const COMPARE_DOC: &str = "(= NUMBER &rest NUMBERS): Return t if all arguments are \
                 numerically equal, nil otherwise. Requires at least one \
                 argument.\n\n\
                 Example:\n\
                 (= 1 1 1) => t\n\
                 (= 1 1 2) => nil\n\
                 (= 3)     => t";

fn primitive_compare<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    compare_chain(args, |a, b| a == b)
}

const LT_DOC: &str = "(< NUMBER &rest NUMBERS): Return t if the arguments are in \
                 strictly increasing numeric order, nil otherwise.\n\n\
                 Example:\n\
                 (< 1 2 3) => t\n\
                 (< 1 3 2) => nil";

fn primitive_lt<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    compare_chain(args, |a, b| a < b)
}

const GT_DOC: &str = "(> NUMBER &rest NUMBERS): Return t if the arguments are in \
                 strictly decreasing numeric order, nil otherwise.\n\n\
                 Example:\n\
                 (> 3 2 1) => t\n\
                 (> 3 1 2) => nil";

fn primitive_gt<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    compare_chain(args, |a, b| a > b)
}

const LE_DOC: &str = "(<= NUMBER &rest NUMBERS): Return t if the arguments are in \
                 non-decreasing numeric order, nil otherwise.\n\n\
                 Example:\n\
                 (<= 1 1 2) => t\n\
                 (<= 2 1)   => nil";

fn primitive_le<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    compare_chain(args, |a, b| a <= b)
}

const GE_DOC: &str = "(>= NUMBER &rest NUMBERS): Return t if the arguments are in \
                 non-increasing numeric order, nil otherwise.\n\n\
                 Example:\n\
                 (>= 2 1 1) => t\n\
                 (>= 1 2)   => nil";

fn primitive_ge<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    compare_chain(args, |a, b| a >= b)
}

/// The larger of A and B, or the other one when one is not a number.
///
/// `f64::max` is the same, but leaves open which of 0 and -0 it gives, and the
/// answer changes with the processor. A kernel has to give the same one.
pub(crate) fn larger(a: f64, b: f64) -> f64 {
    if a > b || b.is_nan() { a } else { b }
}

/// The smaller of A and B, as [`larger`].
pub(crate) fn smaller(a: f64, b: f64) -> f64 {
    if a < b || b.is_nan() { a } else { b }
}

const MAX_DOC: &str = "(max NUMBER &rest NUMBERS): Return the largest of the \
                 arguments.\n\n\
                 Example:\n\
                 (max 1 5 3) => 5";

fold_numbers!(primitive_max, larger);

const MIN_DOC: &str = "(min NUMBER &rest NUMBERS): Return the smallest of the \
                 arguments.\n\n\
                 Example:\n\
                 (min 1 5 3) => 1";

fold_numbers!(primitive_min, smaller);

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("=", primitive_compare, COMPARE_DOC);
    into.function("<", primitive_lt, LT_DOC);
    into.function(">", primitive_gt, GT_DOC);
    into.function("<=", primitive_le, LE_DOC);
    into.function(">=", primitive_ge, GE_DOC);
    into.function("max", primitive_max, MAX_DOC);
    into.function("min", primitive_min, MIN_DOC);
}
