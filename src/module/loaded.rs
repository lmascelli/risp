//! What a module and its functions share: whether it is still there, how many
//! calls are running in it, and what its functions keep in it.
//!
//! The functions that a module makes are Lisp values, which last as long as
//! something holds them: longer than the module, perhaps, which can be
//! unloaded. Nothing may enter a library that is gone, so whatever is about
//! to run C goes through [`Loaded::enter`], a finalizer too; and
//! [`Loaded::close`] succeeds only when nobody is inside.
use super::{Finalizer, Innermost};
use crate::{LispContext, LispExp, LispNative};
use std::collections::{BTreeMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

/// In the place of the number of calls: there will be no other.
const CLOSED: usize = usize::MAX;

/// A module, for as long as one of its functions exists.
pub(super) struct Loaded<T: LispContext> {
    /// How many calls are running in the library, or [`CLOSED`].
    running: AtomicUsize,
    /// The functions it made and that still exist, in the order of making.
    made: Mutex<BTreeMap<u64, Made<T>>>,
}

/// A function that a module made.
struct Made<T: LispContext> {
    function: Weak<LispNative<T>>,
    /// Freed with this, and so once: by the function when nothing holds it any
    /// more, or by the unloading of the module.
    _data: Data,
}

/// A call that is running in a module.
pub(super) struct Running<'a>(&'a AtomicUsize);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// What a function has of its module: its data is freed with it.
pub(super) struct Hold<T: LispContext> {
    module: Arc<Loaded<T>>,
    key: u64,
}

impl<T: LispContext> Hold<T> {
    pub(super) fn module(&self) -> &Arc<Loaded<T>> {
        &self.module
    }
}

impl<T: LispContext> Drop for Hold<T> {
    fn drop(&mut self) {
        // Who closed the module frees the data of all its functions: this one
        // may be dropped by another thread in the meantime.
        if let Some(_running) = self.module.enter() {
            let made = self.module.made().remove(&self.key);
            drop(made);
        }
    }
}

impl<T: LispContext> Loaded<T> {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            running: AtomicUsize::new(0),
            made: Mutex::default(),
        })
    }

    /// Count a call into the library, which stays there until the answer is
    /// dropped; or `None` when the module is closed.
    pub(super) fn enter(&self) -> Option<Running<'_>> {
        let one_more = |calls| (calls != CLOSED).then(|| calls + 1);
        self.running
            .try_update(Ordering::Acquire, Ordering::Relaxed, one_more)
            .ok()?;
        Some(Running(&self.running))
    }

    /// Let no other call in, for good. Fails, and changes nothing, while one is
    /// running, and says so: to wait for it could be to wait for the caller.
    pub(super) fn close(&self) -> Result<(), &'static str> {
        self.running
            .compare_exchange(0, CLOSED, Ordering::Acquire, Ordering::Relaxed)
            .map(drop)
            .map_err(|calls| match calls {
                CLOSED => "is unloaded already",
                _ => "is not unloaded while one of its functions is running",
            })
    }

    pub(super) fn is_closed(&self) -> bool {
        self.running.load(Ordering::Relaxed) == CLOSED
    }

    fn made(&self) -> MutexGuard<'_, BTreeMap<u64, Made<T>>> {
        self.made.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The Lisp function that `function` returns, which owns the hold it is
    /// given, with `data` to free after it.
    pub(super) fn adopt(
        self: &Arc<Self>,
        data: Data,
        function: impl FnOnce(Hold<T>) -> LispExp<T>,
    ) -> LispExp<T> {
        let mut made = self.made();
        let key = made.last_key_value().map_or(0, |(last, _)| last + 1);
        let function = function(Hold {
            module: self.clone(),
            key,
        });
        if let LispExp::Native { callback, .. } = &function {
            let function = Arc::downgrade(callback);
            let _data = data;
            made.insert(key, Made { function, _data });
        }
        function
    }

    /// What tells the functions of this module from any other value.
    pub(super) fn functions(&self) -> impl Fn(&LispExp<T>) -> bool + use<T> {
        let address = |function: *const LispNative<T>| function.cast::<()>().addr();
        let made = self.made();
        let own: HashSet<usize> = made
            .values()
            .map(|made| address(made.function.as_ptr()))
            .collect();
        move |value| match value {
            LispExp::Native { callback, .. } => own.contains(&address(Arc::as_ptr(callback))),
            _ => false,
        }
    }

    /// Free the data of every function, that of the last made first. For who
    /// has closed the module, and before the library goes.
    pub(super) fn free(&self) {
        let made = std::mem::take(&mut *self.made());
        made.into_values().rev().for_each(drop);
    }
}

/// What a module gave with a function, and what frees it.
pub(super) struct Data {
    pub(super) pointer: *mut c_void,
    pub(super) finalizer: Option<Finalizer>,
}

// SAFETY: risp only carries the pointer. The function that reads it runs on
// the thread that made it, unless the module said that any thread will do, and
// the header says that the finalizer may run on any.
unsafe impl Send for Data {}

impl Drop for Data {
    fn drop(&mut self) {
        if let Some(finalizer) = self.finalizer {
            // A finalizer cannot call risp, not even in the middle of a call.
            let _outside = Innermost::is_now(None);
            // SAFETY: the module gave the two together, this runs once, and
            // whoever drops a `Data` has entered the module or closed it.
            unsafe { finalizer(self.pointer) };
        }
    }
}
