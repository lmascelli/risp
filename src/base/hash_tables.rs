//! Mutable hash tables: `make-hash-table`, `gethash`, `puthash` and the rest.
use super::predicates::is_eq;
use super::*;
use crate::hash_table::{Entry, HashTest};

const MAKE_HASH_TABLE_DOC: &str = "(make-hash-table &rest KEYWORD-ARGS): Return a new, empty \
                 hash table.\n\n\
                 :test names how keys compare: `eql' (the default) and `eq' compare numbers and \
                 symbols by value and everything else by identity; `equal' compares strings, \
                 lists and vectors by their contents. :size is accepted and ignored. Unlike a \
                 map, a hash table is changed in place: `puthash' does not copy it, so filling \
                 one with N entries costs N insertions. Like an atom, it may be shared between \
                 threads. Entries keep the order they were first put in.\n\n\
                 Example:\n\
                 (setq h (make-hash-table :test 'equal))\n\
                 (puthash \"one\" 1 h)\n\
                 (gethash \"one\" h) => 1";

const GETHASH_DOC: &str = "(gethash KEY TABLE &optional DEFAULT): Return the value TABLE \
                 associates with KEY, or DEFAULT (nil when omitted) when it has none.\n\n\
                 Example:\n\
                 (setq h (make-hash-table))\n\
                 (puthash 'a 1 h)\n\
                 (gethash 'a h) => 1\n\
                 (gethash 'b h 0) => 0";

const PUTHASH_DOC: &str = "(puthash KEY VALUE TABLE): Associate KEY with VALUE in TABLE, \
                 replacing any earlier value, and return VALUE.\n\n\
                 Example:\n\
                 (setq h (make-hash-table))\n\
                 (puthash 'a 1 h) => 1";

const REMHASH_DOC: &str = "(remhash KEY TABLE): Remove KEY and its value from TABLE, if it is \
                 there, and return nil.\n\n\
                 Example:\n\
                 (setq h (make-hash-table))\n\
                 (puthash 'a 1 h)\n\
                 (remhash 'a h)\n\
                 (gethash 'a h) => nil";

const CLRHASH_DOC: &str = "(clrhash TABLE): Remove every entry of TABLE and return TABLE.\n\n\
                 Example:\n\
                 (setq h (make-hash-table))\n\
                 (puthash 'a 1 h)\n\
                 (hash-table-count (clrhash h)) => 0";

const MAPHASH_DOC: &str = "(maphash FUNCTION TABLE): Call FUNCTION with each key and its \
                 value, in the order the keys were first put in, and return nil.\n\n\
                 FUNCTION sees the entries TABLE had when `maphash' started: it may put or \
                 remove entries, and those changes are seen afterwards, not by this walk.\n\n\
                 Example:\n\
                 (setq h (make-hash-table))\n\
                 (puthash 'a 1 h)\n\
                 (puthash 'b 2 h)\n\
                 (setq sum 0)\n\
                 (maphash (lambda (k v) (setq sum (+ sum v))) h)\n\
                 sum => 3";

const HASH_TABLE_COUNT_DOC: &str = "(hash-table-count TABLE): Return the number of entries in \
                 TABLE.\n\n\
                 Example:\n\
                 (hash-table-count (make-hash-table)) => 0";

const HASH_TABLE_P_DOC: &str = "(hash-table-p OBJECT): Return t if OBJECT is a hash table, nil \
                 otherwise.\n\n\
                 Example:\n\
                 (hash-table-p (make-hash-table)) => t\n\
                 (hash-table-p (make-map)) => nil";

const HASH_TABLE_TEST_DOC: &str = "(hash-table-test TABLE): Return the symbol naming how TABLE \
                 compares keys: `eq', `eql' or `equal'.\n\n\
                 Example:\n\
                 (hash-table-test (make-hash-table :test 'equal)) => equal";

const HASH_TABLE_KEYS_DOC: &str = "(hash-table-keys TABLE): Return a list of the keys of TABLE, \
                 in the order they were first put in.\n\n\
                 Example:\n\
                 (setq h (make-hash-table))\n\
                 (puthash 'a 1 h)\n\
                 (puthash 'b 2 h)\n\
                 (hash-table-keys h) => (a b)";

const HASH_TABLE_VALUES_DOC: &str = "(hash-table-values TABLE): Return a list of the values of \
                 TABLE, in the order their keys were first put in.\n\n\
                 Example:\n\
                 (setq h (make-hash-table))\n\
                 (puthash 'a 1 h)\n\
                 (puthash 'b 2 h)\n\
                 (hash-table-values h) => (1 2)";

fn expect_table<T: LispContext>(exp: &LispExp<T>) -> Result<&SharedHashTable<T>, EvalError<T>> {
    match exp {
        LispExp::HashTable(table) => Ok(table),
        other => Err(EvalError::WrongArgumentType {
            expected: "HashTable".into(),
            got: other.clone(),
        }),
    }
}

