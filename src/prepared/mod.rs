//! Closures resolved ahead of the calls, and loops ahead of the turns.
//!
//! The interpreter reads the text of a function again at every call: it
//! compares the head of each form with the special forms, then looks for a
//! macro, then for a function, and looks each variable up by name, through the
//! scopes. A closure that is called often, or has a loop, gets all this done
//! once. Its body becomes a tree of nodes in which every variable is the number
//! of a slot and every call knows its function: `compile` makes it, `run` runs
//! it. A loop that is in no such closure, at the top of a program mostly, gets
//! the same by itself, for the one time that it is evaluated.
//!
//! This is a faster way to do the same, and must stay that: the same values,
//! errors, order of evaluation and call frames, and the same fuel to the unit.
//! It holds because of what is not resolved:
//!
//! - A form that is not plain code, or that has no node here, is left to the
//!   interpreter, whole, in a scope where the variables of the run have their
//!   names (`slots`). So does a call of a macro that this thread has not yet
//!   expanded there: nothing of the user's runs only to prepare a closure.
//! - Functions and macros can be defined again at any time. Each definition
//!   changes [`EPOCH`]; code older than that checks what it resolved before it
//!   is used again, and a run that is under way when something it uses changes
//!   leaves its remaining calls to the interpreter.
//!
//!   A loop does not go on like that to its end: after a turn that expanded its
//!   macros, or redefined what it calls, it is resolved again by itself.
//! - A call that may suspend, in a fiber, is always interpreted, since a
//!   continuation is made of forms; and so are kernels, which have machine
//!   code of their own, and everything for a host with a source map, which has
//!   to know the form of each failure.
mod compile;
mod run;
mod slots;

use crate::base::resolve_function;
use crate::environment::Name;
use crate::types::LispPrimitive;
use crate::{Env, Lambda, LispContext, LispExp, Native};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};

pub(crate) use compile::know_primitives;
pub(crate) use run::{call, enter, let_with_loop, loop_on, rest_of_while};
pub(crate) use slots::{Found, Frame};

/// How often a closure is interpreted before it is resolved. A function that
/// runs once or twice, as most do while a program starts, costs nothing more.
/// One with a loop is resolved before its first call, which may be a long one.
const CALLS_BEFORE: u32 = 2;

/// How many turns a loop that is in no prepared closure makes at least, if it is
/// resolved: that costs as much as two or three of them, and is not kept.
const LEAST_TURNS: usize = 4;

/// Counts the changes to functions and macros, in any environment.
static EPOCH: AtomicU64 = AtomicU64::new(1);

/// Some scope now binds a function or a macro that it did not, or no longer
/// does. To be called after the change: who sees the new number has to see
/// the new definition.
pub(crate) fn definitions_changed() {
    EPOCH.fetch_add(1, Ordering::Release);
}

fn epoch() -> u64 {
    EPOCH.load(Ordering::Acquire)
}

/// The code of a closure, if it has any, and what decides when to make it.
pub(crate) struct Prepared<T: LispContext>(Arc<Versions<T>>);

struct Versions<T: LispContext> {
    /// Since the last version was made.
    calls: AtomicU32,
    first: OnceLock<Box<Code<T>>>,
}

impl<T: LispContext> Default for Prepared<T> {
    fn default() -> Self {
        Self(Arc::new(Versions {
            calls: AtomicU32::new(0),
            first: OnceLock::new(),
        }))
    }
}

/// A clone of a closure can be given another body: it does not share the code.
impl<T: LispContext> Clone for Prepared<T> {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl<T: LispContext> std::fmt::Debug for Prepared<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self.latest() {
            Some(_) => "Prepared",
            None => "NotPrepared",
        };
        f.write_str(state)
    }
}

/// Code is no part of what a closure is.
impl<T: LispContext> PartialEq for Prepared<T> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<T: LispContext> Prepared<T> {
    /// The code of another closure with the same text, to be shared.
    fn shared(&self) -> Self {
        Self(self.0.clone())
    }

    fn latest(&self) -> Option<&Code<T>> {
        let mut code = self.0.first.get()?;
        while let Some(next) = code.next.get() {
            code = next;
        }
        Some(code)
    }

    #[cfg(test)]
    pub(crate) fn is_ready(&self) -> bool {
        self.latest().is_some()
    }

    /// Add a version, and return the latest: another thread can be faster.
    fn add(&self, code: Code<T>) -> Option<&Code<T>> {
        let after = self.latest().map_or(&self.0.first, |latest| &latest.next);
        let _ = after.set(Box::new(code));
        self.0.calls.store(0, Ordering::Relaxed);
        self.latest()
    }
}

/// The resolved body of a closure.
pub(crate) struct Code<T: LispContext> {
    body: Vec<compile::Node<T>>,
    /// How many slots its variables take. The first are the parameters.
    slots: usize,
    locals: Arc<slots::Locals>,
    /// Every name that heads a call here, and what it was.
    uses: Vec<Use<T>>,
    /// The last [`EPOCH`] for which `uses` were found to be right.
    epoch: AtomicU64,
    /// Whether a macro has since been expanded here, so that a new version
    /// would leave less to the interpreter.
    improvable: AtomicBool,
    /// How often the closure is called before there can be a next version:
    /// twice as often each time, so that one whose functions are redefined all
    /// the time is not resolved all the time.
    patience: u32,
    /// The version that came after this one. Runs borrow the code, which goes
    /// away with the closure.
    next: OnceLock<Box<Code<T>>>,
}

