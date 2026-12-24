//! Reading, copying and searching lists as Lisp written for Emacs does:
//! `cadr` and its kin, the `-safe` accessors, `butlast`, the copies,
//! `flatten-tree`, `mapcan`, the searches by cdr and by text, and the tests
//! of a list's shape.
//!
//! None of these changes its argument. Fuel: one unit per cell reached,
//! besides what the comparisons and the callbacks cost.
use super::sequences::{Same, elements_of};
use super::*;

/// The error for VALUE, which is not a list.
fn not_a_list<T: LispContext>(value: &LispExp<T>) -> EvalError<T> {
    EvalError::WrongArgumentType {
        expected: "List".into(),
        got: value.clone(),
    }
}

/// The car of VALUE, a cons cell or nil, as `car` gives it.
fn car_of<T: LispContext>(value: &LispExp<T>) -> Result<LispExp<T>, EvalError<T>> {
    match value {
        LispExp::Cons(cell) => Ok(cell.car.clone()),
        other if other.is_nil() => Ok(LispExp::nil()),
        other => Err(not_a_list(other)),
    }
}

/// The cdr of VALUE, a cons cell or nil, as `cdr` gives it.
fn cdr_of<T: LispContext>(value: &LispExp<T>) -> Result<LispExp<T>, EvalError<T>> {
    match value {
        LispExp::Cons(cell) => Ok(cell.cdr.clone()),
        other if other.is_nil() => Ok(LispExp::nil()),
        other => Err(not_a_list(other)),
    }
}

/// A primitive taking the car or the cdr of the car or the cdr of a list.
macro_rules! cxr {
    ($name:ident, $outer:ident, $inner:ident) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            _ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            exact_arity(args, 1)?;
            $outer(&$inner(&args[0])?)
        }
    };
}

cxr!(primitive_cadr, car_of, cdr_of);
cxr!(primitive_cddr, cdr_of, cdr_of);
cxr!(primitive_caar, car_of, car_of);
cxr!(primitive_cdar, cdr_of, car_of);

const CADR_DOC: &str = "(cadr X): Return the car of the cdr of X: the second element of a \
                 list.\n\n\
                 Example:\n\
                 (cadr '(a b c)) => b";
const CDDR_DOC: &str = "(cddr X): Return the cdr of the cdr of X: a list without its first \
                 two elements.\n\n\
                 Example:\n\
                 (cddr '(a b c)) => (c)";
const CAAR_DOC: &str = "(caar X): Return the car of the car of X.\n\n\
                 Example:\n\
                 (caar '((a b) c)) => a";
const CDAR_DOC: &str = "(cdar X): Return the cdr of the car of X.\n\n\
                 Example:\n\
                 (cdar '((a b) c)) => (b)";

const CAR_SAFE_DOC: &str = "(car-safe OBJECT): Return the car of OBJECT if it is a cons cell, \
                 and nil for anything else, where `car' would signal an error.\n\n\
                 Example:\n\
                 (car-safe '(a b)) => a\n\
                 (car-safe 5)      => nil";

fn primitive_car_safe<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(match &args[0] {
        LispExp::Cons(cell) => cell.car.clone(),
        _ => LispExp::nil(),
    })
}

const CDR_SAFE_DOC: &str = "(cdr-safe OBJECT): Return the cdr of OBJECT if it is a cons cell, \
                 and nil for anything else.\n\n\
                 Example:\n\
                 (cdr-safe '(a b)) => (b)\n\
                 (cdr-safe \"ab\")   => nil";

fn primitive_cdr_safe<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(match &args[0] {
        LispExp::Cons(cell) => cell.cdr.clone(),
        _ => LispExp::nil(),
    })
}

/// The elements of a list and the tail it ends in.
type Cells<T> = (Vec<LispExp<T>>, LispExp<T>);

