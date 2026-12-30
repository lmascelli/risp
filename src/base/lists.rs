//! List primitives. Traversals charge fuel per element.
use super::*;
use std::slice::from_ref;

const ADD_TO_LIST_DOC: &str = "(add-to-list LIST-VAR &rest ELEMENTS): Prepend each of \
                 ELEMENTS not already `member` of the list bound to LIST-VAR, \
                 and rebind LIST-VAR to the result. Returns LIST-VAR. Unlike \
                 real Elisp's `add-to-list`, this accepts several ELEMENTS at \
                 once and has no APPEND or COMPARE-FN argument. LIST-VAR must \
                 already be bound to a list. Only the first occurrence of each \
                 new element is prepended, so new elements appear in reverse \
                 argument order. Existing duplicates are preserved.\n\n\
                 Example:\n\
                 (defvar my-list '(2 3))\n\
                 (add-to-list 'my-list 1) => my-list\n\
                 my-list                  => (1 2 3)\n\
                 (add-to-list 'my-list 1) ; 1 already present, unchanged\n\
                 my-list                  => (1 2 3)";

fn primitive_add_to_list<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.len() < 2 {
        Err(EvalError::WrongNumberOfArguments {
            expected: 2,
            got: args.len(),
        })
    } else {
        if let LispExp::Symbol(list_name) = &args[0] {
            if let Some(list) = env.variable(list_name).filter(is_list_value) {
                // Every cell and every comparison is paid for before the
                // variable changes: a budget that runs out leaves it as it was.
                let mut new_list = expect_list(&list, ctx)?;
                let mut added = Vec::new();
                for item in &args[1..] {
                    if !charged_contains(&added, item, ctx)?
                        && !charged_contains(&new_list, item, ctx)?
                    {
                        added.push(item.clone());
                    }
                }
                added.reverse();
                added.append(&mut new_list);
                let _ = env.assign(list_name, LispExp::proper_list(added));
                Ok(args[0].clone())
            } else {
                Err(EvalError::RuntimeMessage(format!(
                    "[ERROR] add-to-list {} is not an existing list",
                    list_name
                )))
            }
        } else {
            Err(EvalError::WrongArgumentType {
                expected: "Symbol".into(),
                got: args[0].clone(),
            })
        }
    }
}

const APPEND_TO_LIST_DOC: &str = "(append-to-list LIST-VAR &rest ELEMENTS): Like `add-to-list`, \
                 but appends each of ELEMENTS not already present to the end \
                 of the list bound to LIST-VAR instead of the front. Not a \
                 standard Elisp primitive. Only the first occurrence of each \
                 new element is appended, in argument order. Existing \
                 duplicates are preserved.\n\n\
                 Example:\n\
                 (defvar my-list '(1 2))\n\
                 (append-to-list 'my-list 3) => my-list\n\
                 my-list                     => (1 2 3)";

fn primitive_append_to_list<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.len() < 2 {
        Err(EvalError::WrongNumberOfArguments {
            expected: 2,
            got: args.len(),
        })
    } else {
        if let LispExp::Symbol(list_name) = &args[0] {
            if let Some(list) = env.variable(list_name).filter(is_list_value) {
                // Paid for in full before the variable changes, as in add-to-list.
                let mut new_list = expect_list(&list, ctx)?;
                for item in &args[1..] {
                    if !charged_contains(&new_list, item, ctx)? {
                        new_list.push(item.clone());
                    }
                }
                let _ = env.assign(list_name, LispExp::proper_list(new_list));
                Ok(args[0].clone())
            } else {
                Err(EvalError::RuntimeMessage(format!(
                    "[ERROR] append-to-list {} is not an existing list",
                    list_name
                )))
            }
        } else {
            Err(EvalError::WrongArgumentType {
                expected: "Symbol".into(),
                got: args[0].clone(),
            })
        }
    }
}

