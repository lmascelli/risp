//! Thread-safe mutable atoms.
use super::*;

const MAKE_ATOM_DOC: &str = "(make-atom VALUE): Return a new atom holding VALUE -- a box \
                 that several threads may read and write safely.\n\n\
                 Read it with `deref' and replace what is in it with `reset'; to change it \
                 from what it holds, as a counter does, use `swap' or `compare-and-set', since \
                 another thread may write between a `deref' and a `reset'. Atoms and hash tables \
                 are the only mutable things that cross a thread boundary; everything else a \
                 thread touches is its own.\n\n\
                 Example:\n\
                 (setq counter (make-atom 0))\n\
                 (reset counter 1)\n\
                 (deref counter) => 1";

fn primitive_make_atom<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::Atom(SharedAtom(Arc::new(RwLock::new(
        args[0].clone(),
    )))))
}

const DEREF_DOC: &str = "(deref ATOM): Return the current value stored in ATOM.\n\n\
                 Example:\n\
                 (setq counter (make-atom 0))\n\
                 (deref counter) => 0";

fn primitive_deref<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    if let LispExp::Atom(atom_lock) = &args[0] {
        let guard = atom_lock
            .0
            .read()
            .map_err(|_| EvalError::UncorrectFunctionDefinition)?;
        Ok(guard.clone())
    } else {
        Err(EvalError::WrongArgumentType {
            expected: "Atom".into(),
            got: args[0].clone(),
        })
    }
}

const RESET_DOC: &str = "(reset ATOM NEWVAL): Set ATOM's stored value to NEWVAL and \
                 return NEWVAL. To compute NEWVAL from the old value, use `swap': \
                 (reset ATOM (+ (deref ATOM) 1)) can lose an update made by another \
                 thread in between.\n\n\
                 Example:\n\
                 (setq counter (make-atom 0))\n\
                 (reset counter 42) => 42\n\
                 (deref counter)    => 42";

fn primitive_reset<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    if let LispExp::Atom(atom_lock) = &args[0] {
        let new_val = &args[1];
        let previous = {
            let mut guard = atom_lock
                .0
                .write()
                .map_err(|_| EvalError::UncorrectFunctionDefinition)?;
            std::mem::replace(&mut *guard, new_val.clone())
        };

        drop(previous);
        Ok(new_val.clone())
    } else {
        Err(EvalError::WrongArgumentType {
            expected: "Atom".into(),
            got: args[0].clone(),
        })
    }
}

/// The atom in `value`, or the error every atom primitive gives otherwise.
fn expect_atom<T: LispContext>(value: &LispExp<T>) -> Result<&SharedAtom<T>, EvalError<T>> {
    match value {
        LispExp::Atom(atom) => Ok(atom),
        other => Err(EvalError::WrongArgumentType {
            expected: "Atom".into(),
            got: other.clone(),
        }),
    }
}

/// Store `new` in `atom` if it still holds a value `eq` to `expected`. The
/// replaced value is returned so that the caller drops it outside the lock.
fn store_if_eq<T: LispContext>(
    atom: &SharedAtom<T>,
    expected: &LispExp<T>,
    new: &LispExp<T>,
) -> Result<Option<LispExp<T>>, EvalError<T>> {
    let mut guard = atom
        .0
        .write()
        .map_err(|_| EvalError::UncorrectFunctionDefinition)?;
    Ok(predicates::is_eq(&guard, expected).then(|| std::mem::replace(&mut *guard, new.clone())))
}

const COMPARE_AND_SET_DOC: &str = "(compare-and-set ATOM OLD NEW): If ATOM holds a value \
                 `eq' to OLD, store NEW in it and return t; otherwise leave it and return \
                 nil. The test and the store happen together, so no other thread can \
                 change ATOM in between.\n\n\
                 The comparison is `eq': numbers and symbols compare by value, anything \
                 else by identity. A value that changed and came back to an `eq' one \
                 (1, then 2, then 1 again) counts as unchanged.\n\n\
                 Example:\n\
                 (setq counter (make-atom 0))\n\
                 (compare-and-set counter 0 1) => t\n\
                 (compare-and-set counter 0 2) => nil\n\
                 (deref counter)               => 1";

fn primitive_compare_and_set<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 3)?;
    let atom = expect_atom(&args[0])?;
    let previous = store_if_eq(atom, &args[1], &args[2])?;
    let stored = previous.is_some();
    // The replaced value is released here, after the lock.
    drop(previous);
    Ok(LispExp::boolean(stored))
}

const SWAP_DOC: &str = "(swap ATOM FUNCTION &rest ARGS): Replace the value of ATOM \
                 with (FUNCTION VALUE ARGS...) and return the new value, without losing \
                 an update made by another thread at the same time.\n\n\
                 FUNCTION runs outside the atom's lock, so it may read ATOM itself. \
                 When another thread changed ATOM while FUNCTION was running, the result \
                 is discarded and FUNCTION runs again on the new value: it may be called \
                 more than once, and should have no side effects. The test is that of \
                 `compare-and-set'.\n\n\
                 Example:\n\
                 (setq counter (make-atom 0))\n\
                 (swap counter #'+ 5) => 5\n\
                 (swap counter (lambda (n) (* n 2))) => 10";

fn primitive_swap<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.len() < 2 {
        return Err(EvalError::WrongNumberOfArguments {
            expected: 2,
            got: args.len(),
        });
    }
    let atom = expect_atom(&args[0])?;
    let mut call_args = Vec::with_capacity(args.len() - 1);
    loop {
        // Each attempt costs a unit, so a native FUNCTION that never wins
        // still runs out of fuel.
        charge(ctx, 1)?;
        let old = atom
            .0
            .read()
            .map_err(|_| EvalError::UncorrectFunctionDefinition)?
            .clone();
        call_args.clear();
        call_args.push(old.clone());
        call_args.extend_from_slice(&args[2..]);
        let new = call_callable(&args[1], &call_args, env.clone(), ctx)?;
        if let Some(previous) = store_if_eq(atom, &old, &new)? {
            drop(previous);
            return Ok(new);
        }
    }
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("make-atom", primitive_make_atom, MAKE_ATOM_DOC);
    into.function("deref", primitive_deref, DEREF_DOC);
    into.function("reset", primitive_reset, RESET_DOC);
    into.function(
        "compare-and-set",
        primitive_compare_and_set,
        COMPARE_AND_SET_DOC,
    );
    into.function("swap", primitive_swap, SWAP_DOC);
}
