//! The boundary with modules written in C.
//!
//! A module is a shared library whose functions become Lisp functions. Risp
//! hands it a table of functions, so a module links against nothing; and what
//! the module holds of a value is a number without meaning to it, good only in
//! the call that gave it, so it never sees how values are made.
//!
//! [`Module`] loads a library, and unloads it. [`install`] gives this to Lisp,
//! for the directories that the host names: without it, no Lisp code can load
//! a module. [`init`] is for a module that is in the process already, because
//! the host is linked with it.
//!
//! Who writes a module has [`HEADER`] to include and [`MANUAL`] to read.
//!
//! The table is declared once, in `table.rs`: the same rows are the struct
//! that C reads, here, and the text of the header, in `build.rs`.
//!
//! All the unsafe code of the library is in this directory and, with the feature
//! `native-kernels`, in `src/kernel/native/runtime.rs`.
//!
//! Design: `doc/architettura-interprete.typ, <moduli-c>`.
use crate::base::documented_call;
use crate::eval::EvalDepthGuard;
use crate::native::{expect_integer, expect_number, expect_string};
use crate::{Env, EvalError, LispContext, LispExp, arity_between, call_callable};
use loaded::{Data, Hold, Loaded};
use std::any::TypeId;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

mod library;
mod loaded;
mod loader;

pub use loader::{Module, install};

/// The text of `risp_module.h`, which a module written in C includes: for a
/// host to give to the authors of modules. It belongs to this version of Risp.
pub const HEADER: &str = include_str!(concat!(env!("OUT_DIR"), "/risp_module.h"));

/// The manual page on modules, in plain text: how to write one, with examples,
/// and how a program lets Lisp load them. It belongs to this version of Risp.
pub const MANUAL: &str = include_str!("../../man/risp-modules.txt");

/// The name of the function that a module exports, to look up in its library.
pub const INIT_SYMBOL: &CStr = c"risp_module_init";

/// The type of the function that a module exports as [`INIT_SYMBOL`].
///
/// It returns the size of the table that the module was built for.
pub type Init = unsafe extern "C" fn(*mut CEnv) -> usize;

/// What C knows as `risp_env`: where a module finds the table.
///
/// It says nothing of the call it was given in, which risp knows by itself. A
/// module that keeps it reaches the call that is running on the same thread,
/// and where none is, nothing.
#[repr(C)]
pub struct CEnv {
    api: &'static Api,
}

/// `risp_value`: a value of the call that gave it, or nil when null.
#[repr(transparent)]
#[derive(Clone, Copy)]
struct Value(*const c_void);

const NIL: Value = Value(std::ptr::null());

/// `risp_function`: a function of a module.
type Function = unsafe extern "C" fn(*mut CEnv, usize, *const Value, *mut c_void) -> Value;

/// `risp_finalizer`: what frees the data of a function.
type Finalizer = unsafe extern "C" fn(*mut c_void);

/// Makes the rows of the table the struct that a module calls risp with.
macro_rules! api {
    ($(
        $(#[$doc:meta])+
        fn $name:ident($($argument:ident: $type:ty),* $(,)?) -> $answer:ty;
    )+) => {
        #[repr(C)]
        pub(super) struct Api {
            pub(super) size: usize,
            $($name: unsafe extern "C" fn(*mut CEnv, $($type),*) -> $answer,)+
        }

        impl Api {
            pub(super) const fn new<T: LispContext>() -> Self {
                Self { size: size_of::<Self>(), $($name: $name::<T>,)+ }
            }
        }
    };
}

mod table;

use table::{ANY_THREAD, Api};

/// Tells the values of one call from those of every other.
static CALLS: AtomicU32 = AtomicU32::new(1);

/// A C function that is running.
struct Call<'a, T: LispContext> {
    module: &'a Arc<Loaded<T>>,
    env: Arc<Env<T>>,
    ctx: &'a T,
    /// Where this call's `Value`s are counted from. On a 64-bit system no two
    /// calls in 2^32 share one; on a 32-bit system it is always 0, and nothing
    /// tells a value of one call from that of another.
    base: usize,
    values: RefCell<Vec<LispExp<T>>>,
    /// The copies that `get_string` lent. Not boxes: to move a `Box` is to
    /// end the pointers into it, and C holds one.
    texts: RefCell<Vec<Vec<u8>>>,
    /// The error the call will end with. No Lisp runs while one is here.
    exit: RefCell<Option<EvalError<T>>>,
}

