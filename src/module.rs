//! The boundary with modules written in C.
//!
//! A module is a shared library whose functions become Lisp functions. The
//! host opens the library and gives its `risp_module_init` to [`init`]. Risp
//! hands the module a table of functions, so a module links against nothing;
//! and what the module holds of a value is a number without meaning to it,
//! good only in the call that gave it, so it never sees how values are made.
//!
//! The table is declared once, by `api!`: the same rows are the struct that C
//! reads and the text of `include/risp_module.h`. After changing them, write
//! that file again with `RISP_WRITE_HEADER=1 cargo test header`; without the
//! variable the same test fails when the file is not what the rows say.
//!
//! This is the only file of the library with unsafe code.
//!
//! Design: `doc/architettura-interprete.typ, <moduli-c>`.
use crate::base::documented_call;
use crate::eval::EvalDepthGuard;
use crate::native::{expect_integer, expect_number, expect_string};
use crate::{Env, EvalError, LispContext, LispExp, arity_between, call_callable};
use std::borrow::Cow;
use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// The text of `risp_module.h`, which a module written in C includes: for a
/// host to give to the authors of modules. It belongs to this version of Risp.
pub const HEADER: &str = include_str!("../include/risp_module.h");

/// The name of the function that a module exports, to look up in its library.
pub const INIT_SYMBOL: &CStr = c"risp_module_init";

/// The type of the function that a module exports as [`INIT_SYMBOL`].
///
/// It returns the size of the table that the module was built for.
pub type Init = unsafe extern "C" fn(*mut CEnv) -> usize;

/// One call of a C function, which C knows as `risp_env`.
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

/// `RISP_ANY_THREAD`, the flag of a function that any thread may call.
pub(crate) const ANY_THREAD: u32 = 1;

/// Declares the table that a module calls risp with: its struct, and for the
/// tests the rows that the header is written from.
macro_rules! api {
    ($(
        $(#[doc = $doc:literal])+
        fn $name:ident($($argument:ident: $type:ty),*) -> $answer:ty;
    )+) => {
        #[repr(C)]
        struct Api {
            size: usize,
            $($name: unsafe extern "C" fn(*mut CEnv, $($type),*) -> $answer,)+
        }

        impl Api {
            const fn new<T: LispContext>() -> Self {
                Self { size: size_of::<Self>(), $($name: $name::<T>,)+ }
            }
        }

        #[cfg(test)]
        pub(crate) const ROWS: &[Row] = &[$(Row {
            doc: &[$($doc),+],
            name: stringify!($name),
            arguments: &[$((stringify!($argument), <$type as CType>::NAME)),*],
            answer: <$answer as CType>::NAME,
        }),+];
    };
}

// A module finds each function by its place: add at the end, and change none
// of those that a release has had.
api! {
    /// Return the integer VALUE. Fails when risp, whose numbers are doubles,
    /// cannot hold it exactly, as can happen past 2^53.
    fn make_integer(value: i64) -> Value;

    /// Return the integer that VALUE is. Fails for a fraction, for an integer
    /// that int64_t cannot hold, and for anything that is not a number.
    fn get_integer(value: Value) -> i64;

    /// Return the number VALUE.
    fn make_float(value: f64) -> Value;

    /// Return the number that VALUE is.
    fn get_float(value: Value) -> f64;

    /// Return a string with a copy of the LENGTH bytes at TEXT. Fails when
    /// they are not UTF-8.
    fn make_string(text: *const c_char, length: usize) -> Value;

    /// Return the text of the string VALUE, in UTF-8 and with a NUL after it,
    /// and store in LENGTH how many bytes come before that NUL. LENGTH may be
    /// NULL, but then a text with a NUL inside fails, since C would take a
    /// part of it for the whole. The text lasts as long as the values.
    fn get_string(value: Value, length: *mut usize) -> *const c_char;

    /// Return the symbol NAME.
    fn intern(name: *const c_char) -> Value;

    /// Return 0 when VALUE is nil, and 1 when it is anything else.
    fn is_true(value: Value) -> c_int;

    /// Return a Lisp function that takes from MIN to MAX arguments, with
    /// RISP_MANY for no limit, and calls FUNCTION with them and with DATA.
    ///
    /// DOC is its documentation, or NULL, and begins with a call of it, as in
    /// "(name ARG &optional OTHER): What it does.": the names of its arguments
    /// are read there. FLAGS is 0 or RISP_ANY_THREAD.
    ///
    /// FINALIZER, unless it is NULL, is called once with DATA, when nothing
    /// can call the function any more, or at once if this fails. It may run on
    /// any thread, and cannot call risp.
    fn make_function(
        min: usize,
        max: usize,
        function: Option<Function>,
        doc: *const c_char,
        data: *mut c_void,
        finalizer: Option<Finalizer>,
        flags: u32
    ) -> Value;

    /// Call FUNCTION, a function or the symbol that names one, with the COUNT
    /// values at ARGUMENTS, and return what it returns.
    fn funcall(function: Value, count: usize, arguments: *const Value) -> Value;

    /// Pay UNITS of fuel for work that calls nothing else of this file, and
    /// return 1 when the C function has to return at once: an exit is pending,
    /// or is from now on, because the fuel is over or the user interrupted it.
    fn charge(units: u32) -> c_int;
}

/// A function of the table, as the header declares it.
#[cfg(test)]
pub(crate) struct Row {
    pub(crate) doc: &'static [&'static str],
    pub(crate) name: &'static str,
    /// The name and the C type of each, after the `risp_env`.
    pub(crate) arguments: &'static [(&'static str, &'static str)],
    pub(crate) answer: &'static str,
}

