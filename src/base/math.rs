//! Arithmetic on `f64` values. `%` and `mod` name the same primitive.
use super::*;

const SUM_DOC: &str = "(+ &rest NUMBERS): Return the sum of NUMBERS. With no arguments, \
                 returns 0.\n\n\
                 Example:\n\
                 (+ 1 2 3) => 6\n\
                 (+)       => 0";

const SUBTRACTION_DOC: &str = "(- NUMBER &rest SUBTRAHENDS): Subtract each of \
                 SUBTRAHENDS from NUMBER. With a single argument, negates it.\n\n\
                 Example:\n\
                 (- 10 3 2) => 5\n\
                 (- 5)      => -5";

const MOD_DOC: &str = "(mod NUMBER DIVISOR): Return the remainder of dividing NUMBER by \
                 DIVISOR. Signals on a DIVISOR of zero. `%' is the same function under its other \
                 name.\n\n\
                 Example:\n\
                 (mod 7 3) => 1\n\
                 (% 7 3)   => 1";

const PERCENT_DOC: &str = "(% NUMBER DIVISOR): Return the remainder of dividing NUMBER by \
                 DIVISOR. The same function as `mod', under the name C and its descendants use.\n\n\
                 Example:\n\
                 (% 7 3) => 1";

fn primitive_sum<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    let mut sum = 0.0;
    for arg in args {
        if let LispExp::Number(number) = arg {
            sum += number;
        } else {
            return Err(EvalError::WrongArgumentType {
                expected: "Number".into(),
                got: arg.clone(),
            });
        }
    }
    Ok(LispExp::number(sum))
}

fn primitive_subtraction<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.is_empty() {
        Err(EvalError::WrongNumberOfArguments {
            expected: 1,
            got: 0,
        })
    } else {
        let first = expect_number(&args[0])?;
        if args.len() == 1 {
            Ok(LispExp::number(-first))
        } else {
            let mut result = first;
            for arg in &args[1..] {
                result -= expect_number(arg)?;
            }
            Ok(LispExp::number(result))
        }
    }
}

const MUL_DOC: &str = "(* &rest NUMBERS): Return the product of NUMBERS. With no \
                 arguments, returns 1.\n\n\
                 Example:\n\
                 (* 2 3 4) => 24\n\
                 (*)       => 1";

fn primitive_mul<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    let mut product = 1.0;
    for arg in args {
        product *= expect_number(arg)?;
    }
    Ok(LispExp::number(product))
}

const DIV_DOC: &str = "(/ NUMBER &rest DIVISORS): Divide NUMBER by each of DIVISORS \
                 in turn. With a single argument, returns its reciprocal. \
                 Signals a runtime error on division by zero.\n\n\
                 Example:\n\
                 (/ 20 2 5) => 2\n\
                 (/ 4)      => 0.25\n\
                 (/ 1 0)    => error, division by zero";

fn primitive_div<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    some_arguments(args)?;
    let first = expect_number(&args[0])?;
    if args.len() == 1 {
        if first == 0.0 {
            return Err(EvalError::RuntimeMessage(
                "Arithmetic error: division by zero".into(),
            ));
        }
        return Ok(LispExp::number(1.0 / first));
    }
    let mut result = first;
    for arg in &args[1..] {
        let divisor = expect_number(arg)?;
        if divisor == 0.0 {
            return Err(EvalError::RuntimeMessage(
                "Arithmetic error: division by zero".into(),
            ));
        }
        result /= divisor;
    }
    Ok(LispExp::number(result))
}

fn primitive_mod<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let a = expect_number(&args[0])?;
    let b = expect_number(&args[1])?;
    if b == 0.0 {
        return Err(EvalError::RuntimeMessage(
            "Arithmetic error: division by zero".into(),
        ));
    }
    let r = a % b;
    let result = if r != 0.0 && (r < 0.0) != (b < 0.0) {
        r + b
    } else {
        r
    };
    Ok(LispExp::number(result))
}

const N_1PLUS_DOC: &str = "(1+ NUMBER): Return NUMBER plus one.\n\n\
                 Example:\n\
                 (1+ 4) => 5";

fn primitive_1plus<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::number(expect_number(&args[0])? + 1.0))
}