const REMOVE_FROM_LIST_DOC: &str = "(remove-from-list LIST-VAR &rest ELEMENTS): Rebind LIST-VAR \
                 to a copy of its list with every element `equal` to one of \
                 ELEMENTS removed. Returns LIST-VAR. Not a standard Elisp \
                 primitive.\n\n\
                 Example:\n\
                 (defvar my-list '(1 2 3 4))\n\
                 (remove-from-list 'my-list 2 4) => my-list\n\
                 my-list                         => (1 3)";

fn primitive_remove_from_list<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.len() < 2 {
        Err(EvalError::WrongNumberOfArguments {
            expected: 2,
            got: args.len(),
        })
    } else {
        if let LispExp::Symbol(list_name) = &args[0] {
            if let Some(list) = env.variable(list_name).filter(is_list_value) {
                // Paid for in full before the variable changes, as in add-to-list.
                let mut new_list = vec![];
                for el in expect_list(&list, ctx)? {
                    if !charged_contains(&args[1..], &el, ctx)? {
                        new_list.push(el);
                    }
                }
                let _ = env.assign(list_name, LispExp::proper_list(new_list));
                Ok(args[0].clone())
            } else {
                Err(EvalError::RuntimeMessage(format!(
                    "[ERROR] remove-from-list {} is not an existing list",
                    list_name
                )))
            }
        } else {
            Err(EvalError::WrongArgumentType {
                expected: "Symbol".into(),
                got: args[0].clone(),
            })
        }
    }
}

const CAR_DOC: &str = "(car LIST): Return the first element of LIST, or nil if LIST \
                 is nil.\n\n\
                 Example:\n\
                 (car '(1 2 3)) => 1\n\
                 (car nil)      => nil";

fn primitive_car<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    match &args[0] {
        LispExp::Cons(cell) => Ok(cell.car.clone()),
        other if other.is_nil() => Ok(LispExp::nil()),
        other => Err(EvalError::WrongArgumentType {
            expected: "List".into(),
            got: other.clone(),
        }),
    }
}

const CDR_DOC: &str = "(cdr LIST): Return LIST with its first element removed, or \
                 nil if LIST is nil or has one element. On a dotted pair, \
                 returns the tail.\n\n\
                 Example:\n\
                 (cdr '(1 2 3))   => (2 3)\n\
                 (cdr '(1))       => nil\n\
                 (cdr (cons 1 2)) => 2";

fn primitive_cdr<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    match &args[0] {
        LispExp::Cons(cell) => Ok(cell.cdr.clone()),
        other if other.is_nil() => Ok(LispExp::nil()),
        other => Err(EvalError::WrongArgumentType {
            expected: "List".into(),
            got: other.clone(),
        }),
    }
}

const CONS_DOC: &str = "(cons CAR CDR): Construct a new cons cell with CAR as its \
                 first element and CDR as its rest. If CDR is a list, the \
                 result is a proper list; if CDR is anything else (other than \
                 nil), the result is a dotted pair.\n\n\
                 Example:\n\
                 (cons 1 '(2 3)) => (1 2 3)\n\
                 (cons 1 2)      => (1 . 2)";

fn primitive_cons<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    Ok(LispExp::cons(args[0].clone(), args[1].clone()))
}

const LIST_DOC: &str = "(list &rest ARGS): Return a newly built list containing \
                 ARGS.\n\n\
                 Example:\n\
                 (list 1 2 3) => (1 2 3)\n\
                 (list)       => nil";

fn primitive_list<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    Ok(args
        .iter()
        .rev()
        .fold(LispExp::nil(), |cdr, car| LispExp::cons(car.clone(), cdr)))
}

const NTH_DOC: &str = "(nth N LIST): Return the Nth element of LIST (zero-indexed), \
                 or nil if N is negative or past the end of LIST.\n\n\
                 Example:\n\
                 (nth 0 '(a b c)) => a\n\
                 (nth 2 '(a b c)) => c\n\
                 (nth 5 '(a b c)) => nil";