/// The cells of LIST, a list that may be dotted, and its final tail, at one
/// fuel unit per cell.
fn cells<T: LispContext>(list: &LispExp<T>, ctx: &T) -> Result<Cells<T>, EvalError<T>> {
    if !list.is_nil() && !matches!(list, LispExp::Cons(_)) {
        return Err(not_a_list(list));
    }
    let mut items = Vec::new();
    let mut tail = list;
    while let LispExp::Cons(cell) = tail {
        charge(ctx, 1)?;
        items.push(cell.car.clone());
        tail = &cell.cdr;
    }
    Ok((items, tail.clone()))
}

const BUTLAST_DOC: &str = "(butlast LIST &optional N): Return a copy of LIST without its last \
                 N elements, 1 when N is omitted or nil. An N of zero or less gives LIST \
                 itself, and one as long as LIST or longer gives nil.\n\n\
                 Example:\n\
                 (butlast '(1 2 3))   => (1 2)\n\
                 (butlast '(1 2 3) 2) => (1)";

fn primitive_butlast<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 1, 2)?;
    let n = match args.get(1) {
        Some(n) if !n.is_nil() => expect_integer(n)?,
        _ => 1.0,
    };
    if n <= 0.0 {
        if !is_list_value(&args[0]) {
            return Err(not_a_list(&args[0]));
        }
        return Ok(args[0].clone());
    }
    let (mut items, _) = cells(&args[0], ctx)?;
    let keep = (items.len() as f64 - n).max(0.0) as usize;
    items.truncate(keep);
    Ok(LispExp::proper_list(items))
}

const NBUTLAST_DOC: &str = "(nbutlast LIST &optional N): The same as `butlast': in Emacs the \
                 list itself is cut short; here lists cannot be changed in place, and the \
                 value is a new list: keep it.\n\n\
                 Example:\n\
                 (setq items (nbutlast items))";

const COPY_SEQUENCE_DOC: &str = "(copy-sequence ARG): Return a copy of ARG, a list, a vector or \
                 a string: a new one, not `eq' to ARG, holding the same elements. The \
                 elements themselves are not copied: see `copy-tree'. A dotted list is \
                 refused, as in Emacs.\n\n\
                 Example:\n\
                 (copy-sequence '(1 (2))) => (1 (2))";

fn primitive_copy_sequence<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    match &args[0] {
        LispExp::String(text) => {
            charge(ctx, text.len())?;
            Ok(LispExp::string(text.to_string()))
        }
        LispExp::Vector(items) => {
            charge(ctx, items.len())?;
            Ok(LispExp::vec(items.to_vec()))
        }
        other => {
            // A dotted list is no sequence, as Emacs refuses it.
            let (items, tail) = cells(other, ctx)?;
            if !tail.is_nil() {
                return Err(not_a_list(&tail));
            }
            Ok(LispExp::proper_list(items))
        }
    }
}

const COPY_TREE_DOC: &str = "(copy-tree TREE &optional VECP): Return a copy of TREE in which \
                 every cons cell is a new one, at any depth. With VECP non-nil, the \
                 vectors are copied too, and what they hold. Atoms are shared.\n\n\
                 Example:\n\
                 (copy-tree '(1 (2 . 3) [4 (5)])) => (1 (2 . 3) [4 (5)])";

/// TREE with every cons cell new, and every vector when VECTORS. Walks with
/// an explicit stack, so a deep tree does not take the native stack.
fn copied_tree<T: LispContext>(
    tree: &LispExp<T>,
    vectors: bool,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    /// What is left to do: copy a value, or build a pair, or a vector of
    /// the given length, from the copies already made.
    enum Step<T: LispContext> {
        Copy(LispExp<T>),
        Pair,
        Vector(usize),
    }
    let mut todo = vec![Step::Copy(tree.clone())];
    let mut done: Vec<LispExp<T>> = Vec::new();
    while let Some(step) = todo.pop() {
        match step {
            Step::Copy(LispExp::Cons(cell)) => {
                charge(ctx, 1)?;
                todo.push(Step::Pair);
                todo.push(Step::Copy(cell.cdr.clone()));
                todo.push(Step::Copy(cell.car.clone()));
            }
            Step::Copy(LispExp::Vector(items)) if vectors => {
                charge(ctx, 1)?;
                todo.push(Step::Vector(items.len()));
                todo.extend(items.iter().rev().cloned().map(Step::Copy));
            }
            Step::Copy(atom) => done.push(atom),
            Step::Pair => {
                let cdr = done.pop().expect("a pair's cdr was copied");
                let car = done.pop().expect("a pair's car was copied");
                done.push(LispExp::cons(car, cdr));
            }
            Step::Vector(length) => {
                let items = done.split_off(done.len() - length);
                done.push(LispExp::vec(items));
            }
        }
    }
    Ok(done.pop().expect("the tree was copied"))
}

