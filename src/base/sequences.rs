//! Searching, filtering and building lists and vectors.
//!
//! None of these changes its argument: lists cannot be changed in place, so
//! the ones Emacs calls destructive (`delete`, `delq`, `nreverse`, `nconc`)
//! return a new value, which code written for Emacs keeps anyway. Fuel: one
//! unit per element reached, besides what the comparisons and the callbacks
//! cost.
use super::*;
use crate::hash_table::{HashTable, HashTest};

/// `items` as a vector when `like` is one, and as a list otherwise.
fn same_kind<T: LispContext>(like: &LispExp<T>, items: Vec<LispExp<T>>) -> LispExp<T> {
    if matches!(like, LispExp::Vector(_)) {
        LispExp::vec(items)
    } else {
        LispExp::proper_list(items)
    }
}

/// What a sequence argument is made of, to give back one of the same kind.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    List,
    Vector,
    String,
}

/// The elements of SEQUENCE, a proper list, a vector or a string, and its
/// kind, at one fuel unit each. A string's characters are their codes, as
/// Emacs gives them: (remove 97 "banana") is "bnn".
pub(super) fn elements_of<T: LispContext>(
    sequence: &LispExp<T>,
    ctx: &T,
) -> Result<(Vec<LispExp<T>>, Kind), EvalError<T>> {
    if let LispExp::String(text) = sequence {
        let mut codes = Vec::new();
        for c in text.chars() {
            charge(ctx, 1)?;
            codes.push(LispExp::number(f64::from(u32::from(c))));
        }
        return Ok((codes, Kind::String));
    }
    let kind = if matches!(sequence, LispExp::Vector(_)) {
        Kind::Vector
    } else {
        Kind::List
    };
    let mut items = Vec::new();
    each_element(sequence, ctx, |item| {
        items.push(item.clone());
        Ok(ControlFlow::<()>::Continue(()))
    })?;
    Ok((items, kind))
}

/// ITEMS as a sequence of KIND; for a string each item has to be a
/// character code.
pub(super) fn rebuilt<T: LispContext>(
    items: Vec<LispExp<T>>,
    kind: Kind,
) -> Result<LispExp<T>, EvalError<T>> {
    Ok(match kind {
        Kind::List => LispExp::proper_list(items),
        Kind::Vector => LispExp::vec(items),
        Kind::String => {
            let mut text = String::with_capacity(items.len());
            for item in &items {
                text.push(character(item)?);
            }
            LispExp::string(text)
        }
    })
}

/// The character whose code ITEM is.
pub(super) fn character<T: LispContext>(item: &LispExp<T>) -> Result<char, EvalError<T>> {
    match item {
        LispExp::Number(n) if n.fract() == 0.0 && *n >= 0.0 && *n <= f64::from(u32::MAX) => {
            char::from_u32(*n as u32)
        }
        _ => None,
    }
    .ok_or_else(|| EvalError::WrongArgumentType {
        expected: "Character".into(),
        got: item.clone(),
    })
}

/// A comparison that pays for itself: `charged_equal` or `charged_eq`.
pub(super) type Same<T> = fn(&LispExp<T>, &LispExp<T>, &T) -> Result<bool, EvalError<T>>;

/// SEQUENCE without the elements SAME finds equal to ITEM, in the same kind;
/// only a list when LISTS_ONLY, as `delq` and `remq` take.
fn without<T: LispContext>(
    item: &LispExp<T>,
    sequence: &LispExp<T>,
    ctx: &T,
    lists_only: bool,
    same: Same<T>,
) -> Result<LispExp<T>, EvalError<T>> {
    if lists_only && !is_list_value(sequence) {
        return Err(EvalError::WrongArgumentType {
            expected: "List".into(),
            got: sequence.clone(),
        });
    }
    let (items, kind) = elements_of(sequence, ctx)?;
    let mut kept = Vec::with_capacity(items.len());
    for element in items {
        if !same(&element, item, ctx)? {
            kept.push(element);
        }
    }
    rebuilt(kept, kind)
}

const REMOVE_DOC: &str = "(remove ITEM SEQUENCE): Return a copy of SEQUENCE, a list, a vector or \
                 a string, without the elements `equal' to ITEM. Of a string, ITEM is a \
                 character code, as `string-to-list' gives them. SEQUENCE is not \
                 changed.\n\n\
                 To take elements out of the list a variable holds, see \
                 `remove-from-list'.\n\n\
                 Example:\n\
                 (remove 2 '(1 2 3 2))      => (1 3)\n\
                 (remove \"a\" [\"a\" \"b\"]) => [\"b\"]\n\
                 (remove 97 \"banana\")      => \"bnn\"";

