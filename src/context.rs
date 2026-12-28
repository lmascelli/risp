//! Hooks for embedding the interpreter in a host application.
use super::{Env, EvalError, Location, SourceMap};
use std::sync::Arc;

/// Host services used during evaluation.
///
/// All hooks have defaults: no fuel limit, diagnostics, or backtrace recording,
/// and no machine code kept.
/// Clones should share any host state that spawned evaluations need to access.
pub trait LispContext: Clone + PartialEq + std::fmt::Debug + Send + Sync + 'static {
    /// Charge `amount` execution units against the host's budget.
    ///
    /// Return [`EvalError::OutOfFuel`] when the charge cannot be paid.
    /// The default accepts every charge without metering.
    fn consume_fuel(&self, _amount: u32) -> Result<(), EvalError<Self>> {
        Ok(())
    }

    /// Whether a macro call may reuse the expansion it made before.
    ///
    /// When true, each call site expands once and then evaluates the same
    /// expansion, until its name is bound to a different macro. Its side
    /// effects therefore happen once, and an expansion that depends on
    /// global state is not redone when that state changes. A form built at
    /// run time, as `eval` of a list does, is a new call site. Each thread
    /// keeps its own expansions, so a call site that two threads evaluate
    /// expands once in each at most. The default, false, expands at every
    /// evaluation and costs nothing.
    fn cache_macro_expansions(&self) -> bool {
        false
    }

    /// Receive a diagnostic message from the interpreter. The default discards it.
    fn log_diagnostic(&self, _msg: &str) {}

    /// Return the bytes that [`Self::save_kernel`] was given with `key`, by this
    /// process or by an earlier one, or `None` if there are none.
    ///
    /// With the feature `native-kernels`, Risp asks for them before it compiles
    /// a kernel, unless `kernel-compilation` is `jit` or nil. `root` is the
    /// outermost scope, for a host that has its settings in Lisp variables.
    ///
    /// The bytes are machine code, and they will run. Risp finds out when they
    /// are damaged, or made for another kernel, processor or version, and
    /// compiles as if there were none; but it cannot know who wrote them, so
    /// return only what nobody else could have written. The default, `None`,
    /// leaves the code in memory.
    fn load_kernel(&self, _root: &Env<Self>, _key: &str) -> Option<Vec<u8>> {
        None
    }

    /// Keep `bytes`, the machine code of a kernel, for [`Self::load_kernel`].
    ///
    /// `key` is made of 16 hexadecimal digits, so it can name a file. A host
    /// that cannot keep the bytes, or forgets them later, loses only the time
    /// to compile the kernel again. The default does nothing.
    fn save_kernel(&self, _root: &Env<Self>, _key: &str, _bytes: &[u8]) {}

    /// Run the cleanup forms of `unwind-protect`.
    ///
    /// Hosts may provide a bounded reserve after ordinary fuel is exhausted.
    /// Reserve fuel must not escape into ordinary evaluation; nested cleanups
    /// must share the remaining reserve rather than refill it.
    fn with_unwind<R>(&self, cleanup: impl FnOnce() -> R) -> R {
        cleanup()
    }

    /// Initialize host state on a newly spawned evaluation thread.
    ///
    /// Override this to arm thread-local fuel using [`crate::FuelMeter::arm_thread`].
    /// No matching end call is made. The default does nothing.
    fn begin_thread_evaluation(&self) {}

    /// Return the native stack, in bytes, that nested evaluation may use on the
    /// current thread, counted from its outermost evaluation step.
    ///
    /// A step that would start beyond it fails with
    /// [`EvalError::EvalDepthExceeded`]; tail calls do not nest, so they do not
    /// count. The outermost step on a thread reads the budget, which then holds
    /// for every evaluation nested in it, whatever its context. Leave room below
    /// the thread's stack for the host's frames and the deepest step: 512 KiB is
    /// enough. A thread started by `spawn` gets a stack of this budget plus 2 MiB.
    ///
    /// A level of plain recursion takes about 2 KB of stack in a release build
    /// and 40 KB in a debug build. The default, 512 KiB in release and 1.5 MiB
    /// in debug, fits a 1 MiB stack in release and a 2 MiB stack in debug.
    fn eval_stack_budget(&self) -> usize {
        crate::eval::DEFAULT_EVAL_STACK_BUDGET
    }

    /// Whether closures that are called often, or that have a loop, are resolved
    /// ahead of their calls, and the other loops ahead of their turns, which
    /// makes them run several times faster; true by default.
    ///
    /// Nothing else changes: values, errors, call frames and fuel are those of
    /// the interpreter, except that copies made by `aset` can differ by one and
    /// that expressions nested very deeply can take less stack. A primitive
    /// that calls [`crate::Env::set_variable`] on the scope of its caller, with
    /// the name of a variable of an outer `let` of the same function, assigns
    /// that variable. A host that answers false has every form interpreted
    /// at every call, for instance to find out whether that is really so. It
    /// is asked at each call and at each loop. Everything is interpreted for a
    /// host with a [`Self::source_map`], which is told where each failure is.
    fn prepares_closures(&self) -> bool {
        true
    }

    /// How many containers and prefixes may be open at once in text read by
    /// `read`, `eval-string` and `eval-string-safe`; 256 by default. One more
    /// is [`crate::ParserError::TooDeep`]. `prin1-to-string` and `readablep`
    /// refuse values nested deeper than this, so what they write reads back.
    ///
    /// Reading keeps its frames on the heap: a higher limit costs memory, not
    /// native stack. Evaluating what was read stays bounded by
    /// [`Self::eval_stack_budget`]. A host that builds its own
    /// [`crate::Parser`] applies the limit with
    /// [`crate::Parser::with_max_depth`].
    fn read_depth_limit(&self) -> usize {
        crate::parser::MAX_READ_DEPTH
    }

    /// Record a direct evaluator call, labeled with its name or `<lambda>`.
    ///
    /// Successful and suspended calls pop their frame; failed calls leave it for
    /// a backtrace. Hosts implementing this hook should also implement the other
    /// frame hooks and clear retained frames after reporting an uncaught error.
    ///
    /// Tail calls replace their caller, so the stack records active Rust call
    /// nesting rather than the complete Lisp call history. The default does nothing.
    fn push_call_frame(&self, _frame: &str) {}

    /// Remove the most recent call frame. The default does nothing.
    fn pop_call_frame(&self) {}

    /// Return the current frame depth, including any error-origin entry.
    ///
    /// Code that handles an evaluation error uses this with
    /// [`Self::truncate_call_frames`] to discard the handled failure's frames.
    /// The default returns zero.
    fn call_frame_depth(&self) -> usize {
        0
    }

    /// Discard entries above `depth`; leave a shallower stack unchanged.
    /// The default does nothing.
    fn truncate_call_frames(&self, _depth: usize) {}

    /// Return the source map used for error locations, or `None` to disable them.
    ///
    /// Use the same map when constructing [`crate::Parser::with_source_map`].
    /// The evaluator consults it only after an evaluation fails.
    fn source_map(&self) -> Option<Arc<SourceMap>> {
        None
    }

    /// Record an error location, reported innermost first for located forms.
    ///
    /// Keep the first origin as a separate stack entry, counted by
    /// [`Self::call_frame_depth`] and removed by [`Self::truncate_call_frames`].
    /// Ignore enclosing origins while that entry is innermost. This lets
    /// `condition-case` remove handled origins while `unwind-protect` preserves
    /// the original failure during cleanup. The default does nothing.
    fn note_error_origin(&self, _at: &Location) {}

    /// Reserved hook for attaching a failed call's location to a backtrace frame.
    ///
    /// The current evaluator does not invoke this hook. Error origins are
    /// reported through [`Self::note_error_origin`]. The default does nothing.
    fn note_call_site(&self, _at: &Location) {}
}