fn primitive_copy_tree<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 1, 2)?;
    let vectors = args.get(1).is_some_and(LispExp::is_truthy);
    copied_tree(&args[0], vectors, ctx)
}

const FLATTEN_TREE_DOC: &str = "(flatten-tree TREE): Return the atoms of TREE, at any depth, in \
                 one list, in the order they come in, without the nils. A dotted tail is \
                 one of the atoms.\n\n\
                 Example:\n\
                 (flatten-tree '(1 (2 . 3) nil (4 5 (6)) 7)) => (1 2 3 4 5 6 7)";

fn primitive_flatten_tree<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let mut atoms = Vec::new();
    let mut todo = vec![args[0].clone()];
    while let Some(value) = todo.pop() {
        match value {
            LispExp::Cons(cell) => {
                charge(ctx, 1)?;
                todo.push(cell.cdr.clone());
                todo.push(cell.car.clone());
            }
            nil if nil.is_nil() => {}
            atom => atoms.push(atom),
        }
    }
    Ok(LispExp::proper_list(atoms))
}

const MAPCAN_DOC: &str = "(mapcan FUNCTION SEQUENCE): Call FUNCTION on each element of SEQUENCE, \
                 a list, a vector or a string, whose characters it gets as their codes, and \
                 return the lists it returns joined into one, as `nconc' joins them: the \
                 last may end in an atom.\n\n\
                 Example:\n\
                 (mapcan (lambda (x) (and (numberp x) (list x))) '(a 1 b 2)) => (1 2)";

fn primitive_mapcan<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (items, _) = elements_of(&args[1], ctx)?;
    let mut results = Vec::with_capacity(items.len());
    for item in items {
        results.push(call_callable(&args[0], &[item], env.clone(), ctx)?);
    }
    let Some(last) = results.iter().rposition(|result| !result.is_nil()) else {
        return Ok(LispExp::nil());
    };
    let mut joined = Vec::new();
    for result in &results[..last] {
        let (items, _) = cells(result, ctx)?;
        joined.extend(items);
    }
    Ok(LispExp::improper_list(joined, results[last].clone()))
}

/// The first element of ALIST, a list, that is a cons cell whose cdr SAME
/// finds equal to KEY, or nil.
fn find_by_cdr<T: LispContext>(
    key: &LispExp<T>,
    alist: &LispExp<T>,
    ctx: &T,
    same: Same<T>,
) -> Result<LispExp<T>, EvalError<T>> {
    if !is_list_value(alist) {
        return Err(not_a_list(alist));
    }
    let mut tail = alist;
    while let LispExp::Cons(cell) = tail {
        match &cell.car {
            LispExp::Cons(entry) if same(&entry.cdr, key, ctx)? => return Ok(cell.car.clone()),
            LispExp::Cons(_) => {}
            _ => charge(ctx, 1)?,
        }
        tail = &cell.cdr;
    }
    Ok(LispExp::nil())
}

const RASSQ_DOC: &str = "(rassq KEY ALIST): Return the first element of ALIST whose cdr is `eq' \
                 to KEY, or nil.\n\n\
                 Example:\n\
                 (rassq 2 '((a . 1) (b . 2))) => (b . 2)";

fn primitive_rassq<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    find_by_cdr(&args[0], &args[1], ctx, charged_eq)
}

const RASSOC_DOC: &str = "(rassoc KEY ALIST): Return the first element of ALIST whose cdr is \
                 `equal' to KEY, or nil.\n\n\
                 Example:\n\
                 (rassoc \"b\" '((1 . \"a\") (2 . \"b\"))) => (2 . \"b\")";