fn primitive_nth<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let n = expect_number(&args[0])?;
    if n < 0.0 {
        return Ok(LispExp::nil());
    }
    // Reject syntax nodes explicitly: their iterator would otherwise return no items.
    match &args[1] {
        LispExp::Cons(_) => {}
        other if other.is_nil() => return Ok(LispExp::nil()),
        other => {
            return Err(EvalError::WrongArgumentType {
                expected: "List".into(),
                got: other.clone(),
            });
        }
    }

    charged_nth(&args[1], n as usize, ctx)
}

const NTHCDR_DOC: &str = "(nthcdr N LIST): Return LIST with its first N elements \
                 removed. A negative N is treated as 0. Returns nil once N is \
                 at or past the end of LIST.\n\n\
                 Example:\n\
                 (nthcdr 2 '(1 2 3 4)) => (3 4)\n\
                 (nthcdr 99 '(1 2 3))  => nil";

fn primitive_nthcdr<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let n = expect_number(&args[0])?.max(0.0) as usize;
    let mut cursor = args[1].clone();
    for _ in 0..n {
        // Charge only visited cells; the requested index may exceed the list length.
        charge(ctx, 1)?;
        match &cursor {
            LispExp::Cons(cell) => cursor = cell.cdr.clone(),
            other if other.is_nil() => return Ok(LispExp::nil()),
            other => {
                return Err(EvalError::WrongArgumentType {
                    expected: "List".into(),
                    got: other.clone(),
                });
            }
        }
    }
    Ok(cursor)
}

const LAST_DOC: &str = "(last LIST &optional N): Return the last N cells of LIST, \
                 1 by default: the list of its last element, not the element, which \
                 is (car (last LIST)). With N at or past the length of LIST, all of \
                 LIST; with N of 0, what ends LIST, nil for a proper list; with a \
                 negative N, nil. LIST is shared, not copied. A dotted list keeps its \
                 end: (last '(1 2 . 3)) is (2 . 3).\n\n\
                 Example:\n\
                 (last '(1 2 3))       => (3)\n\
                 (car (last '(1 2 3))) => 3\n\
                 (last '(1 2 3) 2)     => (2 3)\n\
                 (last nil)            => nil";

fn primitive_last<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.is_empty() || args.len() > 2 {
        return Err(EvalError::WrongNumberOfArguments {
            expected: 1,
            got: args.len(),
        });
    }
    let n = match args.get(1) {
        Some(n) if !n.is_nil() => expect_number(n)?,
        _ => 1.0,
    };
    if n < 0.0 {
        return Ok(LispExp::nil());
    }
    // The cells are counted first, then the walk stops N from the end: two
    // walks, each cell charged when it is reached, and nothing copied.
    let mut cells = 0usize;
    let mut cursor = &args[0];
    loop {
        match cursor {
            LispExp::Cons(cell) => {
                charge(ctx, 1)?;
                cells += 1;
                cursor = &cell.cdr;
            }
            _ if cells > 0 || cursor.is_nil() => break,
            other => {
                return Err(EvalError::WrongArgumentType {
                    expected: "List".into(),
                    got: other.clone(),
                });
            }
        }
    }
    let skip = cells.saturating_sub(n as usize);
    let mut tail = &args[0];
    for _ in 0..skip {
        if let LispExp::Cons(cell) = tail {
            charge(ctx, 1)?;
            tail = &cell.cdr;
        }
    }
    Ok(tail.clone())
}

const LENGTH_DOC: &str = "(length SEQUENCE): Return the number of elements in \
                 SEQUENCE, which may be a list, vector, string, or nil (0).\n\n\
                 Example:\n\
                 (length '(1 2 3)) => 3\n\
                 (length \"abc\")    => 3\n\
                 (length nil)      => 0";

fn primitive_length<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let len = match &args[0] {
        LispExp::Cons(_) => {
            // A list is charged cell by cell during the count; the other
            // sequences, below, once their length is known.
            let mut cells = 0usize;
            let mut tail = &args[0];
            while let LispExp::Cons(cell) = tail {
                charge(ctx, 1)?;
                cells += 1;
                tail = &cell.cdr;
            }
            return Ok(LispExp::number(cells as f64));
        }
        LispExp::Vector(v) => v.len(),
        LispExp::String(s) => {
            let (count, read) = characters::count(s);
            // Known, if nothing was read.
            charge(ctx, count.min(read))?;
            return Ok(LispExp::number(count as f64));
        }
        other if other.is_nil() => 0,
        other => {
            return Err(EvalError::WrongArgumentType {
                expected: "Sequence".into(),
                got: other.clone(),
            });
        }
    };
    // Charge sequence traversal in addition to the evaluator step.
    charge(ctx, len)?;
    Ok(LispExp::number(len as f64))
}