impl<T: LispContext> Call<'_, T> {
    /// The `Value` of the value at `position`, counted from 1.
    fn handle(&self, position: usize) -> Value {
        Value(std::ptr::without_provenance(self.base + position))
    }

    /// Keep `value` until the call ends, for C to use.
    fn give(&self, value: LispExp<T>) -> Value {
        let mut values = self.values.borrow_mut();
        values.push(value);
        self.handle(values.len())
    }

    /// The value that C means by `value`.
    fn value(&self, value: Value) -> Result<LispExp<T>, EvalError<T>> {
        if value.0.is_null() {
            return Ok(LispExp::nil());
        }
        // One of another call is counted from another base, and lands far
        // from the values of this one.
        let index = value.0.addr().wrapping_sub(self.base).wrapping_sub(1);
        let found = self.values.borrow().get(index).cloned();
        found.ok_or_else(|| refused("a value was used outside the call that gave it"))
    }
}

/// The error of a module that breaks a rule of the header.
fn refused<T: LispContext>(why: &str) -> EvalError<T> {
    EvalError::RuntimeMessage(format!("C module: {why}"))
}

/// Where a [`Call`] is, and the type of its context.
type Place = (*const (), TypeId);

thread_local! {
    /// The innermost call of this thread. The functions of the table find
    /// their call here, and not where C says, which may have kept a
    /// `risp_env` after its call or taken it to another thread.
    static INNERMOST: Cell<Option<Place>> = const { Cell::new(None) };
}

/// Changes the innermost call of this thread for as long as it lives.
struct Innermost {
    outer: Option<Place>,
}

impl Innermost {
    fn is_now(call: Option<Place>) -> Self {
        let outer = INNERMOST.replace(call);
        Self { outer }
    }
}

impl Drop for Innermost {
    fn drop(&mut self) {
        INNERMOST.set(self.outer);
    }
}

/// Run C as a new call of `module`, with the `Value`s of `args`, and return
/// the value it answers with, or the exit it leaves pending.
fn enter_c<T: LispContext>(
    module: &Arc<Loaded<T>>,
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
    body: impl FnOnce(*mut CEnv, &[Value]) -> Value,
) -> Result<LispExp<T>, EvalError<T>> {
    // A C function that calls itself by its Lisp name never evaluates, so
    // nothing else would see the stack end.
    let _depth = EvalDepthGuard::enter(ctx)?;
    let serial = CALLS.fetch_add(1, Ordering::Relaxed);
    let call = Call {
        module,
        env,
        ctx,
        base: (u64::from(serial) << 32) as usize,
        values: RefCell::new(args.to_vec()),
        texts: RefCell::default(),
        exit: RefCell::new(None),
    };
    let arguments: Vec<Value> = (1..=args.len()).map(|at| call.handle(at)).collect();
    // One for every call, and never freed: C reads the table there, even
    // when it kept the pointer.
    let table: &'static CEnv = const {
        &CEnv {
            api: const { &Api::new::<T>() },
        }
    };
    let answer = {
        let place = ((&raw const call).cast(), TypeId::of::<T>());
        let _innermost = Innermost::is_now(Some(place));
        body(std::ptr::from_ref(table).cast_mut(), &arguments)
    };
    match call.exit.take() {
        Some(exit) => Err(exit),
        None => call.value(answer),
    }
}

/// What every function of the table does: run `body` for the call that is
/// running, at the price of `units` of fuel.
///
/// When that fails, the exit is left pending and the answer is `failed`; with
/// an exit already pending nothing is done, and the answer is `failed` too.
/// So it is when no call is running: on a thread that the module started, and
/// in a finalizer.
fn answer<T: LispContext, R>(
    units: u32,
    failed: R,
    body: impl FnOnce(&Call<'_, T>) -> Result<R, EvalError<T>>,
) -> R {
    // The type is another only if C kept a `risp_env` from an interpreter of
    // one host to a call from an interpreter of another.
    let Some((call, _)) = INNERMOST
        .get()
        .filter(|(_, context)| *context == TypeId::of::<T>())
    else {
        return failed;
    };
    // SAFETY: `enter_c` leaves there a `Call` of this type, which is only ever
    // shared, until its C function returns: and this runs before that.
    let call = unsafe { &*call.cast::<Call<'_, T>>() };
    if call.exit.borrow().is_some() {
        return failed;
    }
    // A panic that unwound into C would abort the process.
    let result = catch_unwind(AssertUnwindSafe(|| {
        call.ctx.consume_fuel(units)?;
        body(call)
    }));
    let exit = match result {
        Ok(Ok(answer)) => return answer,
        Ok(Err(error)) => error,
        Err(_) => refused("risp panicked while a module was calling it"),
    };
    *call.exit.borrow_mut() = Some(exit);
    failed
}

/// Pay for the copy of `bytes` of text, which lasts as long as the call: a
/// unit of fuel buys sixteen, about what as much evaluation costs in time.
fn charge_text<T: LispContext>(call: &Call<'_, T>, bytes: usize) -> Result<(), EvalError<T>> {
    crate::native::charge(call.ctx, bytes / 16)
}

/// The text of a C string.
///
/// # Safety
///
/// `text` must be NULL or a NUL-terminated string that outlives `'a`.
unsafe fn c_text<'a, T: LispContext>(text: *const c_char) -> Result<&'a str, EvalError<T>> {
    if text.is_null() {
        return Err(refused("NULL was given for a text"));
    }
    // SAFETY: not NULL, and the rest is the caller's to grant.
    let text = unsafe { CStr::from_ptr(text) };
    text.to_str().map_err(|_| refused("a text is not UTF-8"))
}

extern "C" fn make_integer<T: LispContext>(_env: *mut CEnv, value: i64) -> Value {
    let body = |call: &Call<'_, T>| {
        let number = value as f64;
        // Compared as i128, where a double rounded up to 2^63 fits as well.
        if number as i128 != i128::from(value) {
            return Err(refused(&format!("a number cannot hold {value} exactly")));
        }
        Ok(call.give(LispExp::number(number)))
    };
    answer(1, NIL, body)
}

extern "C" fn get_integer<T: LispContext>(_env: *mut CEnv, value: Value) -> i64 {
    let body = |call: &Call<'_, T>| {
        let number = expect_integer(&call.value(value)?)?;
        // 2^63, the first integer past an i64.
        const END: f64 = 9_223_372_036_854_775_808.0;
        if !(-END..END).contains(&number) {
            return Err(refused(&format!("int64_t cannot hold {number}")));
        }
        Ok(number as i64)
    };
    answer(1, 0, body)
}

