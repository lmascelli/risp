//! Arithmetic on `f64` values. `%` and `mod` name the same primitive.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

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
    modulo(a, b).map(LispExp::number)
}

/// The remainder of A divided by B, with the sign of B.
pub(crate) fn modulo<T: LispContext>(a: f64, b: f64) -> Result<f64, EvalError<T>> {
    if b == 0.0 {
        return Err(arithmetic_error("division by zero"));
    }
    let r = a % b;
    if r != 0.0 && (r < 0.0) != (b < 0.0) {
        Ok(r + b)
    } else {
        Ok(r)
    }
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

/// The four ways of rounding to a whole number.
#[derive(Clone, Copy)]
pub(crate) enum Rounding {
    Floor,
    Ceiling,
    Round,
    Truncate,
}

impl Rounding {
    /// N rounded this way; halfway, `Round` goes away from zero.
    fn of(self, n: f64) -> f64 {
        match self {
            Rounding::Floor => n.floor(),
            Rounding::Ceiling => n.ceil(),
            Rounding::Round => n.round(),
            Rounding::Truncate => n.trunc(),
        }
    }

    /// N divided by D, rounded this way from the exact quotient: the
    /// quotient in floating point can round up to the next whole number,
    /// which `floor` would then keep.
    fn of_quotient(self, n: f64, d: f64) -> f64 {
        if !n.is_finite() || !d.is_finite() {
            return self.of(n / d);
        }
        // The floor of the exact quotient: the computed one is at most one
        // too large, which a remainder of the wrong sign shows.
        let mut q = (n / d).floor();
        let mut r = (-q).mul_add(d, n);
        if r != 0.0 && (r < 0.0) != (d < 0.0) {
            q -= 1.0;
            r = (-q).mul_add(d, n);
        }
        let exact = r == 0.0;
        match self {
            Rounding::Floor => q,
            Rounding::Ceiling if exact => q,
            Rounding::Ceiling => q + 1.0,
            // Below zero, the floor of a fraction is one past its truncation.
            Rounding::Truncate if q < 0.0 && !exact => q + 1.0,
            Rounding::Truncate => q,
            Rounding::Round => {
                let (twice, whole) = (2.0 * r.abs(), d.abs());
                // Halfway, away from zero: up when the quotient is positive.
                if twice > whole || (twice == whole && q >= 0.0) {
                    q + 1.0
                } else {
                    q
                }
            }
        }
    }
}

/// NUMBER, or NUMBER divided by DIVISOR, rounded HOW.
fn rounded<T: LispContext>(args: &[LispExp<T>], how: Rounding) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 1, 2)?;
    let n = expect_number(&args[0])?;
    let divisor = match args.get(1) {
        Some(divisor) if !divisor.is_nil() => Some(expect_number(divisor)?),
        _ => None,
    };
    round_number(n, divisor, how).map(LispExp::number)
}

/// N, or N divided by DIVISOR, rounded HOW.
pub(crate) fn round_number<T: LispContext>(
    n: f64,
    divisor: Option<f64>,
    how: Rounding,
) -> Result<f64, EvalError<T>> {
    let value = match divisor {
        Some(0.0) => return Err(arithmetic_error("division by zero")),
        Some(d) => how.of_quotient(n, d),
        None => how.of(n),
    };
    // Adding zero turns the -0 a small negative number gives into 0.
    Ok(value + 0.0)
}

/// A primitive rounding the way its name says.
macro_rules! to_integer {
    ($name:ident, $how:ident) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            _ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            rounded(args, Rounding::$how)
        }
    };
}

const FLOOR_DOC: &str = "(floor NUMBER &optional DIVISOR): Return the largest integer not \
                 greater than NUMBER, or than NUMBER divided by DIVISOR. Negative numbers \
                 round away from zero, so (floor -1.5) is -2.\n\n\
                 Needed because `/' here is division, not integer division: (/ 1 3) is \
                 0.3333333, and anything counting rows and columns wants the 0. With \
                 DIVISOR, the exact quotient is rounded, as in Emacs: (floor 0.3 0.1) is 2, \
                 though (/ 0.3 0.1) is 2.9999999999999996. A DIVISOR of zero signals, as \
                 `mod' does; nil is no DIVISOR.\n\n\
                 Example:\n\
                 (floor (/ 7 3)) => 2\n\
                 (floor -7 2)    => -4";

to_integer!(primitive_floor, Floor);

const CEILING_DOC: &str = "(ceiling NUMBER &optional DIVISOR): Return the smallest integer not \
                 less than NUMBER, or than NUMBER divided by DIVISOR, the exact quotient as \
                 `floor' takes it.\n\n\
                 Example:\n\
                 (ceiling (/ 7 3)) => 3\n\
                 (ceiling -1.5)    => -1\n\
                 (ceiling 7 2)     => 4";