fn primitive_remove<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    without(&args[0], &args[1], ctx, false, charged_equal)
}

const DELETE_DOC: &str = "(delete ITEM SEQUENCE): Return SEQUENCE, a list, a vector or a \
                 string, without the elements `equal' to ITEM, as `remove' does. In Emacs a \
                 list is changed in place; here lists cannot be, and the value is a new \
                 list: keep it, as in (setq items (delete x items)).\n\n\
                 Example:\n\
                 (delete \"b\" '(\"a\" \"b\" \"c\")) => (\"a\" \"c\")";

fn primitive_delete<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    without(&args[0], &args[1], ctx, false, charged_equal)
}

const DELQ_DOC: &str = "(delq ITEM LIST): Return LIST without the elements `eq' to ITEM. In \
                 Emacs the list is changed in place; here it cannot be, and the value is a \
                 new list: keep it, as in (setq items (delq x items)).\n\n\
                 Example:\n\
                 (delq 'b '(a b c b)) => (a c)";

fn primitive_delq<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    without(&args[0], &args[1], ctx, true, charged_eq)
}

const REMQ_DOC: &str = "(remq ITEM LIST): Return a copy of LIST without the elements `eq' to \
                 ITEM. LIST is not changed.\n\n\
                 Example:\n\
                 (remq 'b '(a b c b)) => (a c)";

fn primitive_remq<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    without(&args[0], &args[1], ctx, true, charged_eq)
}

const NREVERSE_DOC: &str = "(nreverse SEQUENCE): Return SEQUENCE, a list, a vector or a string, \
                 reversed. In Emacs the list itself is reversed; here lists cannot be \
                 changed in place, and the value is a new one, as `reverse' gives: keep \
                 it, as in (setq items (nreverse items)).\n\n\
                 Example:\n\
                 (nreverse '(1 2 3)) => (3 2 1)\n\
                 (nreverse \"abc\")    => \"cba\"";

fn primitive_nreverse<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let (mut items, kind) = elements_of(&args[0], ctx)?;
    items.reverse();
    rebuilt(items, kind)
}

const NCONC_DOC: &str = "(nconc &rest LISTS): Return the elements of LISTS one after the other, \
                 in one list, with the last of LISTS as its tail, which need not be a list; \
                 nil arguments are passed over. In Emacs the lists themselves are joined; \
                 here they cannot be changed in place, and the value is a new list, as \
                 `append' gives: keep it.\n\n\
                 Example:\n\
                 (nconc '(1 2) nil '(3) 4) => (1 2 3 . 4)";

fn primitive_nconc<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    let Some(last) = args.iter().rposition(|arg| !arg.is_nil()) else {
        return Ok(LispExp::nil());
    };
    let mut items = Vec::new();
    for list in &args[..last] {
        if !is_list_value(list) {
            return Err(EvalError::WrongArgumentType {
                expected: "List".into(),
                got: list.clone(),
            });
        }
        let (elements, _) = elements_of(list, ctx)?;
        items.extend(elements);
    }
    Ok(LispExp::improper_list(items, args[last].clone()))
}

const MAPCONCAT_DOC: &str = "(mapconcat FUNCTION SEQUENCE &optional SEPARATOR): Call FUNCTION \
                 on each element of SEQUENCE, a list, a vector or a string, whose \
                 characters it gets as their codes, and return the strings it returns \
                 joined into one, with SEPARATOR between them: nothing when it is omitted \
                 or nil. A result of nil counts as an empty string.\n\n\
                 Example:\n\
                 (mapconcat 'symbol-name '(a b c) \", \") => \"a, b, c\"";

fn primitive_mapconcat<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 3)?;
    let separator = match args.get(2) {
        Some(value) if !value.is_nil() => expect_string(value)?,
        _ => "",
    };
    let (items, _) = elements_of(&args[1], ctx)?;
    let mut joined = String::new();
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            joined.push_str(separator);
        }
        let piece = call_callable(&args[0], &[item], env.clone(), ctx)?;
        if !piece.is_nil() {
            let text = expect_string(&piece)?;
            // By the byte, as `concat` pays for what it joins.
            charge(ctx, text.len())?;
            joined.push_str(text);
        }
    }
    Ok(LispExp::string(joined))
}

