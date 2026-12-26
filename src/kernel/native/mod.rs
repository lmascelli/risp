//! The machine code of the kernels.
//!
//! It is only a faster way to the same answer. A kernel has no effects, so a
//! call that its code cannot answer has done nothing: [`call`] says `None`, and
//! the interpreter evaluates the body from the start, up to the value, or the
//! error, that there would be without any of this.
//!
//! The code is made the first time that a kernel is called, together with that
//! of all the kernels that it reaches, which is a [`Unit`]:
//!
//! - `expand.rs` finds those kernels, and expands the macros in their bodies;
//! - `lower.rs` checks the types, and translates the bodies with Cranelift;
//! - `runtime.rs` loads the code, calls it and has what it needs to run. It is
//!   the only one of these files with unsafe code;
//! - `file.rs` turns the code into bytes that the host keeps, and that spare
//!   the next run of the program the translation.
//!
//! Design: `doc/architettura-interprete.typ, <kernel>`.
use super::Signature;
use crate::base::resolve_function;
use crate::environment::Name;
use crate::lispexp::intern;
use crate::{Env, EvalError, Lambda, LispContext, LispExp, call_callable};
use expand::{Expansion, expand};
use lower::Source;
use runtime::{Code, Outcome};
use std::cell::Cell;
use std::fmt;
use std::sync::{Arc, LazyLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak};

mod expand;
mod file;
mod lower;
mod runtime;

/// The stack of the thread that compiles. The caller may not have much left,
/// and the translation of a form is inside that of the one around it.
const COMPILER_STACK: usize = 16 * 1024 * 1024;

thread_local! {
    /// Whether this thread is in a call for which there was not enough stack.
    static INTERPRETING: Cell<bool> = const { Cell::new(false) };
}

/// What `defkernel` adds to the closure it makes.
pub(crate) struct Kernel<T: LispContext> {
    name: Name,
    signature: Signature,
    state: RwLock<State<T>>,
}

enum State<T: LispContext> {
    /// It was never called, or never with an end.
    Pending,
    /// A thread is compiling it. The others interpret in the meantime, and so
    /// does this one, if a macro in the body calls the kernel.
    Busy,
    Done(Arc<Unit<T>>),
}

/// What compiling a kernel came to.
struct Unit<T: LispContext> {
    /// Its closure. A host can make another one out of it, with the same
    /// [`Kernel`] and another body.
    root: Weak<Lambda<T>>,
    uses: Vec<Use<T>>,
    /// The code, or why there is none.
    code: Result<Code, String>,
    /// Whether the host had it.
    loaded: bool,
}

/// A name at the head of a form of the unit, on which its code depends.
///
/// The references are weak, or a kernel that calls itself would live for ever.
struct Use<T: LispContext> {
    name: Name,
    /// The scope of the kernel that has the form.
    env: Weak<Env<T>>,
    /// The macro or the kernel that it was; `None` if it was neither.
    was: Option<Weak<Lambda<T>>>,
}

impl<T: LispContext> Use<T> {
    fn holds(&self) -> bool {
        let Some(env) = self.env.upgrade() else {
            return false;
        };
        let is = called(&self.name, &env);
        is.as_ref().map(Arc::as_ptr) == self.was.as_ref().map(Weak::as_ptr)
    }
}

impl<T: LispContext> Unit<T> {
    /// Whether the code is that of LAMBDA, as it would be compiled now.
    fn is_for(&self, lambda: &Arc<Lambda<T>>) -> bool {
        self.root.as_ptr() == Arc::as_ptr(lambda) && self.uses.iter().all(Use::holds)
    }
}

/// The macro, or the kernel, that a form with NAME at its head calls in ENV.
fn called<T: LispContext>(name: &Name, env: &Env<T>) -> Option<Arc<Lambda<T>>> {
    match env.macro_binding(name) {
        Some(LispExp::Lambda(expander)) => Some(expander),
        _ => kernel_named(name, env),
    }
}

