//! The sequence functions of Emacs's cl-lib that take a predicate:
//! `cl-remove-if`, `cl-remove-if-not`, `cl-find-if`, `cl-position`,
//! `cl-reduce`, `cl-some` and `cl-every`, with the keyword arguments cl-lib
//! gives each of them.
//!
//! A string's elements are its characters' codes. None changes SEQUENCE.
//! Fuel: one unit per element reached, besides what the tests and the
//! callbacks cost.
use super::sequences::{elements_of, rebuilt};
use super::*;

/// The keyword arguments a call gave, once read.
struct Keywords<T: LispContext> {
    key: Option<LispExp<T>>,
    test: Option<LispExp<T>>,
    test_not: Option<LispExp<T>>,
    start: Option<LispExp<T>>,
    end: Option<LispExp<T>>,
    from_end: bool,
    count: Option<LispExp<T>>,
    initial_value: Option<LispExp<T>>,
}

/// The condition `error` with TEXT, as cl-lib signals it for a bad call.
fn bad_call<T: LispContext>(text: String) -> EvalError<T> {
    EvalError::Signal {
        symbol: LispExp::symbol("error".into()),
        data: LispExp::proper_list(vec![LispExp::string(text)]),
    }
}

/// Read ARGS, keywords each followed by its value, accepting only those in
/// ALLOWED. A keyword given twice counts the first time, and one without a
/// value has nil, as in cl-lib.
fn keywords<T: LispContext>(
    args: &[LispExp<T>],
    allowed: &[&str],
) -> Result<Keywords<T>, EvalError<T>> {
    let mut read = Keywords {
        key: None,
        test: None,
        test_not: None,
        start: None,
        end: None,
        from_end: false,
        count: None,
        initial_value: None,
    };
    let mut seen: Vec<&str> = Vec::new();
    let mut at = 0;
    while at < args.len() {
        let name = match &args[at] {
            LispExp::Symbol(name) if allowed.contains(&name.as_str()) => name.as_str(),
            other => {
                return Err(bad_call(format!(
                    "Bad keyword argument {}",
                    lisp_display(other)
                )));
            }
        };
        let value = args.get(at + 1).cloned().unwrap_or_else(LispExp::nil);
        at += 2;
        if seen.contains(&name) {
            continue;
        }
        seen.push(name);
        let given = Some(value.clone()).filter(|value| !value.is_nil());
        match name {
            ":key" => read.key = given,
            ":test" => read.test = given,
            ":test-not" => read.test_not = given,
            ":start" => read.start = given,
            ":end" => read.end = given,
            ":from-end" => read.from_end = value.is_truthy(),
            ":count" => read.count = given,
            ":initial-value" => read.initial_value = Some(value),
            _ => unreachable!("{name} is allowed"),
        }
    }
    Ok(read)
}

/// The fewest arguments a function takes before its keywords.
fn at_least<T: LispContext>(args: &[LispExp<T>], fewest: usize) -> Result<(), EvalError<T>> {
    if args.len() < fewest {
        return Err(EvalError::WrongNumberOfArguments {
            expected: fewest,
            got: args.len(),
        });
    }
    Ok(())
}

/// How :start and :end are taken where they fall outside the sequence.
#[derive(Clone, Copy)]
enum Reach {
    /// As cl-remove-if, cl-find-if and cl-position take them: past the end
    /// is the end, and START past END is no element at all. A negative one
    /// signals args-out-of-range.
    Clamped,
    /// As cl-reduce takes them, through seq-subseq: a negative one counts
    /// from the end, and one outside the sequence signals error.
    Exact,
}