const DELETE_DUPS_DOC: &str = "(delete-dups SEQUENCE): Return a copy of SEQUENCE, a list or a \
                 vector, with only the first of the elements that are `equal' to each \
                 other. The rest keep their order. Unlike Emacs's, this one does not \
                 change SEQUENCE: keep the result.\n\n\
                 Example:\n\
                 (delete-dups '(a b a c b)) => (a b c)";

fn primitive_delete_dups<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    // A table of the elements seen, so that the cost grows with their number
    // and not with its square.
    let mut seen = HashTable::new(HashTest::Equal);
    let mut kept = Vec::new();
    each_element(&args[0], ctx, |item| {
        let mut same = |a: &LispExp<T>, b: &LispExp<T>| charged_equal(a, b, ctx);
        if seen.put(item.clone(), LispExp::nil(), &mut same)?.is_none() {
            kept.push(item.clone());
        }
        Ok(ControlFlow::<()>::Continue(()))
    })?;
    Ok(same_kind(&args[0], kept))
}

const TAKE_DOC: &str = "(take N LIST): Return a list of the first N elements of LIST, or of all \
                 of them when there are fewer. An N of zero or less gives nil. What is \
                 left is (nthcdr N LIST).\n\n\
                 Example:\n\
                 (take 2 '(a b c)) => (a b)\n\
                 (take 9 '(a b c)) => (a b c)";

fn primitive_take<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let count = expect_integer(&args[0])?;
    let mut taken = Vec::new();
    let mut tail = &args[1];
    while (taken.len() as f64) < count {
        match tail {
            LispExp::Cons(cell) => {
                charge(ctx, 1)?;
                taken.push(cell.car.clone());
                tail = &cell.cdr;
            }
            end if end.is_nil() => break,
            _ => {
                return Err(EvalError::WrongArgumentType {
                    expected: "List".into(),
                    got: args[1].clone(),
                });
            }
        }
    }
    Ok(LispExp::proper_list(taken))
}

const NUMBER_SEQUENCE_DOC: &str = "(number-sequence FROM &optional TO STEP): Return the list of \
                 the numbers from FROM up to TO, both included, STEP apart: 1 when it is \
                 omitted or nil. A negative STEP counts down. The list ends at the last \
                 number that does not pass TO, and is nil when FROM is already past it. \
                 Without TO, or with nil, it holds FROM alone. A STEP of zero signals \
                 args-out-of-range, unless FROM is TO.\n\n\
                 Each number is computed as FROM plus a multiple of STEP, so rounding \
                 does not add up along the list.\n\n\
                 Example:\n\
                 (number-sequence 1 4)    => (1 2 3 4)\n\
                 (number-sequence 9 2 -3) => (9 6 3)";

fn primitive_number_sequence<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 1, 3)?;
    let finite = |exp: &LispExp<T>| {
        let n = expect_number(exp)?;
        if n.is_finite() {
            Ok(n)
        } else {
            Err(EvalError::WrongArgumentType {
                expected: "Finite number".into(),
                got: exp.clone(),
            })
        }
    };
    let given = |at: usize| args.get(at).filter(|arg| !arg.is_nil());
    let from = finite(&args[0])?;
    let to = given(1).map_or(Ok(from), finite)?;
    let step = given(2).map_or(Ok(1.0), finite)?;
    if from == to {
        return Ok(LispExp::proper_list(vec![LispExp::number(from)]));
    }
    if step == 0.0 {
        // As Emacs: the condition args-out-of-range, with the arguments.
        return Err(out_of_range(args.to_vec()));
    }
    let mut numbers = Vec::new();
    loop {
        let next = from + numbers.len() as f64 * step;
        if (step > 0.0 && next > to) || (step < 0.0 && next < to) {
            return Ok(LispExp::proper_list(numbers));
        }
        // Paid for one at a time: a budget that runs out stops a sequence
        // too long to build before it takes the memory.
        charge(ctx, 1)?;
        numbers.push(LispExp::number(next));
    }
}

const SEQ_FILTER_DOC: &str = "(seq-filter PREDICATE SEQUENCE): Return a list of the elements of \
                 SEQUENCE, a list or a vector, for which PREDICATE, a function of one \
                 argument, returns non-nil.\n\n\
                 Example:\n\
                 (seq-filter 'numberp '(1 a 2 b)) => (1 2)";