/// How C spells a type of the table.
#[cfg(test)]
trait CType {
    const NAME: &'static str;
}

#[cfg(test)]
macro_rules! c_types {
    ($($type:ty => $name:literal),+ $(,)?) => {
        $(impl CType for $type {
            const NAME: &'static str = $name;
        })+
    };
}

#[cfg(test)]
c_types! {
    i64 => "int64_t",
    u32 => "uint32_t",
    f64 => "double",
    usize => "size_t",
    c_int => "int",
    *mut usize => "size_t *",
    *const c_char => "const char *",
    *mut c_void => "void *",
    Value => "risp_value",
    *const Value => "const risp_value *",
    Option<Function> => "risp_function",
    Option<Finalizer> => "risp_finalizer",
}

/// Tells the values of one call from those of every other.
static CALLS: AtomicU32 = AtomicU32::new(1);

/// A C function that is running: what its `risp_env` points to.
#[repr(C)]
struct Call<'a, T: LispContext> {
    /// The part that C sees, and so the first.
    c: CEnv,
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

/// Run C with the `risp_env` of a new call and the `Value`s of `args`, and
/// return the value it answers with, or the exit it leaves pending.
fn enter_c<T: LispContext>(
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
        c: CEnv {
            api: const { &Api::new::<T>() },
        },
        env,
        ctx,
        base: (u64::from(serial) << 32) as usize,
        values: RefCell::new(args.to_vec()),
        texts: RefCell::default(),
        exit: RefCell::new(None),
    };
    let arguments: Vec<Value> = (1..=args.len()).map(|at| call.handle(at)).collect();
    let answer = body((&raw const call).cast_mut().cast(), &arguments);
    match call.exit.take() {
        Some(exit) => Err(exit),
        None => call.value(answer),
    }
}

/// What every function of the table does: run `body` for the call that `env`
/// is, at the price of `units` of fuel.
///
/// When that fails, the exit is left pending and the answer is `failed`; with
/// an exit already pending nothing is done, and the answer is `failed` too.
///
/// # Safety
///
/// `env` must come from [`enter_c`] for the same `T`, and its call must not
/// have ended.
unsafe fn answer<T: LispContext, R>(
    env: *mut CEnv,
    units: u32,
    failed: R,
    body: impl FnOnce(&Call<'_, T>) -> Result<R, EvalError<T>>,
) -> R {
    // SAFETY: the pointer is to a whole `Call`, which is only ever shared.
    let call = unsafe { &*env.cast::<Call<'_, T>>() };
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

unsafe extern "C" fn make_integer<T: LispContext>(env: *mut CEnv, value: i64) -> Value {
    let body = |call: &Call<'_, T>| {
        let number = value as f64;
        // Compared as i128, where a double rounded up to 2^63 fits as well.
        if number as i128 != i128::from(value) {
            return Err(refused(&format!("a number cannot hold {value} exactly")));
        }
        Ok(call.give(LispExp::number(number)))
    };
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, 1, NIL, body) }
}

unsafe extern "C" fn get_integer<T: LispContext>(env: *mut CEnv, value: Value) -> i64 {
    let body = |call: &Call<'_, T>| {
        let number = expect_integer(&call.value(value)?)?;
        // 2^63, the first integer past an i64.
        const END: f64 = 9_223_372_036_854_775_808.0;
        if !(-END..END).contains(&number) {
            return Err(refused(&format!("int64_t cannot hold {number}")));
        }
        Ok(number as i64)
    };
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, 1, 0, body) }
}

unsafe extern "C" fn make_float<T: LispContext>(env: *mut CEnv, value: f64) -> Value {
    let body = |call: &Call<'_, T>| Ok(call.give(LispExp::number(value)));
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, 1, NIL, body) }
}

unsafe extern "C" fn get_float<T: LispContext>(env: *mut CEnv, value: Value) -> f64 {
    let body = |call: &Call<'_, T>| expect_number(&call.value(value)?);
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, 1, 0.0, body) }
}