fn primitive_rassoc<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    find_by_cdr(&args[0], &args[1], ctx, charged_equal)
}

const ASSOC_DEFAULT_DOC: &str = "(assoc-default KEY ALIST &optional TEST DEFAULT): Look KEY up \
                 in ALIST, whose elements are cons cells or other values. Each element, or \
                 its car when it is a cons cell, is compared with KEY by calling TEST, \
                 `equal' when it is omitted or nil, with the element first. For the first \
                 that matches, return its cdr if it is a cons cell and DEFAULT otherwise; \
                 when none matches, return nil.\n\n\
                 Example:\n\
                 (assoc-default \"b\" '((\"a\" . 1) (\"b\" . 2))) => 2\n\
                 (assoc-default 'x '(y x) nil 'found)          => found";

fn primitive_assoc_default<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 4)?;
    let test = args.get(2).filter(|test| !test.is_nil());
    let (elements, _) = cells(&args[1], ctx)?;
    for element in elements {
        let (compared, value) = match &element {
            LispExp::Cons(cell) => (cell.car.clone(), cell.cdr.clone()),
            other => (
                other.clone(),
                args.get(3).cloned().unwrap_or_else(LispExp::nil),
            ),
        };
        let found = match test {
            Some(test) => {
                call_callable(test, &[compared, args[0].clone()], env.clone(), ctx)?.is_truthy()
            }
            None => charged_equal(&compared, &args[0], ctx)?,
        };
        if found {
            return Ok(value);
        }
    }
    Ok(LispExp::nil())
}

/// The text of VALUE, a string or a symbol, or None for anything else.
fn text_of<T: LispContext>(value: &LispExp<T>) -> Option<&str> {
    match value {
        LispExp::String(text) | LispExp::Symbol(text) => Some(text),
        _ => None,
    }
}

/// Whether A and B are the same text, ignoring case when FOLD, at a unit of
/// fuel per byte, as `string=` pays.
fn same_text<T: LispContext>(a: &str, b: &str, fold: bool, ctx: &T) -> Result<bool, EvalError<T>> {
    charge(ctx, 1 + a.len() + b.len())?;
    Ok(if fold {
        a.chars()
            .flat_map(char::to_lowercase)
            .eq(b.chars().flat_map(char::to_lowercase))
    } else {
        a == b
    })
}

const ASSOC_STRING_DOC: &str = "(assoc-string KEY LIST &optional CASE-FOLD): Return the first \
                 element of LIST that is, or whose car is, a string or a symbol with the \
                 text of KEY, a string or a symbol; nil when there is none. Case is \
                 ignored when CASE-FOLD is non-nil. Other elements are passed over.\n\n\
                 Example:\n\
                 (assoc-string \"B\" '((\"a\" . 1) (\"b\" . 2)) t) => (\"b\" . 2)\n\
                 (assoc-string 'b '(a b c))                  => b";

fn primitive_assoc_string<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 3)?;
    let key = text_of(&args[0]).ok_or_else(|| EvalError::WrongArgumentType {
        expected: "String or symbol".into(),
        got: args[0].clone(),
    })?;
    let fold = args.get(2).is_some_and(LispExp::is_truthy);
    let (elements, _) = cells(&args[1], ctx)?;
    for element in elements {
        let compared = match &element {
            LispExp::Cons(cell) => &cell.car,
            other => other,
        };
        if let Some(text) = text_of(compared)
            && same_text(text, key, fold, ctx)?
        {
            return Ok(element);
        }
    }
    Ok(LispExp::nil())
}

const MEMBER_IGNORE_CASE_DOC: &str = "(member-ignore-case ELT LIST): Return the tail of LIST \
                 that begins with the first string equal to ELT, a string, ignoring case; \
                 nil when there is none. Elements that are not strings are passed over.\n\n\
                 Example:\n\
                 (member-ignore-case \"B\" '(\"a\" \"b\" \"c\")) => (\"b\" \"c\")";