fn primitive_seq_filter<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let mut kept = Vec::new();
    each_element(&args[1], ctx, |item| {
        if !call_callable(&args[0], std::slice::from_ref(item), env.clone(), ctx)?.is_nil() {
            kept.push(item.clone());
        }
        Ok(ControlFlow::<()>::Continue(()))
    })?;
    Ok(LispExp::proper_list(kept))
}

const SEQ_FIND_DOC: &str = "(seq-find PREDICATE SEQUENCE &optional DEFAULT): Return the first \
                 element of SEQUENCE, a list or a vector, for which PREDICATE returns \
                 non-nil, or DEFAULT when there is none. PREDICATE is not called on what \
                 follows it.\n\n\
                 An element found can be nil itself: a DEFAULT tells that from finding \
                 nothing.\n\n\
                 Example:\n\
                 (seq-find (lambda (n) (> n 2)) '(1 2 3 4)) => 3";

fn primitive_seq_find<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 3)?;
    let found = each_element(&args[1], ctx, |item| {
        let answer = call_callable(&args[0], std::slice::from_ref(item), env.clone(), ctx)?;
        Ok(if answer.is_nil() {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(item.clone())
        })
    })?;
    Ok(found.unwrap_or_else(|| args.get(2).cloned().unwrap_or_else(LispExp::nil)))
}

const SEQ_SOME_DOC: &str = "(seq-some PREDICATE SEQUENCE): Return the first non-nil value \
                 PREDICATE returns for an element of SEQUENCE, a list or a vector, or nil \
                 when it returns nil for each. PREDICATE is not called on what follows. \
                 The element itself is what `seq-find' returns.\n\n\
                 Example:\n\
                 (seq-some (lambda (n) (if (> n 2) (* n 10))) '(1 2 3 4)) => 30";

fn primitive_seq_some<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let found = each_element(&args[1], ctx, |item| {
        let answer = call_callable(&args[0], std::slice::from_ref(item), env.clone(), ctx)?;
        Ok(if answer.is_nil() {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(answer)
        })
    })?;
    Ok(found.unwrap_or_else(LispExp::nil))
}

const SEQ_REDUCE_DOC: &str = "(seq-reduce FUNCTION SEQUENCE INITIAL): Combine the elements of \
                 SEQUENCE, a list or a vector, into one value. FUNCTION is called with \
                 INITIAL and the first element, then with what it returned and the next, \
                 and so on; the last value it returns is the result. An empty SEQUENCE \
                 gives INITIAL.\n\n\
                 Example:\n\
                 (seq-reduce '+ '(1 2 3) 10) => 16\n\
                 (seq-reduce (lambda (longest s) (max longest (length s)))\n\
                 \x20           '(\"a\" \"abc\" \"ab\") 0) => 3";

fn primitive_seq_reduce<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 3)?;
    let mut value = args[2].clone();
    each_element(&args[1], ctx, |item| {
        let call_args = [std::mem::replace(&mut value, LispExp::nil()), item.clone()];
        value = call_callable(&args[0], &call_args, env.clone(), ctx)?;
        Ok(ControlFlow::<()>::Continue(()))
    })?;
    Ok(value)
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("remove", primitive_remove, REMOVE_DOC);
    into.function("delete", primitive_delete, DELETE_DOC);
    into.function("delq", primitive_delq, DELQ_DOC);
    into.function("remq", primitive_remq, REMQ_DOC);
    into.function("nreverse", primitive_nreverse, NREVERSE_DOC);
    into.function("nconc", primitive_nconc, NCONC_DOC);
    into.function("mapconcat", primitive_mapconcat, MAPCONCAT_DOC);
    into.function("delete-dups", primitive_delete_dups, DELETE_DUPS_DOC);
    into.function("take", primitive_take, TAKE_DOC);
    into.function(
        "number-sequence",
        primitive_number_sequence,
        NUMBER_SEQUENCE_DOC,
    );
    into.function("seq-filter", primitive_seq_filter, SEQ_FILTER_DOC);
    into.function("seq-find", primitive_seq_find, SEQ_FIND_DOC);
    into.function("seq-some", primitive_seq_some, SEQ_SOME_DOC);
    into.function("seq-reduce", primitive_seq_reduce, SEQ_REDUCE_DOC);
}