extern "C" fn make_float<T: LispContext>(_env: *mut CEnv, value: f64) -> Value {
    let body = |call: &Call<'_, T>| Ok(call.give(LispExp::number(value)));
    answer(1, NIL, body)
}

extern "C" fn get_float<T: LispContext>(_env: *mut CEnv, value: Value) -> f64 {
    let body = |call: &Call<'_, T>| expect_number(&call.value(value)?);
    answer(1, 0.0, body)
}

unsafe extern "C" fn make_string<T: LispContext>(
    _env: *mut CEnv,
    text: *const c_char,
    length: usize,
) -> Value {
    let body = |call: &Call<'_, T>| {
        charge_text(call, length)?;
        let bytes = if length == 0 {
            &[]
        } else if text.is_null() {
            return Err(refused("NULL was given for a text"));
        } else {
            // SAFETY: C says that there are LENGTH bytes at TEXT.
            unsafe { std::slice::from_raw_parts(text.cast::<u8>(), length) }
        };
        let text = std::str::from_utf8(bytes).map_err(|_| refused("a text is not UTF-8"))?;
        Ok(call.give(LispExp::string(text.to_owned())))
    };
    answer(1, NIL, body)
}

unsafe extern "C" fn get_string<T: LispContext>(
    _env: *mut CEnv,
    value: Value,
    length: *mut usize,
) -> *const c_char {
    let body = |call: &Call<'_, T>| {
        let value = call.value(value)?;
        let text = expect_string(&value)?;
        charge_text(call, text.len())?;
        if !length.is_null() {
            // SAFETY: C passes a place for a size_t, or NULL.
            unsafe { *length = text.len() };
        } else if text.contains('\0') {
            return Err(refused("a text with a NUL inside needs its length"));
        }
        // C reads a text up to its NUL, which a Rust string does not have.
        let copy: Vec<u8> = text.bytes().chain([0]).collect();
        let start = copy.as_ptr().cast();
        call.texts.borrow_mut().push(copy);
        Ok(start)
    };
    answer(1, std::ptr::null(), body)
}

unsafe extern "C" fn intern<T: LispContext>(_env: *mut CEnv, name: *const c_char) -> Value {
    let body = |call: &Call<'_, T>| {
        // SAFETY: C passes a C string.
        let name = unsafe { c_text(name) }?;
        Ok(call.give(LispExp::symbol(name.to_owned())))
    };
    answer(1, NIL, body)
}

extern "C" fn is_true<T: LispContext>(_env: *mut CEnv, value: Value) -> c_int {
    let body = |call: &Call<'_, T>| Ok(c_int::from(call.value(value)?.is_truthy()));
    answer(1, 0, body)
}

