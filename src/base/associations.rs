//! Property lists and association lists read by key.
//!
//! Keys compare with `eq`: symbols, keywords and numbers by value. Fuel: one
//! unit per key compared, and one per cell copied.
use super::*;

const PLIST_GET_DOC: &str = "(plist-get PLIST PROP): Return the value after PROP in PLIST, a \
                 list of alternating keys and values, or nil when PROP is not one of its \
                 keys. Keys are compared with `eq'. The first of two equal keys counts.\n\n\
                 Example:\n\
                 (plist-get '(:name \"bash\" :args nil) :name) => \"bash\"\n\
                 (plist-get '(:name \"bash\") :args)          => nil";

fn primitive_plist_get<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let mut tail = &args[0];
    while let LispExp::Cons(key) = tail {
        // A last key without a value ends the search, as in Emacs.
        let LispExp::Cons(value) = &key.cdr else {
            return Ok(LispExp::nil());
        };
        if charged_eq(&key.car, &args[1], ctx)? {
            return Ok(value.car.clone());
        }
        tail = &value.cdr;
    }
    if tail.is_nil() {
        Ok(LispExp::nil())
    } else {
        Err(not_a_property_list(&args[0]))
    }
}

fn not_a_property_list<T: LispContext>(got: &LispExp<T>) -> EvalError<T> {
    EvalError::WrongArgumentType {
        expected: "Property list".into(),
        got: got.clone(),
    }
}

const PLIST_PUT_DOC: &str = "(plist-put PLIST PROP VALUE): Return PLIST with VALUE after PROP: in \
                 place of the value PROP had, or with both added at the end. Keys are \
                 compared with `eq'.\n\n\
                 PLIST itself is never changed, so the result has to be kept: \
                 (setq plist (plist-put plist prop value)).\n\n\
                 Example:\n\
                 (plist-put '(:a 1 :b 2) :a 3) => (:a 3 :b 2)\n\
                 (plist-put '(:a 1) :b 2)      => (:a 1 :b 2)";

fn primitive_plist_put<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 3)?;
    // The cells before the key are copied; those after its value are shared.
    let mut before = Vec::new();
    let mut tail = &args[0];
    while let LispExp::Cons(key) = tail {
        let LispExp::Cons(value) = &key.cdr else {
            return Err(not_a_property_list(&args[0]));
        };
        if charged_eq(&key.car, &args[1], ctx)? {
            before.extend([key.car.clone(), args[2].clone()]);
            return Ok(LispExp::improper_list(before, value.cdr.clone()));
        }
        charge(ctx, 1)?;
        before.extend([key.car.clone(), value.car.clone()]);
        tail = &value.cdr;
    }
    if !tail.is_nil() {
        return Err(not_a_property_list(&args[0]));
    }
    before.extend([args[1].clone(), args[2].clone()]);
    Ok(LispExp::proper_list(before))
}

const ALIST_GET_DOC: &str = "(alist-get KEY ALIST &optional DEFAULT): Return the cdr of the first \
                 entry of ALIST whose car is KEY, or DEFAULT when there is none. Keys are \
                 compared with `eq', so a string never matches: for those, use \
                 (cdr (assoc KEY ALIST)).\n\n\
                 Example:\n\
                 (alist-get 'b '((a . 1) (b . 2)))   => 2\n\
                 (alist-get 'z '((a . 1) (b . 2)) 0) => 0";

fn primitive_alist_get<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 3)?;
    Ok(match find_assoc(&args[..2], ctx, charged_eq)? {
        LispExp::Cons(entry) => entry.cdr.clone(),
        _ => args.get(2).cloned().unwrap_or_else(LispExp::nil),
    })
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("plist-get", primitive_plist_get, PLIST_GET_DOC);
    into.function("plist-put", primitive_plist_put, PLIST_PUT_DOC);
    into.function("alist-get", primitive_alist_get, ALIST_GET_DOC);
}