unsafe extern "C" fn make_string<T: LispContext>(
    env: *mut CEnv,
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
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, 1, NIL, body) }
}

unsafe extern "C" fn get_string<T: LispContext>(
    env: *mut CEnv,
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
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, 1, std::ptr::null(), body) }
}

unsafe extern "C" fn intern<T: LispContext>(env: *mut CEnv, name: *const c_char) -> Value {
    let body = |call: &Call<'_, T>| {
        // SAFETY: C passes a C string.
        let name = unsafe { c_text(name) }?;
        Ok(call.give(LispExp::symbol(name.to_owned())))
    };
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, 1, NIL, body) }
}

unsafe extern "C" fn is_true<T: LispContext>(env: *mut CEnv, value: Value) -> c_int {
    let body = |call: &Call<'_, T>| Ok(c_int::from(call.value(value)?.is_truthy()));
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, 1, 0, body) }
}

/// What a module gave with a function, freed when the function is.
struct Data {
    pointer: *mut c_void,
    finalizer: Option<Finalizer>,
}

// SAFETY: risp only carries the pointer. The function that reads it runs on
// the thread that made it, unless the module said that any thread will do.
unsafe impl Send for Data {}
// SAFETY: as above.
unsafe impl Sync for Data {}

impl Drop for Data {
    fn drop(&mut self) {
        if let Some(finalizer) = self.finalizer {
            // SAFETY: the module gave the two together, and this runs once.
            unsafe { finalizer(self.pointer) };
        }
    }
}

unsafe extern "C" fn make_function<T: LispContext>(
    env: *mut CEnv,
    min: usize,
    max: usize,
    function: Option<Function>,
    doc: *const c_char,
    data: *mut c_void,
    finalizer: Option<Finalizer>,
    flags: u32,
) -> Value {
    // From here on dropping it runs the finalizer, on failure too.
    let data = Data {
        pointer: data,
        finalizer,
    };
    let body = move |call: &Call<'_, T>| {
        let function = function.ok_or_else(|| refused("NULL was given for a function"))?;
        let doc = if doc.is_null() {
            None
        } else {
            // SAFETY: C passes a C string, or NULL.
            Some(unsafe { c_text(doc) }?.to_owned())
        };
        let written = documented_call(doc.as_deref().unwrap_or_default()).to_owned();
        let owner = (flags & ANY_THREAD == 0).then(|| std::thread::current().id());
        let native = move |args: &[LispExp<T>], env: Arc<Env<T>>, ctx: &T| {
            arity_between(args, min, max)?;
            if owner.is_some_and(|owner| owner != std::thread::current().id()) {
                return Err(refused(&format!(
                    "({written}) runs only on the thread that loaded it"
                )));
            }
            // The whole of it, which may cross threads, and not its pointer.
            let data = &data;
            enter_c(args, env, ctx, |env, arguments| {
                // SAFETY: a function of a library that stays loaded, called as
                // the header declares it.
                unsafe { function(env, arguments.len(), arguments.as_ptr(), data.pointer) }
            })
        };
        Ok(call.give(LispExp::native(native, doc.map(Cow::Owned))))
    };
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, 1, NIL, body) }
}

unsafe extern "C" fn funcall<T: LispContext>(
    env: *mut CEnv,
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
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, 1, NIL, body) }
}

unsafe extern "C" fn charge<T: LispContext>(env: *mut CEnv, units: u32) -> c_int {
    // SAFETY: C passes the `risp_env` of its call.
    unsafe { answer(env, units, 1, |_: &Call<'_, T>| Ok(0)) }
}

/// Run the function that a module exports as [`INIT_SYMBOL`], which defines
/// the module's Lisp functions where a `defun` evaluated in `env` would.
///
/// The functions run only on the calling thread, unless the module says
/// otherwise of one.
///
/// # Errors
///
/// Returns the exit the module left pending, or a
/// [`EvalError::RuntimeMessage`] when it was built for a newer Risp, whose
/// table has functions that this one lacks; nothing is defined in that case.
///
/// # Safety
///
/// `init` must be that function of a library written with a version of
/// [`HEADER`], and the library must stay loaded for as long as the process
/// lives: the functions it defines, and the data they free, are in it.
pub unsafe fn init<T: LispContext>(
    init: Init,
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<(), EvalError<T>> {
    let mut built_for = 0;
    enter_c(&[], env, ctx, |env, _| {
        // SAFETY: the caller vouches for `init`, and `env` is a new call's.
        built_for = unsafe { init(env) };
        NIL
    })?;
    if built_for > size_of::<Api>() {
        return Err(refused("it was built for a newer version of risp"));
    }
    Ok(())
}
