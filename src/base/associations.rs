//! Property lists and association lists read by key.
//!
//! Keys compare with `eq`: symbols, keywords and numbers by value, unless the
//! caller gives a function, as Emacs's PREDICATE and TESTFN. Fuel: one unit
//! per key compared, besides what that function costs, and one per cell
//! copied.
use super::*;

/// How keys are compared: with `eq`, or with a function the caller gave,
/// called with the key found in the list and then the key asked for, as
/// Emacs calls PREDICATE and TESTFN.
enum KeyTest<'a, T: LispContext> {
    Eq,
    Function(&'a LispExp<T>, Arc<Env<T>>),
}

impl<'a, T: LispContext> KeyTest<'a, T> {
    /// `eq` when `given` is absent or nil, the function `given` otherwise.
    fn new(given: Option<&'a LispExp<T>>, env: &Arc<Env<T>>) -> Self {
        match given {
            Some(function) if !function.is_nil() => KeyTest::Function(function, env.clone()),
            _ => KeyTest::Eq,
        }
    }

    /// Whether `found` is the key `wanted`: one fuel unit, besides what the
    /// function costs.
    fn same(&self, found: &LispExp<T>, wanted: &LispExp<T>, ctx: &T) -> Result<bool, EvalError<T>> {
        match self {
            KeyTest::Eq => charged_eq(found, wanted, ctx),
            KeyTest::Function(function, env) => {
                charge(ctx, 1)?;
                let call = [found.clone(), wanted.clone()];
                Ok(call_callable(function, &call, env.clone(), ctx)?.is_truthy())
            }
        }
    }
}

const PLIST_GET_DOC: &str = "(plist-get PLIST PROP &optional PREDICATE): Return the value after \
                 PROP in PLIST, a list of alternating keys and values, or nil when PROP is \
                 not one of its keys. Keys are compared with `eq', or with PREDICATE when it \
                 is given: it is called with a key of PLIST and PROP. The first of two equal \
                 keys counts.\n\n\
                 As in Emacs, a PLIST that is not a property list is read as far as it is \
                 one, and the rest gives nil, not an error.\n\n\
                 Example:\n\
                 (plist-get '(:name \"bash\" :args nil) :name) => \"bash\"\n\
                 (plist-get '(:name \"bash\") :args)          => nil\n\
                 (plist-get '(\"a\" 1) \"a\" 'equal)             => 1";

fn primitive_plist_get<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 3)?;
    let test = KeyTest::new(args.get(2), &env);
    let mut tail = &args[0];
    while let LispExp::Cons(key) = tail {
        // A last key without a value ends the search, as in Emacs.
        let LispExp::Cons(value) = &key.cdr else {
            break;
        };
        if test.same(&key.car, &args[1], ctx)? {
            return Ok(value.car.clone());
        }
        tail = &value.cdr;
    }
    Ok(LispExp::nil())
}

fn not_a_property_list<T: LispContext>(got: &LispExp<T>) -> EvalError<T> {
    EvalError::WrongArgumentType {
        expected: "Property list".into(),
        got: got.clone(),
    }
}

const PLIST_PUT_DOC: &str = "(plist-put PLIST PROP VAL &optional PREDICATE): Return PLIST with \
                 VAL after PROP: in place of the value PROP had, or with both added at the \
                 end. Keys are compared with `eq', or with PREDICATE, as in `plist-get'.\n\n\
                 PLIST itself is never changed, so the result has to be kept: \
                 (setq plist (plist-put plist prop value)).\n\n\
                 Example:\n\
                 (plist-put '(:a 1 :b 2) :a 3) => (:a 3 :b 2)\n\
                 (plist-put '(:a 1) :b 2)      => (:a 1 :b 2)";

fn primitive_plist_put<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 3, 4)?;
    let test = KeyTest::new(args.get(3), &env);
    // The cells before the key are copied; those after its value are shared.
    let mut before = Vec::new();
    let mut tail = &args[0];
    while let LispExp::Cons(key) = tail {
        let LispExp::Cons(value) = &key.cdr else {
            return Err(not_a_property_list(&args[0]));
        };
        if test.same(&key.car, &args[1], ctx)? {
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

const ALIST_GET_DOC: &str = "(alist-get KEY ALIST &optional DEFAULT REMOVE TESTFN): Return the \
                 cdr of the first entry of ALIST whose car is KEY, or DEFAULT when there is \
                 none. Keys are compared with `eq', or with TESTFN when it is given: it is \
                 called with the car of an entry and KEY, so 'equal finds a string key.\n\n\
                 REMOVE is accepted and means nothing: in Emacs it is for `setf', which \
                 this Lisp does not have.\n\n\
                 Example:\n\
                 (alist-get 'b '((a . 1) (b . 2)))            => 2\n\
                 (alist-get 'z '((a . 1) (b . 2)) 0)          => 0\n\
                 (alist-get \"b\" '((\"b\" . 2)) nil nil 'equal) => 2";

fn primitive_alist_get<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 5)?;
    let test = KeyTest::new(args.get(4), &env);
    let found = find_assoc(&args[..2], ctx, |car, key, ctx| test.same(car, key, ctx))?;
    Ok(match found {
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
