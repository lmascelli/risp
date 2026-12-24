//! The functions that risp gives a module, one row for each.
//!
//! The rows are read twice. In the library, the `api!` of `module/mod.rs`
//! makes them the struct that C calls risp through. In `build.rs`, another
//! `api!` makes them the text of `risp_module.h`: the names, the types and
//! the documentation that C reads are the ones the compiler has checked here.
//!
//! A module finds each function by its place: add at the end, and change none
//! of those that a release has had.
use super::*;

/// `RISP_ANY_THREAD`, the flag of a function that any thread may call.
pub(super) const ANY_THREAD: u32 = 1;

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
    /// FINALIZER, unless it is NULL, is called once with DATA: when nothing
    /// can call the function any more, when the module is unloaded, or at once
    /// if this fails. It may run on any thread, and cannot call risp.
    fn make_function(
        min: usize,
        max: usize,
        function: Option<Function>,
        doc: *const c_char,
        data: *mut c_void,
        finalizer: Option<Finalizer>,
        flags: u32,
    ) -> Value;

    /// Call FUNCTION, a function or the symbol that names one, with the COUNT
    /// values at ARGUMENTS, and return what it returns.
    fn funcall(function: Value, count: usize, arguments: *const Value) -> Value;

    /// Pay UNITS of fuel for work that calls nothing else of this file, and
    /// return 1 when the C function has to return at once: an exit is pending,
    /// or is from now on, because the fuel is over or the user interrupted it.
    fn charge(units: u32) -> c_int;
}