/// What a name was for the calls of a closure.
struct Use<T: LispContext> {
    name: Name,
    expander: Option<Weak<Lambda<T>>>,
    target: Target<T>,
}

/// What a call calls. Closures are not kept alive by those that call them.
enum Target<T: LispContext> {
    Closure(Weak<Lambda<T>>),
    /// One that neither calls Lisp nor looks at the scope of its caller.
    Plain(LispPrimitive<T>),
    Primitive(LispPrimitive<T>),
    Native(Arc<Native<T>>),
    /// Nothing, or nothing that can be called. It can still be defined before
    /// the call is reached.
    Unknown,
}

impl<T: LispContext> Target<T> {
    fn is(&self, value: Option<&LispExp<T>>) -> bool {
        match (self, value) {
            (Self::Closure(old), Some(LispExp::Lambda(new))) => {
                std::ptr::eq(old.as_ptr(), Arc::as_ptr(new))
            }
            (Self::Plain(old) | Self::Primitive(old), Some(LispExp::Primitive(new))) => {
                std::ptr::fn_addr_eq(*old, new.pointer)
            }
            (Self::Native(old), Some(LispExp::Native(new))) => Arc::ptr_eq(old, new),
            (Self::Unknown, None) => true,
            _ => false,
        }
    }
}

/// The macro that a call of NAME in ENV expands.
fn expander_of<T: LispContext>(name: &Name, env: &Env<T>) -> Option<Arc<Lambda<T>>> {
    match env.macro_binding(name) {
        Some(LispExp::Lambda(expander)) => Some(expander),
        _ => None,
    }
}

/// The function that a call of NAME in ENV calls.
fn callee_of<T: LispContext>(name: &Name, env: &Env<T>) -> Option<LispExp<T>> {
    resolve_function(name, env).ok().filter(|value| {
        matches!(
            value,
            LispExp::Lambda(_) | LispExp::Primitive { .. } | LispExp::Native { .. }
        )
    })
}

impl<T: LispContext> Code<T> {
    /// Whether every call here still calls, from ENV, what it was made to.
    fn is_right(&self, env: &Env<T>) -> bool {
        self.uses.iter().all(|used| {
            let expander = expander_of(&used.name, env);
            let same_macro = match (&used.expander, &expander) {
                (None, None) => true,
                (Some(old), Some(new)) => std::ptr::eq(old.as_ptr(), Arc::as_ptr(new)),
                _ => false,
            };
            // A macro hides the function of the same name.
            same_macro
                && (expander.is_some() || used.target.is(callee_of(&used.name, env).as_ref()))
        })
    }
}

/// Whether anything is resolved for this host.
#[inline]
fn prepares<T: LispContext>(ctx: &T) -> bool {
    ctx.prepares_closures() && ctx.source_map().is_none()
}

/// The code to call LAMBDA with, or `None` to interpret it. The call must not
/// be one that is allowed to suspend.
#[inline]
pub(crate) fn ready<'l, T: LispContext>(lambda: &'l Lambda<T>, ctx: &T) -> Option<&'l Code<T>> {
    if !prepares(ctx) {
        return None;
    }
    #[cfg(feature = "native-kernels")]
    if lambda.kernel.is_some() {
        return None;
    }
    let now = epoch();
    let code = lambda.prepared.latest();
    if let Some(code) = code
        && code.epoch.load(Ordering::Acquire) == now
        && !code.improvable.load(Ordering::Relaxed)
        && !lambda.env.has_functions_of_its_own()
    {
        return Some(code);
    }
    prepare(lambda, code, now, ctx)
}

/// Make the first code of LAMBDA, or see what to do about CODE, the latest.
#[cold]
#[inline(never)]
fn prepare<'l, T: LispContext>(
    lambda: &'l Lambda<T>,
    code: Option<&'l Code<T>>,
    now: u64,
    ctx: &T,
) -> Option<&'l Code<T>> {
    // Other closures with this text, in other scopes, would call others.
    if lambda.env.has_functions_of_its_own() {
        return None;
    }
    let calls = lambda.prepared.0.calls.fetch_add(1, Ordering::Relaxed);
    let right = code.filter(|code| {
        let right = code.epoch.load(Ordering::Acquire) == now || code.is_right(&lambda.env);
        if right {
            code.epoch.store(now, Ordering::Release);
        }
        right
    });
    if let Some(code) = right
        && !code.improvable.load(Ordering::Relaxed)
    {
        return Some(code);
    }
    let patience = match code {
        Some(code) => code.patience,
        None if calls == 0 && compile::has_loop(&lambda.body, 0) => 0,
        None => CALLS_BEFORE,
    };
    if calls < patience {
        return right;
    }
    let next = patience.saturating_mul(2).max(CALLS_BEFORE);
    let made = compile::compile(lambda, now, next, ctx);
    lambda.prepared.add(made)
}
