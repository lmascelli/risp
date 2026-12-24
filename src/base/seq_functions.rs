//! The rest of Emacs's `seq-` functions on lists, vectors and strings:
//! testing, counting, finding, cutting, sorting and measuring a sequence.
//!
//! A string's elements are its characters' codes, as Emacs gives them; the
//! functions that return a part or a reordering of SEQUENCE return one of
//! its kind. None changes SEQUENCE. Fuel: one unit per element reached,
//! besides what the comparisons and the callbacks cost.
use super::sequences::{elements_of, rebuilt};
use super::*;

/// Whether FUNCTION returns non-nil for ARGUMENTS.
fn holds<T: LispContext>(
    function: &LispExp<T>,
    arguments: &[LispExp<T>],
    env: &Arc<Env<T>>,
    ctx: &T,
) -> Result<bool, EvalError<T>> {
    Ok(call_callable(function, arguments, env.clone(), ctx)?.is_truthy())
}

/// Whether ELEMENT is ITEM: by TESTFN when it is given and not nil, called
/// with ELEMENT first, as seq.el calls it, and by `equal` otherwise. The
/// value is TESTFN's own, or t.
fn matches<T: LispContext>(
    element: &LispExp<T>,
    item: &LispExp<T>,
    testfn: Option<&LispExp<T>>,
    env: &Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    match testfn.filter(|testfn| !testfn.is_nil()) {
        Some(testfn) => call_callable(testfn, &[element.clone(), item.clone()], env.clone(), ctx),
        None => Ok(LispExp::boolean(charged_equal(element, item, ctx)?)),
    }
}

const SEQ_REMOVE_DOC: &str = "(seq-remove PREDICATE SEQUENCE): Return a list of the elements of \
                 SEQUENCE, a list, a vector or a string, for which PREDICATE returns nil: \
                 the ones `seq-filter' leaves out.\n\n\
                 Example:\n\
                 (seq-remove 'numberp '(1 a 2 b)) => (a b)";

fn primitive_seq_remove<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (items, _) = elements_of(&args[1], ctx)?;
    let mut kept = Vec::new();
    for item in items {
        if !holds(&args[0], std::slice::from_ref(&item), &env, ctx)? {
            kept.push(item);
        }
    }
    Ok(LispExp::proper_list(kept))
}

const SEQ_EVERY_P_DOC: &str = "(seq-every-p PREDICATE SEQUENCE): Return t if PREDICATE returns \
                 non-nil for every element of SEQUENCE, a list, a vector or a string, and \
                 nil at the first one it returns nil for, without calling it on the rest. \
                 An empty SEQUENCE gives t.\n\n\
                 Example:\n\
                 (seq-every-p 'numberp '(1 2)) => t";

fn primitive_seq_every_p<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (items, _) = elements_of(&args[1], ctx)?;
    for item in items {
        if !holds(&args[0], &[item], &env, ctx)? {
            return Ok(LispExp::nil());
        }
    }
    Ok(LispExp::t())
}

const SEQ_COUNT_DOC: &str = "(seq-count PREDICATE SEQUENCE): Return how many elements of \
                 SEQUENCE, a list, a vector or a string, PREDICATE returns non-nil for.\n\n\
                 Example:\n\
                 (seq-count 'numberp '(1 a 2)) => 2";

fn primitive_seq_count<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (items, _) = elements_of(&args[1], ctx)?;
    let mut count = 0;
    for item in items {
        if holds(&args[0], &[item], &env, ctx)? {
            count += 1;
        }
    }
    Ok(LispExp::number(f64::from(count)))
}

const SEQ_UNIQ_DOC: &str = "(seq-uniq SEQUENCE &optional TESTFN): Return a list of the elements \
                 of SEQUENCE, a list, a vector or a string, without the ones equal to an \
                 element before them, which keep their order. Elements are compared with \
                 `equal', or with TESTFN, called with an element already kept and the next \
                 one.\n\n\
                 Example:\n\
                 (seq-uniq '(1 2 2 1 3)) => (1 2 3)";

fn primitive_seq_uniq<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 1, 2)?;
    let testfn = args.get(1).filter(|testfn| !testfn.is_nil());
    let (items, _) = elements_of(&args[0], ctx)?;
    let mut kept: Vec<LispExp<T>> = Vec::new();
    if testfn.is_none() {
        // A table of the elements seen, so that the cost grows with their
        // number and not with its square, as in `delete-dups`.
        let mut seen = crate::hash_table::HashTable::new(crate::hash_table::HashTest::Equal);
        for item in items {
            let mut same = |a: &LispExp<T>, b: &LispExp<T>| charged_equal(a, b, ctx);
            if seen.put(item.clone(), LispExp::nil(), &mut same)?.is_none() {
                kept.push(item);
            }
        }
        return Ok(LispExp::proper_list(kept));
    }
    'next: for item in items {
        for already in &kept {
            if matches(already, &item, testfn, &env, ctx)?.is_truthy() {
                continue 'next;
            }
        }
        kept.push(item);
    }
    Ok(LispExp::proper_list(kept))
}