/// The part of SEQUENCE, of LENGTH elements, that :start and :end name: 0
/// and LENGTH when they are absent, `keywords` having taken nil for absent.
fn bounds<T: LispContext>(
    keywords: &Keywords<T>,
    sequence: &LispExp<T>,
    length: usize,
    reach: Reach,
) -> Result<(usize, usize), EvalError<T>> {
    let index = |given: &Option<LispExp<T>>| given.as_ref().map(expect_integer).transpose();
    let (start, end) = (index(&keywords.start)?, index(&keywords.end)?);
    let length = length as f64;
    let (from, to) = match reach {
        Reach::Clamped => {
            if let Some(n) = [start, end].into_iter().flatten().find(|n| *n < 0.0) {
                return Err(out_of_range(vec![sequence.clone(), LispExp::number(n)]));
            }
            let from = start.unwrap_or(0.0).min(length);
            (from, end.unwrap_or(length).clamp(from, length))
        }
        Reach::Exact => {
            let counted = |n: f64| if n < 0.0 { length + n } else { n };
            let from = counted(start.unwrap_or(0.0));
            if !(0.0..=length).contains(&from) {
                let given = start.unwrap_or(0.0);
                return Err(bad_call(format!("Start index out of bounds: {given}")));
            }
            let to = counted(end.unwrap_or(length));
            if to < from || to > length {
                let given = end.unwrap_or(length);
                return Err(bad_call(format!("End index out of bounds: {given}")));
            }
            (from, to)
        }
    };
    Ok((from as usize, to as usize))
}

/// ITEM through the :key function, or ITEM itself without one.
fn keyed<T: LispContext>(
    item: &LispExp<T>,
    keywords: &Keywords<T>,
    env: &Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    match &keywords.key {
        Some(key) => call_callable(key, std::slice::from_ref(item), env.clone(), ctx),
        None => Ok(item.clone()),
    }
}

/// The indices from START up to END, backward when FROM_END.
fn indices(start: usize, end: usize, from_end: bool) -> Box<dyn Iterator<Item = usize>> {
    if from_end {
        Box::new((start..end).rev())
    } else {
        Box::new(start..end)
    }
}

/// `cl-remove-if` when KEEP_MATCHES is false, `cl-remove-if-not` when true.
fn remove_by<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
    keep_matches: bool,
) -> Result<LispExp<T>, EvalError<T>> {
    at_least(args, 2)?;
    let keywords = keywords(
        &args[2..],
        &[":key", ":count", ":start", ":end", ":from-end"],
    )?;
    let (items, kind) = elements_of(&args[1], ctx)?;
    let (start, end) = bounds(&keywords, &args[1], items.len(), Reach::Clamped)?;
    let mut left = match &keywords.count {
        Some(count) => expect_integer(count)?,
        None => f64::INFINITY,
    };
    let mut removed = vec![false; items.len()];
    for at in indices(start, end, keywords.from_end) {
        if left <= 0.0 {
            break;
        }
        let compared = keyed(&items[at], &keywords, &env, ctx)?;
        let answer = call_callable(&args[0], &[compared], env.clone(), ctx)?.is_truthy();
        if answer != keep_matches {
            removed[at] = true;
            left -= 1.0;
        }
    }
    let kept = items
        .into_iter()
        .zip(removed)
        .filter_map(|(item, removed)| (!removed).then_some(item))
        .collect();
    rebuilt(kept, kind)
}

const CL_REMOVE_IF_DOC: &str = "(cl-remove-if PREDICATE SEQUENCE &rest KEYWORDS): Return a copy \
     of SEQUENCE, a list, a vector or a string, of its kind, without the elements PREDICATE \
     returns non-nil for. The keywords are :key, a function the elements go through before \
     PREDICATE sees them; :count, the most elements to remove; :start and :end, the indices \
     of the part to look at, END not included, past the end meaning the end; and :from-end, \
     non-nil to count the removals from the end. Any other keyword is an error.\n\n\
     Example:\n\
     (cl-remove-if 'numberp '(1 a 2 b))                   => (a b)\n\
     (cl-remove-if 'numberp '(1 2 3) :count 1 :from-end t) => (1 2)";

fn primitive_cl_remove_if<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    remove_by(args, env, ctx, false)
}

const CL_REMOVE_IF_NOT_DOC: &str = "(cl-remove-if-not PREDICATE SEQUENCE &rest KEYWORDS): Return \
     a copy of SEQUENCE, a list, a vector or a string, of its kind, with only the elements \
     PREDICATE returns non-nil for. The keywords are those of `cl-remove-if': :key, :count, \
     :start, :end and :from-end.\n\n\
     Example:\n\
     (cl-remove-if-not 'numberp '(1 a 2 b)) => (1 2)";