to_integer!(primitive_ceiling, Ceiling);

const ROUND_DOC: &str = "(round NUMBER &optional DIVISOR): Return the integer closest to NUMBER, \
                 or to NUMBER divided by DIVISOR, the exact quotient as `floor' takes it. \
                 Halfway between two, it is the one farther from zero: (round 2.5) is 3, \
                 (round -2.5) is -3 and (round 5 2) is 3. Emacs takes the even one there, \
                 2 in all three.\n\n\
                 Example:\n\
                 (round (/ 7 3)) => 2\n\
                 (round (/ 8 3)) => 3\n\
                 (round 7 3)     => 2";

to_integer!(primitive_round, Round);

const TRUNCATE_DOC: &str = "(truncate NUMBER &optional DIVISOR): Return NUMBER, or NUMBER divided \
                 by DIVISOR, without its fraction, which rounds toward zero: negative \
                 numbers too, unlike `floor'.\n\n\
                 Example:\n\
                 (truncate 1.7)  => 1\n\
                 (truncate -1.7) => -1\n\
                 (truncate -7 2) => -3";

to_integer!(primitive_truncate, Truncate);

const NATNUMP_DOC: &str = "(natnump OBJECT): Return t if OBJECT is a natural number, a whole \
                 number not below zero, and nil otherwise. Numbers here have no separate \
                 integers, so (natnump 1.0) is t, where Emacs says nil.\n\n\
                 Example:\n\
                 (natnump 0)   => t\n\
                 (natnump -1)  => nil\n\
                 (natnump 1.5) => nil";

fn primitive_natnump<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::boolean(matches!(
        args[0],
        LispExp::Number(n) if n >= 0.0 && n.fract() == 0.0 && n.is_finite()
    )))
}

/// The state of `random`, a SplitMix64 sequence shared by every thread;
/// zero until the first number, which seeds it from the clock.
static RANDOM_STATE: AtomicU64 = AtomicU64::new(0);

/// SplitMix64's increment.
const RANDOM_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// A seed from the clock, never zero.
fn clock_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64);
    nanos.wrapping_mul(RANDOM_GAMMA) | 1
}

/// A seed from TEXT, FNV-1a, never zero.
fn text_seed(text: &str) -> u64 {
    text.bytes().fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    }) | 1
}

/// The next number of the sequence.
fn next_random() -> u64 {
    if RANDOM_STATE.load(Ordering::Relaxed) == 0 {
        let _ =
            RANDOM_STATE.compare_exchange(0, clock_seed(), Ordering::Relaxed, Ordering::Relaxed);
    }
    let mut z = RANDOM_STATE
        .fetch_add(RANDOM_GAMMA, Ordering::Relaxed)
        .wrapping_add(RANDOM_GAMMA);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

const RANDOM_DOC: &str = "(random &optional LIMIT): Return a pseudo-random integer. With LIMIT a \
                 positive integer, it is at least 0 and below LIMIT; a LIMIT of 0 or less \
                 signals args-out-of-range. Otherwise it is any integer from -2^53 up to \
                 2^53, those numbers hold exactly. With LIMIT t, the sequence is first \
                 seeded from the clock; with a string, from its contents, so that the \
                 numbers after it are the same each time. The sequence is one for the \
                 whole process, as `random' is for an Emacs.\n\n\
                 Example:\n\
                 (random 6) => 4\n\
                 (progn (random \"seed\") (random 100)) => the same number each time";

fn primitive_random<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 0, 1)?;
    match args.first() {
        Some(LispExp::Number(limit)) if limit.fract() == 0.0 && limit.is_finite() => {
            if *limit <= 0.0 {
                return Err(out_of_range(vec![args[0].clone()]));
            }
            // Scaled by multiplying: the bias, under 2^-11, does not show.
            let scaled = (u128::from(next_random()) * (*limit as u64 as u128)) >> 64;
            return Ok(LispExp::number(scaled as f64));
        }
        Some(LispExp::String(text)) => RANDOM_STATE.store(text_seed(text), Ordering::Relaxed),
        Some(LispExp::Symbol(name)) if name.as_str() == "t" => {
            RANDOM_STATE.store(clock_seed(), Ordering::Relaxed)
        }
        _ => {}
    }
    let any = (next_random() >> 10) as i64 - (1_i64 << 53);
    Ok(LispExp::number(any as f64))
}

pub(crate) fn arithmetic_error<T: LispContext>(what: &str) -> EvalError<T> {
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
    power(base, exponent).map(LispExp::number)
}

/// BASE raised to the power EXPONENT.
pub(crate) fn power<T: LispContext>(base: f64, exponent: f64) -> Result<f64, EvalError<T>> {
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
    Ok(power)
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
    into.function("natnump", primitive_natnump, NATNUMP_DOC);
    into.function("random", primitive_random, RANDOM_DOC);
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