const APPEND_DOC: &str = "(append &rest SEQUENCES): Concatenate all the given \
                 SEQUENCES into a list. If the final SEQUENCE is not a proper \
                 list, the result is a dotted list ending in that value. With \
                 no arguments, returns nil.\n\n\
                 Example:\n\
                 (append '(1 2) '(3 4)) => (1 2 3 4)\n\
                 (append '(1 2) 3)      => (1 2 . 3)\n\
                 (append)               => nil";

fn primitive_append<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.is_empty() {
        return Ok(LispExp::nil());
    }
    let mut result = Vec::new();
    for arg in &args[0..args.len() - 1] {
        result.extend(expect_list(arg, ctx)?);
    }
    Ok(LispExp::improper_list(result, args[args.len() - 1].clone()))
}

const REVERSE_DOC: &str = "(reverse SEQUENCE): Return a new sequence with the elements \
                 of SEQUENCE (a list, vector, or string) in reverse order.\n\n\
                 Example:\n\
                 (reverse '(1 2 3)) => (3 2 1)\n\
                 (reverse \"abc\")    => \"cba\"";

fn primitive_reverse<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    match &args[0] {
        LispExp::Cons(_) => {
            let mut v = expect_list(&args[0], ctx)?;
            v.reverse();
            Ok(LispExp::proper_list(v))
        }
        LispExp::Vector(v) => {
            charge(ctx, v.len())?;
            let mut v = (**v).to_vec();
            v.reverse();
            Ok(LispExp::vec(v))
        }
        LispExp::String(s) => {
            charge(ctx, s.chars().count())?;
            Ok(LispExp::string(s.chars().rev().collect()))
        }
        other if other.is_nil() => Ok(LispExp::nil()),
        other => Err(EvalError::WrongArgumentType {
            expected: "Sequence".into(),
            got: other.clone(),
        }),
    }
}

const SORT_DOC: &str = "(sort SEQUENCE PREDICATE): Return a new proper list or vector of the \
                 same kind as SEQUENCE, leaving the input unchanged. PREDICATE takes two \
                 elements and returns non-nil if the first must strictly precede the second. \
                 Elements that compare equal retain their original order. A symbol names a \
                 function, resolved once. A predicate error stops the sort immediately.\n\n\
                 Examples:\n\
                 (sort '(3 1 2) '<) => (1 2 3)\n\
                 (sort [1 3 2] '>) => [3 2 1]\n\
                 (sort '((2 a) (1 b) (2 c)) (lambda (x y) (< (car x) (car y))))\n\
                 => ((1 b) (2 a) (2 c))";