fn primitive_cl_remove_if_not<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    remove_by(args, env, ctx, true)
}

const CL_FIND_IF_DOC: &str = "(cl-find-if PREDICATE SEQUENCE &rest KEYWORDS): Return the first \
     element of SEQUENCE, a list, a vector or a string, that PREDICATE returns non-nil for, or \
     nil. The keywords are :key, a function the elements go through before PREDICATE sees \
     them; :start and :end, the part to look at, past the end meaning the end; and \
     :from-end, non-nil for the last such element. Any other keyword is an error.\n\n\
     Example:\n\
     (cl-find-if 'stringp '(1 \"a\" \"b\"))           => \"a\"\n\
     (cl-find-if 'stringp '(1 \"a\" \"b\") :from-end t) => \"b\"";

fn primitive_cl_find_if<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    at_least(args, 2)?;
    let keywords = keywords(&args[2..], &[":key", ":start", ":end", ":from-end"])?;
    let (items, _) = elements_of(&args[1], ctx)?;
    let (start, end) = bounds(&keywords, &args[1], items.len(), Reach::Clamped)?;
    for at in indices(start, end, keywords.from_end) {
        let compared = keyed(&items[at], &keywords, &env, ctx)?;
        if call_callable(&args[0], &[compared], env.clone(), ctx)?.is_truthy() {
            return Ok(items[at].clone());
        }
    }
    Ok(LispExp::nil())
}

const CL_POSITION_DOC: &str = "(cl-position ITEM SEQUENCE &rest KEYWORDS): Return the index of \
     the first element of SEQUENCE, a list, a vector or a string, that is ITEM, or nil. \
     Elements are compared with `eql', or with the :test function, called with ITEM and the \
     element; :test-not finds the first the function returns nil for. The other keywords are \
     :key, a function the elements go through first; :start and :end, the part to look at, \
     past the end meaning the end, the index still counted from the beginning; and \
     :from-end, non-nil for the last match. \
     Any other keyword is an error.\n\n\
     Example:\n\
     (cl-position 'b '(a b c b))           => 1\n\
     (cl-position 'b '(a b c b) :from-end t) => 3\n\
     (cl-position \"b\" '(\"a\" \"b\") :test 'equal) => 1";

fn primitive_cl_position<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    at_least(args, 2)?;
    let keywords = keywords(
        &args[2..],
        &[":test", ":test-not", ":key", ":start", ":end", ":from-end"],
    )?;
    if keywords.test.is_some() && keywords.test_not.is_some() {
        return Err(bad_call("Both :test and :test-not specified".into()));
    }
    let (items, _) = elements_of(&args[1], ctx)?;
    let (start, end) = bounds(&keywords, &args[1], items.len(), Reach::Clamped)?;
    for at in indices(start, end, keywords.from_end) {
        let compared = keyed(&items[at], &keywords, &env, ctx)?;
        let call = [args[0].clone(), compared];
        let found = match (&keywords.test, &keywords.test_not) {
            (Some(test), _) => call_callable(test, &call, env.clone(), ctx)?.is_truthy(),
            (_, Some(test)) => call_callable(test, &call, env.clone(), ctx)?.is_nil(),
            _ => charged_eq(&call[0], &call[1], ctx)?,
        };
        if found {
            return Ok(LispExp::number(at as f64));
        }
    }
    Ok(LispExp::nil())
}

const CL_REDUCE_DOC: &str = "(cl-reduce FUNCTION SEQUENCE &rest KEYWORDS): Combine the elements \
     of SEQUENCE, a list, a vector or a string, with FUNCTION, from the left: FUNCTION is \
     called with the first two, then with what it returned and the next, and so on. With \
     :initial-value, that value comes before the first element. One element and no initial \
     value give the element without a call; no element at all gives the initial value, or \
     FUNCTION called with no arguments. The other keywords are :key, a function the elements \
     go through first, but not the initial value; :start and :end, the part to combine, \
     taken as `seq-subseq' takes them: negative from the end, and outside the sequence an \
     error; and :from-end, non-nil to combine from the right, FUNCTION getting an element \
     and what is combined after it. Any other keyword is an error.\n\n\
     Example:\n\
     (cl-reduce '+ '(1 2 3))                    => 6\n\
     (cl-reduce 'list '(1 2 3) :from-end t)     => (1 (2 3))\n\
     (cl-reduce '+ nil :initial-value 10)       => 10";