/// The kernel that the function NAME of ENV is.
fn kernel_named<T: LispContext>(name: &Name, env: &Env<T>) -> Option<Arc<Lambda<T>>> {
    match resolve_function(name, env) {
        Ok(LispExp::Lambda(lambda)) if lambda.kernel.is_some() => Some(lambda),
        _ => None,
    }
}

/// The value of `kernel-compilation`. It is a setting of the whole program, so
/// only the global one counts.
fn mode<T: LispContext>(env: &Env<T>) -> Option<LispExp<T>> {
    static MODE: LazyLock<Name> = LazyLock::new(|| intern("kernel-compilation".into()));
    env.root_variable(&MODE)
}

/// Whether to run machine code.
fn is_on<T: LispContext>(env: &Env<T>) -> bool {
    mode(env).is_none_or(|mode| !mode.is_nil())
}

/// Whether the host keeps what is compiled, and is asked for it before.
fn is_saved<T: LispContext>(env: &Env<T>) -> bool {
    !matches!(mode(env), Some(LispExp::Symbol(mode)) if mode.as_str() == "jit")
}

/// Call with ARGS the kernel that LAMBDA is, as machine code. `None` is for
/// the interpreter to do.
pub(crate) fn call<T: LispContext>(
    kernel: &Kernel<T>,
    lambda: &Arc<Lambda<T>>,
    args: &[LispExp<T>],
    ctx: &T,
) -> Option<Result<LispExp<T>, EvalError<T>>> {
    if INTERPRETING.get() || !is_on(&lambda.env) {
        return None;
    }
    // Held until the code returns: another thread can put a new one there.
    let unit = kernel.unit(lambda, ctx)?;
    match unit.code.as_ref().ok()?.call(args, ctx) {
        Outcome::Done(result) => Some(result),
        Outcome::NotRun => None,
        Outcome::NoStack => Some(interpret(lambda, args, ctx)),
    }
}

/// Interpret the call of LAMBDA with ARGS, and with it those of the kernels
/// inside. Of two that call each other last, which the interpreter can do for
/// ever, each would go down to the end of the stack again at every call.
fn interpret<T: LispContext>(
    lambda: &Arc<Lambda<T>>,
    args: &[LispExp<T>],
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            INTERPRETING.set(false);
        }
    }
    INTERPRETING.set(true);
    let _end = End;
    let function = LispExp::Lambda(lambda.clone());
    call_callable(&function, args, lambda.env.clone(), ctx)
}

/// The elements of `kernel-status`, if LAMBDA is a kernel.
pub(super) fn status<T: LispContext>(lambda: &Arc<Lambda<T>>) -> Option<Vec<LispExp<T>>> {
    let kernel = lambda.kernel.as_ref()?;
    let symbol = |name: &str| LispExp::symbol(name.into());
    if !is_on(&lambda.env) {
        return Some(vec![symbol("interpreted")]);
    }
    let unit = match &*kernel.read() {
        State::Done(unit) => Some(unit.clone()),
        State::Pending | State::Busy => None,
    };
    let Some(unit) = unit.filter(|unit| unit.is_for(lambda)) else {
        return Some(vec![symbol("pending")]);
    };
    Some(match &unit.code {
        Ok(_) if unit.loaded => vec![symbol("loaded")],
        Ok(_) => vec![symbol("compiled")],
        Err(why) => vec![symbol("refused"), LispExp::string(why.clone())],
    })
}

impl<T: LispContext> Kernel<T> {
    pub(super) fn new(name: Name, signature: Signature) -> Self {
        Self {
            name,
            signature,
            state: RwLock::new(State::Pending),
        }
    }

    // A state is written whole, so a panic with the lock leaves a good one.

    fn read(&self) -> RwLockReadGuard<'_, State<T>> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, State<T>> {
        self.state.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// What compiling the kernel comes to, which is done now if it was not, or
    /// if something has changed. `None`: it is not known yet.
    ///
    /// No lock is held while a macro is expanded, or the code is made.
    fn unit(&self, lambda: &Arc<Lambda<T>>, ctx: &T) -> Option<Arc<Unit<T>>> {
        let seen = match &*self.read() {
            State::Done(unit) => Some(unit.clone()),
            State::Pending => None,
            State::Busy => return None,
        };
        if seen.as_ref().is_some_and(|unit| unit.is_for(lambda)) {
            return seen;
        }
        let mut work = self.begin(seen.as_ref())?;
        work.unit = compile(self, lambda, ctx).map(Arc::new);
        work.unit.clone()
    }

