# risp

An embeddable Lisp interpreter written in Rust, with lexical closures,
native primitives, cooperative fibers and optional execution metering. It
has no dependencies, and it is the interpreter of the rsedit editor.

## From Rust

```rust
use risp::{Env, LispContext, LispExp, Parser, eval, setup_base_env};

#[derive(Clone, Debug, PartialEq)]
struct Host;
impl LispContext for Host {}

let env = Env::new_root();
setup_base_env(env.clone());
let form = Parser::new("(+ 20 22)").next::<Host>().unwrap();
assert_eq!(eval(&form, env, &Host).unwrap(), LispExp::number(42.0));
```

`LispContext` is where the host plugs in: fuel, diagnostics, the start of a
spawned thread. The crate documentation (`cargo doc --open`) covers native
functions and what `risp::native` offers to write them, `call_callable` for
callbacks, and fuel metering with `FuelMeter`.

## Limits today

- Numbers are `f64`; there is no separate integer type.
- Non-tail recursion is bounded by the native stack it uses, by default
  512 KiB in a release build and 1.5 MiB in a debug build, whose frames are
  about 20 times larger: about 280 and 35 levels of a function that adds
  one to its own call, fewer when each level also goes through `funcall`,
  `condition-case` or a callback such as `mapcar`'s. Deeper calls fail
  with `EvalDepthExceeded`; tail calls do not count. With the default,
  evaluate on a thread with at least 1 MiB of stack (2 MiB in a debug
  build). A host on a larger stack can raise the budget with
  `LispContext::eval_stack_budget`: 6 MiB on the 8 MiB main thread of
  Linux or macOS gives about 3,400 levels in release and 150 in debug.
- Fuel bounds the steps of an evaluation, not its wall-clock time.
- Values are reference counted: cycles between environments, closures,
  fibers and atoms are not collected (RISP-25), and interned symbols are
  never freed (RISP-33).
- `spawn` starts a detached thread: nothing joins it or reads its result
  (RISP-28).

## Documentation

- `man/risp-base-index.txt`: every base function, macro and special form,
  and the behavior that differs from Emacs Lisp. The same text is
  `risp::BASE_FUNCTION_INDEX`.
- `doc/architettura-interprete.typ` (Italian): how the interpreter works.
  Some sections still describe older code; RISP-22 in `doc/todo.txt` lists
  them.
- `PERFORMANCE.md` and `doc/performance.md`: how to run the performance
  suites, and how to compare two commits with them.
- `doc/todo.txt` (Italian): open problems and their state.

## Tests

```
cargo test
```

The performance suites are ignored by default; `PERFORMANCE.md` gives the
commands.
