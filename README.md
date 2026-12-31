# risp

An embeddable Lisp interpreter written in Rust, with lexical closures,
native primitives, cooperative fibers and optional execution metering. It
is the interpreter of the rsedit editor. It has no dependencies, unless the
feature `native-kernels` or `mimalloc` is on.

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

## From C

A module is a shared library whose functions become Lisp functions. It is
built with `include/risp_module.h` alone: there is no library to link against.

```c
#include "risp_module.h"

static risp_value add(risp_env *env, size_t count,
                      const risp_value *arguments, void *data)
{
    int64_t a = risp_get_integer(env, arguments[0]);
    int64_t b = risp_get_integer(env, arguments[1]);
    return risp_make_integer(env, a + b);
}

RISP_MODULE(env)
{
    risp_define(env, "my-add", 2, 2, add, "(my-add A B): Return A plus B.");
}
```

```
cc -shared -fPIC -I include my-add.c -o my-add.so
```

Lisp can load modules only if the host says so, and from the directories that
it names:

```rust
// SAFETY: only the installer of this program writes in that directory.
unsafe { risp::module::install(&env, |_, _| vec!["/usr/lib/this-host/modules".into()]) };
```

```lisp
(module-load "my-add")    ; => t
(my-add 40 2)             ; => 42
(module-unload "my-add")  ; => t
```

`module-unload` frees what the module had and closes its library, which can
then be compiled again and loaded without leaving the program.
`risp::module::Module` does the same from Rust.

`man/risp-modules.txt` is the manual, with more examples. It says what Risp
guards against, and what it cannot: a module is native code, with the rights
of the program that loads it.

## Kernels

A kernel is a function that declares the types of its parameters and of its
result. It is called as any other.

```lisp
(defkernel norm ((v vector)) number
  "(norm V): Return the length of V, a vector of numbers."
  (let ((sum 0))
    (dotimes (i (length v) (sqrt sum))
      (setq sum (+ sum (* (aref v i) (aref v i)))))))
```

With the feature `native-kernels`, the first call compiles it to machine code,
and its loops run hundreds of times faster. The results are those of the
interpreter to the last bit, and so are the errors: a kernel that cannot be
compiled is interpreted, and `(kernel-status 'norm)` says why.
`man/risp-base-index.txt` lists what a kernel can use.

The machine code lasts as long as the process, unless the host keeps it: Risp
gives it to `LispContext::save_kernel`, and asks `load_kernel` for it before it
compiles a kernel. The Lisp variable `kernel-compilation` can be `nil`, to
interpret the kernels, or `jit`, to compile them without the host.

The feature brings in [Cranelift](https://cranelift.dev), and about 5 MB of
program. Without it kernels are interpreted.

## Speed

Risp *prepares* a closure that has a loop before its first call, and any other
after a couple of calls: it resolves, once, what each name in it stands for, and
calls run several times faster. A loop that is in no function is prepared before
it starts. Nothing has to be declared, and nothing else changes: values, errors,
call frames and fuel are those of the interpreter, which still evaluates
whatever a prepared closure has that is out of the ordinary. A function that is
redefined is noticed at once. A host can turn this off with
`LispContext::prepares_closures`. A numeric loop that has to be faster still can
be a [kernel](#kernels).

To fill a vector, use `(aset v i x)`: it writes into the vector of the variable
`v`, while `(setq v (vector-set v i x))` copies it at every turn.

Lists are many small pieces of memory. With the feature `mimalloc` they come
from [mimalloc](https://github.com/microsoft/mimalloc), and not from the
system's own allocator. On Linux, in a program with more than one thread, making
them takes about a fifth less time, and about a third less with musl; with one
thread and glibc it takes the same. mimalloc becomes the allocator of the whole
program, which has only one: leave the feature off in a program that declares
its own. It is written in C, and the build needs a C compiler.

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
- `man/risp-modules.txt`: how to write a module in C, with examples, and how
  to load and unload it. The same text is `risp::module::MANUAL`.
- `include/risp_module.h`: the interface for modules in C, function by
  function. The same text is `risp::module::HEADER`.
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

With `--features native-kernels` the tests also compare kernels compiled and
interpreted, some of them written by chance. After a change to the compiler,
run many more, which takes about a minute:

```
cargo test --release --features native-kernels --lib -- --ignored written_by_chance
```

The tests of modules, and of the examples in their manual, use the C compiler:
`$CC`, or else `cc` (`clang` on Windows). Without one they are skipped, except
in CI.

`build.rs` writes `risp_module.h` from the table in `src/module/table.rs` and
the text in `src/module/risp_module.h.in`. When risp itself is built, and not
a program that uses it, this updates the copy in `include/` too: after a
change, commit it with the rest.