const N_1MINUS_DOC: &str = "(1- NUMBER): Return NUMBER minus one.\n\n\
                 Example:\n\
                 (1- 4) => 3";

fn primitive_1minus<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::number(expect_number(&args[0])? - 1.0))
}

const ABS_DOC: &str = "(abs NUMBER): Return the absolute value of NUMBER.\n\n\
                 Example:\n\
                 (abs -5) => 5\n\
                 (abs 5)  => 5";

number_op!(primitive_abs, abs);

/// A primitive rounding a number to an integer its own way.
macro_rules! to_integer {
    ($name:ident, $method:ident) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            _ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            exact_arity(args, 1)?;
            // Adding zero turns the -0 a small negative number gives into 0.
            Ok(LispExp::number(expect_number(&args[0])?.$method() + 0.0))
        }
    };
}

const FLOOR_DOC: &str = "(floor NUMBER): Return the largest integer not greater than NUMBER. \
                 Negative numbers round away from zero, so (floor -1.5) is -2.\n\n\
                 Needed because `/' here is division, not integer division: (/ 1 3) is \
                 0.3333333, and anything counting rows and columns wants the 0.\n\n\
                 Example:\n\
                 (floor (/ 7 3)) => 2";

to_integer!(primitive_floor, floor);

const CEILING_DOC: &str = "(ceiling NUMBER): Return the smallest integer not less than NUMBER.\n\n\
                 Example:\n\
                 (ceiling (/ 7 3)) => 3\n\
                 (ceiling -1.5)    => -1";

to_integer!(primitive_ceiling, ceil);

const ROUND_DOC: &str = "(round NUMBER): Return the integer closest to NUMBER. Halfway between two, \
                 it is the one farther from zero: (round 2.5) is 3 and (round -2.5) is -3.\n\n\
                 Example:\n\
                 (round (/ 7 3)) => 2\n\
                 (round (/ 8 3)) => 3";

to_integer!(primitive_round, round);

const TRUNCATE_DOC: &str = "(truncate NUMBER): Return NUMBER without its fraction, which rounds \
                 toward zero: negative numbers too, unlike `floor'.\n\n\
                 Example:\n\
                 (truncate 1.7)  => 1\n\
                 (truncate -1.7) => -1";

to_integer!(primitive_truncate, trunc);

fn arithmetic_error<T: LispContext>(what: &str) -> EvalError<T> {
    EvalError::RuntimeMessage(format!("Arithmetic error: {what}"))
}

const SQRT_DOC: &str = "(sqrt NUMBER): Return the square root of NUMBER. Signals a runtime error \
                 when NUMBER is negative.\n\n\
                 Example:\n\
                 (sqrt 9) => 3";

fn primitive_sqrt<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let n = expect_number(&args[0])?;
    if n < 0.0 {
        return Err(arithmetic_error("square root of a negative number"));
    }
    Ok(LispExp::number(n.sqrt()))
}

const EXPT_DOC: &str = "(expt BASE EXPONENT): Return BASE raised to the power EXPONENT. Signals a \
                 runtime error when there is no such number, as for 0 to a negative power \
                 and a negative BASE to a fraction, or when it is too large.\n\n\
                 Example:\n\
                 (expt 2 10)  => 1024\n\
                 (expt 2 -1)  => 0.5\n\
                 (expt 9 0.5) => 3";

fn primitive_expt<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let base = expect_number(&args[0])?;
    let exponent = expect_number(&args[1])?;
    let power = base.powf(exponent);
    if base.is_finite() && exponent.is_finite() && !power.is_finite() {
        return Err(arithmetic_error(if base == 0.0 {
            "division by zero"
        } else if power.is_nan() {
            "fractional power of a negative number"
        } else {
            "the power is too large"
        }));
    }
    Ok(LispExp::number(power))
}

/// The largest magnitude the bitwise operations take: every integer up to it
/// is an exact `f64`, and so is every combination of two of them.
const EXACT_INTEGER: f64 = 9_007_199_254_740_992.0;

/// An argument of a bitwise operation, as the two's complement integer whose
/// bits it works on.
fn expect_bits<T: LispContext>(exp: &LispExp<T>) -> Result<i64, EvalError<T>> {
    let n = expect_integer(exp)?;
    if n.abs() > EXACT_INTEGER {
        return Err(out_of_range(vec![exp.clone()]));
    }
    Ok(n as i64)
}