/// Run `body` with the key comparison of `test`: `equal` pays one fuel unit
/// per pair of nodes compared, as the `equal` primitive does.
fn with_test<T: LispContext, R>(
    test: HashTest,
    ctx: &T,
    body: impl FnOnce(crate::hash_table::Compare<'_, T, EvalError<T>>) -> R,
) -> R {
    match test {
        HashTest::Eq | HashTest::Eql => body(&mut |a, b| Ok(is_eq(a, b))),
        HashTest::Equal => body(&mut |a, b| charged_equal(a, b, ctx)),
    }
}

fn primitive_make_hash_table<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if !args.len().is_multiple_of(2) {
        return Err(EvalError::RuntimeMessage(
            "make-hash-table: keyword arguments come in pairs".into(),
        ));
    }
    let mut test = HashTest::Eql;
    for pair in args.chunks(2) {
        let keyword = match &pair[0] {
            LispExp::Symbol(name) => name.as_str(),
            other => {
                return Err(EvalError::WrongArgumentType {
                    expected: "Keyword".into(),
                    got: other.clone(),
                });
            }
        };
        match (keyword, &pair[1]) {
            (":test", LispExp::Symbol(name)) => {
                test = match name.as_str() {
                    "eq" => HashTest::Eq,
                    "eql" => HashTest::Eql,
                    "equal" => HashTest::Equal,
                    other => {
                        return Err(EvalError::RuntimeMessage(format!(
                            "make-hash-table: unknown test {other}"
                        )));
                    }
                }
            }
            (":test", other) => {
                return Err(EvalError::WrongArgumentType {
                    expected: "Symbol".into(),
                    got: other.clone(),
                });
            }
            (":size", LispExp::Number(_)) => {}
            (":size", other) => {
                return Err(EvalError::WrongArgumentType {
                    expected: "Number".into(),
                    got: other.clone(),
                });
            }
            (other, _) => {
                return Err(EvalError::RuntimeMessage(format!(
                    "make-hash-table: unsupported keyword {other}"
                )));
            }
        }
    }
    Ok(LispExp::HashTable(SharedHashTable::new(test)))
}

fn primitive_gethash<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if !(2..=3).contains(&args.len()) {
        return Err(EvalError::WrongNumberOfArguments {
            expected: if args.len() < 2 { 2 } else { 3 },
            got: args.len(),
        });
    }
    let table = expect_table(&args[1])?;
    charge(ctx, 1)?;
    let table = table.read();
    let found = with_test(table.test(), ctx, |same| table.get(&args[0], same))?;
    Ok(found.unwrap_or_else(|| args.get(2).cloned().unwrap_or_else(LispExp::nil)))
}

fn primitive_puthash<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 3)?;
    let table = expect_table(&args[2])?;
    charge(ctx, 1)?;
    let previous = {
        let mut table = table.write();
        let test = table.test();
        with_test(test, ctx, |same| {
            table.put(args[0].clone(), args[1].clone(), same)
        })?
    };
    // Released after the lock, as every replaced binding is.
    drop(previous);
    Ok(args[1].clone())
}

fn primitive_remhash<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let table = expect_table(&args[1])?;
    charge(ctx, 1)?;
    let removed = {
        let mut table = table.write();
        let test = table.test();
        with_test(test, ctx, |same| table.remove(&args[0], same))?
    };
    drop(removed);
    Ok(LispExp::nil())
}

fn primitive_clrhash<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let removed = expect_table(&args[0])?.write().clear();
    drop(removed);
    Ok(args[0].clone())
}

/// The entries of the table, copied, after paying one unit per entry.
fn charged_entries<T: LispContext>(
    table: &SharedHashTable<T>,
    ctx: &T,
) -> Result<Vec<Entry<T>>, EvalError<T>> {
    let count = table.read().count();
    charge(ctx, count)?;
    Ok(table.read().entries())
}

fn primitive_maphash<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let entries = charged_entries(expect_table(&args[1])?, ctx)?;
    for (key, value) in entries {
        call_callable(&args[0], &[key, value], env.clone(), ctx)?;
    }
    Ok(LispExp::nil())
}

fn primitive_hash_table_count<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let count = expect_table(&args[0])?.read().count();
    Ok(LispExp::number(count as f64))
}

fn primitive_hash_table_p<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::boolean(matches!(args[0], LispExp::HashTable(_))))
}

fn primitive_hash_table_test<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let test = expect_table(&args[0])?.read().test();
    Ok(LispExp::symbol(test.name().to_string()))
}

fn primitive_hash_table_keys<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let entries = charged_entries(expect_table(&args[0])?, ctx)?;
    Ok(LispExp::proper_list(
        entries.into_iter().map(|(key, _)| key).collect(),
    ))
}

fn primitive_hash_table_values<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let entries = charged_entries(expect_table(&args[0])?, ctx)?;
    Ok(LispExp::proper_list(
        entries.into_iter().map(|(_, value)| value).collect(),
    ))
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function(
        "make-hash-table",
        primitive_make_hash_table,
        MAKE_HASH_TABLE_DOC,
    );
    into.function("gethash", primitive_gethash, GETHASH_DOC);
    into.function("puthash", primitive_puthash, PUTHASH_DOC);
    into.function("remhash", primitive_remhash, REMHASH_DOC);
    into.function("clrhash", primitive_clrhash, CLRHASH_DOC);
    into.function("maphash", primitive_maphash, MAPHASH_DOC);
    into.function(
        "hash-table-count",
        primitive_hash_table_count,
        HASH_TABLE_COUNT_DOC,
    );
    into.function("hash-table-p", primitive_hash_table_p, HASH_TABLE_P_DOC);
    into.function(
        "hash-table-test",
        primitive_hash_table_test,
        HASH_TABLE_TEST_DOC,
    );
    into.function(
        "hash-table-keys",
        primitive_hash_table_keys,
        HASH_TABLE_KEYS_DOC,
    );
    into.function(
        "hash-table-values",
        primitive_hash_table_values,
        HASH_TABLE_VALUES_DOC,
    );
}