const SEQ_POSITION_DOC: &str = "(seq-position SEQUENCE ELT &optional TESTFN): Return the index \
                 of the first element of SEQUENCE, a list, a vector or a string, that is \
                 ELT, or nil. Elements are compared with `equal', or with TESTFN, called \
                 with an element and ELT.\n\n\
                 Example:\n\
                 (seq-position '(a b c) 'b) => 1";

fn primitive_seq_position<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 3)?;
    let (items, _) = elements_of(&args[0], ctx)?;
    for (index, item) in items.iter().enumerate() {
        if matches(item, &args[1], args.get(2), &env, ctx)?.is_truthy() {
            return Ok(LispExp::number(index as f64));
        }
    }
    Ok(LispExp::nil())
}

const SEQ_CONTAINS_P_DOC: &str = "(seq-contains-p SEQUENCE ELT &optional TESTFN): Return \
                 non-nil if an element of SEQUENCE, a list, a vector or a string, is ELT: \
                 t, or what TESTFN returned. Elements are compared with `equal', or with \
                 TESTFN, called with an element and ELT.\n\n\
                 Example:\n\
                 (seq-contains-p '(a b) 'b) => t";

fn primitive_seq_contains_p<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 3)?;
    let (items, _) = elements_of(&args[0], ctx)?;
    for item in &items {
        let found = matches(item, &args[1], args.get(2), &env, ctx)?;
        if found.is_truthy() {
            return Ok(found);
        }
    }
    Ok(LispExp::nil())
}

/// The count N, from ARG, a whole number, as a length to cut at: negative
/// counts are 0.
fn count_of<T: LispContext>(arg: &LispExp<T>) -> Result<usize, EvalError<T>> {
    Ok(expect_integer(arg)?.max(0.0).min(usize::MAX as f64) as usize)
}

const SEQ_TAKE_DOC: &str = "(seq-take SEQUENCE N): Return the first N elements of SEQUENCE, a \
                 list, a vector or a string, as a sequence of its kind; all of them when \
                 there are fewer, none when N is zero or less.\n\n\
                 Example:\n\
                 (seq-take '(a b c) 2) => (a b)\n\
                 (seq-take \"abc\" 2)    => \"ab\"";

fn primitive_seq_take<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let n = count_of(&args[1])?;
    let (mut items, kind) = elements_of(&args[0], ctx)?;
    items.truncate(n);
    rebuilt(items, kind)
}

const SEQ_DROP_DOC: &str = "(seq-drop SEQUENCE N): Return SEQUENCE, a list, a vector or a \
                 string, without its first N elements, as a sequence of its kind: SEQUENCE \
                 itself when N is zero or less, an empty one when there are no more.\n\n\
                 Example:\n\
                 (seq-drop '(a b c) 2) => (c)";

fn primitive_seq_drop<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let n = count_of(&args[1])?;
    if n == 0 {
        elements_of(&args[0], ctx)?;
        return Ok(args[0].clone());
    }
    let (items, kind) = elements_of(&args[0], ctx)?;
    rebuilt(items.into_iter().skip(n).collect(), kind)
}

const SEQ_SUBSEQ_DOC: &str = "(seq-subseq SEQUENCE START &optional END): Return the elements of \
                 SEQUENCE, a list, a vector or a string, from index START up to END, not \
                 included, as a sequence of its kind; to the end when END is omitted or \
                 nil. A negative index counts from the end. Indices outside SEQUENCE, or \
                 START past END, signal args-out-of-range.\n\n\
                 Example:\n\
                 (seq-subseq '(a b c d) 1 3) => (b c)\n\
                 (seq-subseq \"hello\" -3)     => \"llo\"";

fn primitive_seq_subseq<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 3)?;
    let (items, kind) = elements_of(&args[0], ctx)?;
    let length = items.len() as f64;
    let index = |arg: &LispExp<T>| -> Result<f64, EvalError<T>> {
        let n = expect_integer(arg)?;
        Ok(if n < 0.0 { length + n } else { n })
    };
    let start = index(&args[1])?;
    let end = match args.get(2) {
        Some(end) if !end.is_nil() => index(end)?,
        _ => length,
    };
    if start < 0.0 || end > length || start > end {
        let end = args.get(2).cloned().unwrap_or_else(LispExp::nil);
        return Err(out_of_range(vec![args[0].clone(), args[1].clone(), end]));
    }
    let part = items[start as usize..end as usize].to_vec();
    rebuilt(part, kind)
}

const SEQ_SORT_DOC: &str = "(seq-sort PREDICATE SEQUENCE): Return a sorted copy of SEQUENCE, a \
                 list, a vector or a string, as a sequence of its kind. PREDICATE takes two \
                 elements and returns non-nil if the first must come before the second; \
                 the sort is stable, as `sort' is.\n\n\
                 Example:\n\
                 (seq-sort '< [3 1 2]) => [1 2 3]";

fn primitive_seq_sort<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (items, kind) = elements_of(&args[1], ctx)?;
    let sorted = lists::primitive_sort(&[LispExp::vec(items), args[0].clone()], env, ctx)?;
    let LispExp::Vector(sorted) = sorted else {
        unreachable!("sort gives a vector for a vector");
    };
    rebuilt(sorted.to_vec(), kind)
}