pub(super) fn primitive_sort<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    // A dotted tail must not silently disappear from the result.
    let vector = matches!(args[0], LispExp::Vector(_));
    let mut items = if vector {
        expect_list_or_vector(&args[0], ctx)?
    } else {
        let mut items = Vec::new();
        let mut tail = &args[0];
        while let LispExp::Cons(cell) = tail {
            charge(ctx, 1)?;
            items.push(cell.car.clone());
            tail = &cell.cdr;
        }
        if !tail.is_nil() {
            return Err(EvalError::WrongArgumentType {
                expected: "Proper list or vector".into(),
                got: args[0].clone(),
            });
        }
        items
    };
    let predicate = match &args[1] {
        LispExp::Symbol(name) => resolve_function(name, &env)?,
        value => value.clone(),
    };
    if !matches!(
        predicate,
        LispExp::Lambda(_) | LispExp::Primitive { .. } | LispExp::Native { .. }
    ) {
        return Err(EvalError::UncorrectFunctionDefinition);
    }

    // Bottom-up merge sort: a Lisp comparison can fail or exit nonlocally.
    // Ask only whether the right item precedes the left, taking the left
    // on ties. Even an inconsistent predicate cannot stall the merge.
    let mut merged = Vec::with_capacity(items.len());
    let mut width = 1;
    while width < items.len() {
        merged.clear();
        for pair in items.chunks(width * 2) {
            let (mut left, mut right) = pair.split_at(width.min(pair.len()));
            while let ([a, rest_a @ ..], [b, rest_b @ ..]) = (left, right) {
                charge(ctx, 1)?;
                let before = call_callable(&predicate, &[b.clone(), a.clone()], env.clone(), ctx)?;
                if before.is_truthy() {
                    merged.push(b.clone());
                    right = rest_b;
                } else {
                    merged.push(a.clone());
                    left = rest_a;
                }
            }
            merged.extend_from_slice(left);
            merged.extend_from_slice(right);
        }
        std::mem::swap(&mut items, &mut merged);
        width *= 2;
    }
    Ok(if vector {
        LispExp::vec(items)
    } else {
        LispExp::proper_list(items)
    })
}

const MEMBER_DOC: &str = "(member ELEMENT LIST): Return the first sublist of LIST whose \
                 car is `equal` to ELEMENT, or nil if not found.\n\n\
                 Example:\n\
                 (member 2 '(1 2 3)) => (2 3)\n\
                 (member 9 '(1 2 3)) => nil";

fn primitive_member<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    find_member(args, ctx, charged_equal)
}

const MEMQ_DOC: &str = "(memq ELEMENT LIST): Return the first sublist of LIST whose \
                 car is `eq` to ELEMENT, or nil if not found. Unlike `member`, \
                 compound values match only when they are the same object.\n\n\
                 Example:\n\
                 (memq 'b '(a b c)) => (b c)";

fn primitive_memq<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    find_member(args, ctx, charged_eq)
}

const ASSOC_DOC: &str = "(assoc KEY ALIST): Return the first element of ALIST (an \
                 association list of cons cells or lists) whose car is `equal` \
                 to KEY, or nil if not found.\n\n\
                 Example:\n\
                 (assoc 'b '((a . 1) (b . 2))) => (b . 2)\n\
                 (assoc 'z '((a . 1) (b . 2))) => nil";

fn primitive_assoc<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    find_assoc(args, ctx, charged_equal)
}

const ASSQ_DOC: &str = "(assq KEY ALIST): Like `assoc`, but compare KEY \
                 with `eq`. Compound keys match only when they are the same object.\n\n\
                 Example:\n\
                 (assq 'b '((a . 1) (b . 2))) => (b . 2)";

fn primitive_assq<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    find_assoc(args, ctx, charged_eq)
}

const ELT_DOC: &str = "(elt SEQUENCE N): Return the Nth element of SEQUENCE (a list, \
                 vector, or string), or nil if N is negative or past the end \
                 of SEQUENCE.\n\n\
                 Example:\n\
                 (elt '(a b c) 1) => b\n\
                 (elt \"abc\" 1)    => \"b\"";

fn primitive_elt<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let n = expect_number(&args[1])?;
    if n < 0.0 {
        return Ok(LispExp::nil());
    }
    let n = n as usize;
    match &args[0] {
        LispExp::Cons(_) => charged_nth(&args[0], n, ctx),
        LispExp::Vector(v) => Ok(v.get(n).cloned().unwrap_or_else(LispExp::nil)),
        LispExp::String(s) => {
            let (found, read) = characters::character(s, n);
            charge(ctx, read)?;
            Ok(found.map_or_else(LispExp::nil, |c| LispExp::string(c.to_string())))
        }
        other if other.is_nil() => Ok(LispExp::nil()),
        other => Err(EvalError::WrongArgumentType {
            expected: "Sequence".into(),
            got: other.clone(),
        }),
    }
}