fn primitive_cl_reduce<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    at_least(args, 2)?;
    let keywords = keywords(
        &args[2..],
        &[":start", ":end", ":from-end", ":initial-value", ":key"],
    )?;
    let (items, _) = elements_of(&args[1], ctx)?;
    let (start, end) = bounds(&keywords, &args[1], items.len(), Reach::Exact)?;
    let mut values = Vec::with_capacity(end - start);
    for item in &items[start..end] {
        values.push(keyed(item, &keywords, &env, ctx)?);
    }
    if keywords.from_end {
        values.reverse();
    }
    let mut values = values.into_iter();
    let Some(mut combined) = keywords.initial_value.clone().or_else(|| values.next()) else {
        return call_callable(&args[0], &[], env, ctx);
    };
    for value in values {
        let call = if keywords.from_end {
            [value, combined]
        } else {
            [combined, value]
        };
        combined = call_callable(&args[0], &call, env.clone(), ctx)?;
    }
    Ok(combined)
}

/// The elements of each of the SEQUENCES, cut to the shortest.
fn in_step<T: LispContext>(
    sequences: &[LispExp<T>],
    ctx: &T,
) -> Result<Vec<Vec<LispExp<T>>>, EvalError<T>> {
    let mut columns = Vec::with_capacity(sequences.len());
    for sequence in sequences {
        columns.push(elements_of(sequence, ctx)?.0);
    }
    let shortest = columns.iter().map(Vec::len).min().unwrap_or(0);
    Ok((0..shortest)
        .map(|at| columns.iter().map(|column| column[at].clone()).collect())
        .collect())
}

const CL_SOME_DOC: &str = "(cl-some PREDICATE SEQUENCE &rest MORE-SEQUENCES): Return the first \
     non-nil value PREDICATE returns, or nil. With one SEQUENCE, a list, a vector or a string, \
     PREDICATE is called with each element; with more, with the first element of each, then \
     the second of each, and so on as far as the shortest goes.\n\n\
     Example:\n\
     (cl-some (lambda (a b) (and (> a b) a)) '(1 5 2) '(2 3 4)) => 5";

fn primitive_cl_some<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    at_least(args, 2)?;
    for call in in_step(&args[1..], ctx)? {
        let answer = call_callable(&args[0], &call, env.clone(), ctx)?;
        if answer.is_truthy() {
            return Ok(answer);
        }
    }
    Ok(LispExp::nil())
}

const CL_EVERY_DOC: &str = "(cl-every PREDICATE SEQUENCE &rest MORE-SEQUENCES): Return t if \
     PREDICATE returns non-nil for every element, and nil at the first it returns nil for. \
     With more sequences, PREDICATE is called with an element of each, as in `cl-some', as \
     far as the shortest goes.\n\n\
     Example:\n\
     (cl-every '< '(1 2) '(3 4)) => t";

fn primitive_cl_every<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    at_least(args, 2)?;
    for call in in_step(&args[1..], ctx)? {
        if call_callable(&args[0], &call, env.clone(), ctx)?.is_nil() {
            return Ok(LispExp::nil());
        }
    }
    Ok(LispExp::t())
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("cl-remove-if", primitive_cl_remove_if, CL_REMOVE_IF_DOC);
    into.function(
        "cl-remove-if-not",
        primitive_cl_remove_if_not,
        CL_REMOVE_IF_NOT_DOC,
    );
    into.function("cl-find-if", primitive_cl_find_if, CL_FIND_IF_DOC);
    into.function("cl-position", primitive_cl_position, CL_POSITION_DOC);
    into.function("cl-reduce", primitive_cl_reduce, CL_REDUCE_DOC);
    into.function("cl-some", primitive_cl_some, CL_SOME_DOC);
    into.function("cl-every", primitive_cl_every, CL_EVERY_DOC);
}