/// The largest of SEQUENCE's numbers when LARGEST, the smallest otherwise.
fn extreme<T: LispContext>(
    sequence: &LispExp<T>,
    largest: bool,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    let (items, _) = elements_of(sequence, ctx)?;
    let mut best: Option<f64> = None;
    for item in &items {
        let n = expect_number(item)?;
        best = Some(match best {
            Some(b) if (largest && b >= n) || (!largest && b <= n) => b,
            _ => n,
        });
    }
    best.map(LispExp::number)
        .ok_or_else(|| EvalError::WrongNumberOfArguments {
            expected: 1,
            got: 0,
        })
}

const SEQ_MAX_DOC: &str = "(seq-max SEQUENCE): Return the largest of the numbers in SEQUENCE, a \
                 list, a vector or a string, whose characters count as their codes. An \
                 empty SEQUENCE is an error, as (max) is.\n\n\
                 Example:\n\
                 (seq-max [3 1 2]) => 3";

fn primitive_seq_max<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    extreme(&args[0], true, ctx)
}

const SEQ_MIN_DOC: &str = "(seq-min SEQUENCE): Return the smallest of the numbers in SEQUENCE, a \
                 list, a vector or a string, whose characters count as their codes. An \
                 empty SEQUENCE is an error, as (min) is.\n\n\
                 Example:\n\
                 (seq-min [3 1 2]) => 1";

fn primitive_seq_min<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    extreme(&args[0], false, ctx)
}

const SEQ_ELT_DOC: &str = "(seq-elt SEQUENCE N): Return the element of SEQUENCE, a list, a \
                 vector or a string, at index N, counting from 0. Of a string, it is the \
                 character's code, as in Emacs, where `elt' gives a one-character string. \
                 Past the end of a list it is nil; past the end of a vector or a string, \
                 or at a negative N, it signals args-out-of-range.\n\n\
                 Example:\n\
                 (seq-elt '(a b c) 1) => b\n\
                 (seq-elt \"abc\" 0)    => 97";

fn primitive_seq_elt<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let n = expect_integer(&args[1])?;
    let outside = || out_of_range(vec![args[0].clone(), args[1].clone()]);
    if n < 0.0 {
        return Err(outside());
    }
    match &args[0] {
        LispExp::Cons(_) => charged_nth(&args[0], n as usize, ctx),
        nil if nil.is_nil() => Ok(LispExp::nil()),
        LispExp::Vector(items) => items.get(n as usize).cloned().ok_or_else(outside),
        LispExp::String(text) => {
            // By the byte, as the other string functions pay: the walk
            // stops at the character, or at the end.
            let found = text.char_indices().nth(n as usize);
            charge(ctx, found.map_or(text.len(), |(at, _)| at + 1))?;
            found
                .map(|(_, c)| c)
                .map(|c| LispExp::number(f64::from(u32::from(c))))
                .ok_or_else(outside)
        }
        other => Err(EvalError::WrongArgumentType {
            expected: "Sequence".into(),
            got: other.clone(),
        }),
    }
}

const SEQ_LENGTH_DOC: &str = "(seq-length SEQUENCE): Return the number of elements of SEQUENCE, \
                 a list, a vector or a string: of a string, its characters.\n\n\
                 Example:\n\
                 (seq-length \"abc\") => 3";

fn primitive_seq_length<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let length = match &args[0] {
        LispExp::String(text) => {
            charge(ctx, text.len())?;
            text.chars().count()
        }
        LispExp::Vector(items) => items.len(),
        other => elements_of(other, ctx)?.0.len(),
    };
    Ok(LispExp::number(length as f64))
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("seq-remove", primitive_seq_remove, SEQ_REMOVE_DOC);
    into.function("seq-every-p", primitive_seq_every_p, SEQ_EVERY_P_DOC);
    into.function("seq-count", primitive_seq_count, SEQ_COUNT_DOC);
    into.function("seq-uniq", primitive_seq_uniq, SEQ_UNIQ_DOC);
    into.function("seq-position", primitive_seq_position, SEQ_POSITION_DOC);
    into.function(
        "seq-contains-p",
        primitive_seq_contains_p,
        SEQ_CONTAINS_P_DOC,
    );
    into.function("seq-take", primitive_seq_take, SEQ_TAKE_DOC);
    into.function("seq-drop", primitive_seq_drop, SEQ_DROP_DOC);
    into.function("seq-subseq", primitive_seq_subseq, SEQ_SUBSEQ_DOC);
    into.function("seq-sort", primitive_seq_sort, SEQ_SORT_DOC);
    into.function("seq-max", primitive_seq_max, SEQ_MAX_DOC);
    into.function("seq-min", primitive_seq_min, SEQ_MIN_DOC);
    into.function("seq-elt", primitive_seq_elt, SEQ_ELT_DOC);
    into.function("seq-length", primitive_seq_length, SEQ_LENGTH_DOC);
}