const MAPCAR_DOC: &str = "(mapcar FUNCTION SEQUENCE): Apply FUNCTION to each element \
                 of SEQUENCE, a list or a vector, in turn and return a list of \
                 the results. FUNCTION may be a lambda, a primitive, or a \
                 symbol naming a function.\n\n\
                 Example:\n\
                 (mapcar '1+ '(1 2 3))              => (2 3 4)\n\
                 (mapcar '1+ [1 2 3])               => (2 3 4)\n\
                 (mapcar (lambda (x) (* x x)) '(1 2 3)) => (1 4 9)";

fn primitive_mapcar<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (count, items) = paid_elements(&args[1], ctx)?;
    let mut result = Vec::with_capacity(count);
    for item in items {
        result.push(call_callable(&args[0], from_ref(item), env.clone(), ctx)?);
    }
    Ok(LispExp::proper_list(result))
}

const MAPC_DOC: &str = "(mapc FUNCTION SEQUENCE): Apply FUNCTION to each element of \
                 SEQUENCE, a list or a vector, for its side effects and return \
                 SEQUENCE unchanged.\n\n\
                 Example:\n\
                 (mapc (lambda (x) (log (number-to-string x))) '(1 2 3))\n\
                 ; logs \"1\", \"2\", \"3\" and returns (1 2 3)";

fn primitive_mapc<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (_, items) = paid_elements(&args[1], ctx)?;
    for item in items {
        call_callable(&args[0], from_ref(item), env.clone(), ctx)?;
    }
    Ok(args[1].clone())
}

const APPLY_DOC: &str = "(apply FUNCTION &rest ARGS LIST): Call FUNCTION with ARGS \
                 followed by the elements of the final LIST argument, all \
                 spliced together. FUNCTION may be a lambda, a primitive, or a \
                 symbol naming a function.\n\n\
                 Example:\n\
                 (apply '+ '(1 2 3))       => 6\n\
                 (apply '+ 1 2 '(3 4))     => 10";

fn primitive_apply<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    some_arguments(args)?;
    let func = &args[0];
    if args.len() == 1 {
        return call_callable(func, &[], env, ctx);
    }
    let mut call_args = args[1..args.len() - 1].to_vec();
    call_args.extend(expect_list(&args[args.len() - 1], ctx)?);
    call_callable(func, &call_args, env, ctx)
}

const IDENTITY_DOC: &str = "(identity ARG): Return ARG unchanged.\n\n\
                 Example:\n\
                 (identity 42) => 42";

fn primitive_identity<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(args[0].clone())
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("add-to-list", primitive_add_to_list, ADD_TO_LIST_DOC);
    into.function(
        "append-to-list",
        primitive_append_to_list,
        APPEND_TO_LIST_DOC,
    );
    into.function(
        "remove-from-list",
        primitive_remove_from_list,
        REMOVE_FROM_LIST_DOC,
    );
    into.function("car", primitive_car, CAR_DOC);
    into.function("cdr", primitive_cdr, CDR_DOC);
    into.function("cons", primitive_cons, CONS_DOC);
    into.function("list", primitive_list, LIST_DOC);
    into.function("nth", primitive_nth, NTH_DOC);
    into.function("nthcdr", primitive_nthcdr, NTHCDR_DOC);
    into.function("last", primitive_last, LAST_DOC);
    into.function("length", primitive_length, LENGTH_DOC);
    into.function("append", primitive_append, APPEND_DOC);
    into.function("reverse", primitive_reverse, REVERSE_DOC);
    into.function("sort", primitive_sort, SORT_DOC);
    into.function("member", primitive_member, MEMBER_DOC);
    into.function("memq", primitive_memq, MEMQ_DOC);
    into.function("assoc", primitive_assoc, ASSOC_DOC);
    into.function("assq", primitive_assq, ASSQ_DOC);
    into.function("elt", primitive_elt, ELT_DOC);
    into.function("mapcar", primitive_mapcar, MAPCAR_DOC);
    into.function("mapc", primitive_mapc, MAPC_DOC);
    into.function("apply", primitive_apply, APPLY_DOC);
    into.function("identity", primitive_identity, IDENTITY_DOC);
}