    /// Take the compilation on, unless someone did since the state was SEEN.
    fn begin(&self, seen: Option<&Arc<Unit<T>>>) -> Option<Work<'_, T>> {
        let mut state = self.write();
        let unchanged = match (&*state, seen) {
            (State::Pending, None) => true,
            (State::Done(unit), Some(seen)) => Arc::ptr_eq(unit, seen),
            _ => false,
        };
        unchanged.then(|| {
            *state = State::Busy;
            Work {
                kernel: self,
                unit: None,
            }
        })
    }
}

/// A compilation in progress. However it ends, the kernel is no longer busy.
struct Work<'k, T: LispContext> {
    kernel: &'k Kernel<T>,
    unit: Option<Arc<Unit<T>>>,
}

impl<T: LispContext> Drop for Work<'_, T> {
    fn drop(&mut self) {
        *self.kernel.write() = match self.unit.take() {
            Some(unit) => State::Done(unit),
            None => State::Pending,
        };
    }
}

/// Compile KERNEL, that of LAMBDA. `None`: it cannot be known now if that can
/// be done.
fn compile<T: LispContext>(
    kernel: &Kernel<T>,
    lambda: &Arc<Lambda<T>>,
    ctx: &T,
) -> Option<Unit<T>> {
    let Expansion { sources, uses } = expand(lambda, ctx)?;
    let made = sources.and_then(|unit| make_code(&unit, &lambda.env, ctx));
    if let Err(why) = &made {
        let name = &kernel.name;
        ctx.log_diagnostic(&format!(
            "[WARNING] The kernel `{name}' is interpreted: {why}"
        ));
    }
    let loaded = matches!(made, Ok((_, true)));
    Some(Unit {
        root: Arc::downgrade(lambda),
        uses,
        code: made.map(|(code, _)| code),
        loaded,
    })
}

/// The code of UNIT, for a kernel of ENV, and whether the host had it.
fn make_code<T: LispContext>(
    unit: &[Source<T>],
    env: &Env<T>,
    ctx: &T,
) -> Result<(Code, bool), String> {
    let isa = lower::isa()?;
    let load = |parts: &[_]| Code::load(isa, parts, unit[0].signature.clone());
    let compile = || with_stack(|| lower::compile(&**isa, unit));

    let identity = is_saved(env)
        .then(|| file::identity(&**isa, unit))
        .flatten();
    let Some(identity) = identity else {
        return Ok((load(&compile()?)?, false));
    };
    let key = file::key(&identity);
    let saved = ctx.load_kernel(env.root(), &key);
    if let Some(parts) = saved.and_then(|bytes| file::read(&bytes, &identity)) {
        return Ok((load(&parts)?, true));
    }
    let parts = compile()?;
    let code = load(&parts)?;
    ctx.save_kernel(env.root(), &key, &file::write(&identity, &parts));
    Ok((code, false))
}

/// What WORK answers on a thread with a stack of its own.
fn with_stack<R: Send>(work: impl FnOnce() -> Result<R, String> + Send) -> Result<R, String> {
    std::thread::scope(|scope| {
        let builder = std::thread::Builder::new().stack_size(COMPILER_STACK);
        match builder.spawn_scoped(scope, work) {
            Ok(thread) => thread
                .join()
                .unwrap_or_else(|_| Err("the compiler panicked".into())),
            Err(error) => Err(format!("the compiler has no thread: {error}")),
        }
    })
}

impl<T: LispContext> fmt::Debug for Kernel<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#<kernel {}>", self.name)
    }
}

/// Two kernels are the same only if they are one, as closures are.
impl<T: LispContext> PartialEq for Kernel<T> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