/// A primitive combining the bits of any number of integers.
macro_rules! fold_bits {
    ($name:ident, $empty:expr, $operator:tt) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            _ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            let mut bits: i64 = $empty;
            for arg in args {
                bits $operator expect_bits(arg)?;
            }
            Ok(LispExp::number(bits as f64))
        }
    };
}

const LOGAND_DOC: &str = "(logand &rest INTEGERS): Return the bitwise and of INTEGERS, whole \
                 numbers of at most 2^53 in magnitude; negative ones count as two's \
                 complement. With no arguments, returns -1, whose bits are all set.\n\n\
                 Example:\n\
                 (logand 12 10) => 8";

fold_bits!(primitive_logand, -1, &=);

const LOGIOR_DOC: &str = "(logior &rest INTEGERS): Return the bitwise or of INTEGERS, which are as \
                 for `logand'. With no arguments, returns 0.\n\n\
                 Example:\n\
                 (logior 12 10) => 14";

fold_bits!(primitive_logior, 0, |=);

const LOGXOR_DOC: &str = "(logxor &rest INTEGERS): Return the bitwise exclusive or of INTEGERS, \
                 which are as for `logand'. With no arguments, returns 0.\n\n\
                 Example:\n\
                 (logxor 12 10) => 6";

fold_bits!(primitive_logxor, 0, ^=);

const LOGNOT_DOC: &str = "(lognot INTEGER): Return INTEGER with every bit inverted, which is \
                 (- -1 INTEGER). INTEGER is as for `logand'.\n\n\
                 Example:\n\
                 (lognot 5) => -6";

fn primitive_lognot<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::number(!expect_bits(&args[0])? as f64))
}

const ASH_DOC: &str = "(ash INTEGER COUNT): Return INTEGER with its bits shifted left by COUNT \
                 places, or right by -COUNT when COUNT is negative. A right shift drops \
                 the lowest bits and keeps the sign, so it rounds down. INTEGER is as for \
                 `logand'.\n\n\
                 Example:\n\
                 (ash 1 4)   => 16\n\
                 (ash 20 -2) => 5\n\
                 (ash -5 -1) => -3";

fn primitive_ash<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let bits = expect_bits(&args[0])?;
    let count = expect_integer(&args[1])?;
    if count < 0.0 {
        // Past 63 places only the sign is left, as after 63.
        return Ok(LispExp::number((bits >> (-count).min(63.0) as u32) as f64));
    }
    if bits == 0 {
        return Ok(LispExp::number(0.0));
    }
    // A power of two only changes the exponent of an f64: the product is
    // exact, or infinite.
    let shifted = bits as f64 * 2f64.powi(count.min(1024.0) as i32);
    if shifted.is_finite() {
        Ok(LispExp::number(shifted))
    } else {
        Err(arithmetic_error("the shifted number is too large"))
    }
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("abs", primitive_abs, ABS_DOC);
    into.function("floor", primitive_floor, FLOOR_DOC);
    into.function("ceiling", primitive_ceiling, CEILING_DOC);
    into.function("round", primitive_round, ROUND_DOC);
    into.function("truncate", primitive_truncate, TRUNCATE_DOC);
    into.function("sqrt", primitive_sqrt, SQRT_DOC);
    into.function("expt", primitive_expt, EXPT_DOC);
    into.function("logand", primitive_logand, LOGAND_DOC);
    into.function("logior", primitive_logior, LOGIOR_DOC);
    into.function("logxor", primitive_logxor, LOGXOR_DOC);
    into.function("lognot", primitive_lognot, LOGNOT_DOC);
    into.function("ash", primitive_ash, ASH_DOC);
    into.function("+", primitive_sum, SUM_DOC);
    into.function("-", primitive_subtraction, SUBTRACTION_DOC);
    into.function("*", primitive_mul, MUL_DOC);
    into.function("/", primitive_div, DIV_DOC);
    into.function("mod", primitive_mod, MOD_DOC);
    into.function("%", primitive_mod, PERCENT_DOC);
    into.function("1+", primitive_1plus, N_1PLUS_DOC);
    into.function("1-", primitive_1minus, N_1MINUS_DOC);
}