unsafe extern "C" fn make_function<T: LispContext>(
    _env: *mut CEnv,
    min: usize,
    max: usize,
    function: Option<Function>,
    doc: *const c_char,
    pointer: *mut c_void,
    finalizer: Option<Finalizer>,
    flags: u32,
) -> Value {
    // From here on dropping it runs the finalizer, on failure too.
    let data = Data { pointer, finalizer };
    let body = move |call: &Call<'_, T>| {
        let function = function.ok_or_else(|| refused("NULL was given for a function"))?;
        let doc = if doc.is_null() {
            None
        } else {
            // SAFETY: C passes a C string, or NULL.
            Some(unsafe { c_text(doc) }?.to_owned())
        };
        if call.module.is_closed() {
            return Err(refused("a module that is unloaded cannot make a function"));
        }
        let written = match documented_call(doc.as_deref().unwrap_or_default()) {
            "" => "a function".to_owned(),
            call => format!("({call})"),
        };
        let owner = (flags & ANY_THREAD == 0).then(|| std::thread::current().id());
        // The address alone: a pointer would not cross threads.
        let pointer = data.pointer.expose_provenance();
        let native = |hold: Hold<T>| {
            let native = move |args: &[LispExp<T>], env: Arc<Env<T>>, ctx: &T| {
                let Some(_running) = hold.module().enter() else {
                    return Err(refused(&format!("{written} was unloaded")));
                };
                arity_between(args, min, max)?;
                if owner.is_some_and(|owner| owner != std::thread::current().id()) {
                    return Err(refused(&format!(
                        "{written} runs only on the thread that loaded it"
                    )));
                }
                enter_c(hold.module(), args, env, ctx, |env, arguments| {
                    let pointer = std::ptr::with_exposed_provenance_mut(pointer);
                    // SAFETY: a function of a library that stays loaded while
                    // `_running` lives, called as the header declares it.
                    unsafe { function(env, arguments.len(), arguments.as_ptr(), pointer) }
                })
            };
            LispExp::native(native, doc.map(Cow::Owned))
        };
        Ok(call.give(call.module.adopt(data, native)))
    };
    answer(1, NIL, body)
}

unsafe extern "C" fn funcall<T: LispContext>(
    _env: *mut CEnv,
    function: Value,
    count: usize,
    arguments: *const Value,
) -> Value {
    let body = |call: &Call<'_, T>| {
        let function = call.value(function)?;
        let arguments = if count == 0 {
            &[]
        } else if arguments.is_null() {
            return Err(refused("NULL was given for the arguments"));
        } else {
            // SAFETY: C says that there are COUNT values at ARGUMENTS.
            unsafe { std::slice::from_raw_parts(arguments, count) }
        };
        let arguments: Vec<_> = arguments
            .iter()
            .map(|&argument| call.value(argument))
            .collect::<Result<_, _>>()?;
        let value = call_callable(&function, &arguments, call.env.clone(), call.ctx)?;
        Ok(call.give(value))
    };
    answer(1, NIL, body)
}

extern "C" fn charge<T: LispContext>(_env: *mut CEnv, units: u32) -> c_int {
    answer(units, 1, |_: &Call<'_, T>| Ok(0))
}

/// Run the function that a module exports as [`INIT_SYMBOL`], which defines
/// the module's Lisp functions where a `defun` evaluated in `env` would.
///
/// This is for a module that the host is linked with, or whose library it
/// opened by itself: nothing unloads it. [`Module::load`] opens a library.
///
/// The functions run only on the calling thread, unless the module says
/// otherwise of one.
///
/// # Errors
///
/// Returns the exit the module left pending, or a
/// [`EvalError::RuntimeMessage`] when it was built for a newer Risp, whose
/// table has functions that this one lacks, or defines a function with the
/// name of one that `env` has, or of a macro. Nothing is defined then.
///
/// # Safety
///
/// `init` must be that function of a module written with a version of
/// [`HEADER`], and stay in memory for as long as the process lives: the
/// functions it defines, and the data they free, are next to it.
pub unsafe fn init<T: LispContext>(
    init: Init,
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<(), EvalError<T>> {
    let scope = Env::new_child(&env);
    // SAFETY: the caller's to grant.
    unsafe { start("the module", init, &Loaded::new(), &scope, ctx) }?;
    let published = scope.publish(&env);
    published
        .map(drop)
        .map_err(|names| would_replace("the module", &names))
}

/// Run `init`, the first function of `module`, which errors call `name`, with
/// `scope` to define the others in: one of its own, so that they can be taken
/// back.
///
/// # Safety
///
/// As for [`init`], for as long as `module` is not closed.
unsafe fn start<T: LispContext>(
    name: &str,
    init: Init,
    module: &Arc<Loaded<T>>,
    scope: &Arc<Env<T>>,
    ctx: &T,
) -> Result<(), EvalError<T>> {
    let mut built_for = 0;
    enter_c(module, &[], scope.clone(), ctx, |env, _| {
        // SAFETY: the caller vouches for `init`.
        built_for = unsafe { init(env) };
        NIL
    })?;
    if built_for > size_of::<Api>() {
        let why = format!("{name} was built for a newer version of risp");
        return Err(refused(&why));
    }
    Ok(())
}

/// The error of the module `name`, which has functions with the names of others.
fn would_replace<T: LispContext>(name: &str, others: &[String]) -> EvalError<T> {
    refused(&format!("{name} would replace {}", others.join(", ")))
}