fn primitive_member_ignore_case<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let wanted = expect_string(&args[0])?;
    if !is_list_value(&args[1]) {
        return Err(not_a_list(&args[1]));
    }
    let mut tail = &args[1];
    while let LispExp::Cons(cell) = tail {
        match &cell.car {
            LispExp::String(text) if same_text(text, wanted, true, ctx)? => {
                return Ok(tail.clone());
            }
            LispExp::String(_) => {}
            _ => charge(ctx, 1)?,
        }
        tail = &cell.cdr;
    }
    Ok(LispExp::nil())
}

/// The number of cons cells of VALUE, followed as a list, and what ends it.
fn walked<T: LispContext>(value: &LispExp<T>, ctx: &T) -> Result<(usize, bool), EvalError<T>> {
    let mut count = 0;
    let mut tail = value;
    while let LispExp::Cons(cell) = tail {
        charge(ctx, 1)?;
        count += 1;
        tail = &cell.cdr;
    }
    Ok((count, tail.is_nil()))
}

const PROPER_LIST_P_DOC: &str = "(proper-list-p OBJECT): Return the length of OBJECT if it is a \
                 proper list, a list ending in nil, and nil otherwise: 0 for nil itself, \
                 nil for a dotted list or a value that is no list.\n\n\
                 Example:\n\
                 (proper-list-p '(a b)) => 2\n\
                 (proper-list-p '(a . b)) => nil";

fn primitive_proper_list_p<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let (count, proper) = walked(&args[0], ctx)?;
    Ok(if proper {
        LispExp::number(count as f64)
    } else {
        LispExp::nil()
    })
}

const SAFE_LENGTH_DOC: &str = "(safe-length LIST): Return the number of cons cells of LIST, \
                 without an error for a dotted list, and 0 for a value that is no list.\n\n\
                 Example:\n\
                 (safe-length '(a b . c)) => 2\n\
                 (safe-length 5)          => 0";

fn primitive_safe_length<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let (count, _) = walked(&args[0], ctx)?;
    Ok(LispExp::number(count as f64))
}

const ENSURE_LIST_DOC: &str = "(ensure-list OBJECT): Return OBJECT if it is a list, nil \
                 included, and a list holding OBJECT otherwise.\n\n\
                 Example:\n\
                 (ensure-list '(a b)) => (a b)\n\
                 (ensure-list 'a)     => (a)";

fn primitive_ensure_list<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(if is_list_value(&args[0]) {
        args[0].clone()
    } else {
        LispExp::proper_list(vec![args[0].clone()])
    })
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("cadr", primitive_cadr, CADR_DOC);
    into.function("cddr", primitive_cddr, CDDR_DOC);
    into.function("caar", primitive_caar, CAAR_DOC);
    into.function("cdar", primitive_cdar, CDAR_DOC);
    into.function("car-safe", primitive_car_safe, CAR_SAFE_DOC);
    into.function("cdr-safe", primitive_cdr_safe, CDR_SAFE_DOC);
    into.function("butlast", primitive_butlast, BUTLAST_DOC);
    into.function("nbutlast", primitive_butlast, NBUTLAST_DOC);
    into.function("copy-sequence", primitive_copy_sequence, COPY_SEQUENCE_DOC);
    into.function("copy-tree", primitive_copy_tree, COPY_TREE_DOC);
    into.function("flatten-tree", primitive_flatten_tree, FLATTEN_TREE_DOC);
    into.function("mapcan", primitive_mapcan, MAPCAN_DOC);
    into.function("rassq", primitive_rassq, RASSQ_DOC);
    into.function("rassoc", primitive_rassoc, RASSOC_DOC);
    into.function("assoc-default", primitive_assoc_default, ASSOC_DEFAULT_DOC);
    into.function("assoc-string", primitive_assoc_string, ASSOC_STRING_DOC);
    into.function(
        "member-ignore-case",
        primitive_member_ignore_case,
        MEMBER_IGNORE_CASE_DOC,
    );
    into.function("proper-list-p", primitive_proper_list_p, PROPER_LIST_P_DOC);
    into.function("safe-length", primitive_safe_length, SAFE_LENGTH_DOC);
    into.function("ensure-list", primitive_ensure_list, ENSURE_LIST_DOC);
}
