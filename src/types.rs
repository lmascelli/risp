//! Closure, continuation, and shared runtime types.

use super::{Env, EvalError, LispContext, LispExp, is_container, take_container};
use crate::environment::Values;
use crate::hash_table::{SharedHashTable, Slot, table_contents};
#[cfg(feature = "native-kernels")]
use crate::kernel::native::Kernel;
use crate::lispexp::intern;
use crate::prepared::Prepared;
use std::borrow::Cow;
use std::collections::{HashMap, hash_map};
use std::ops::Deref;
use std::sync::{Arc, PoisonError, RwLock};
use std::vec;

/// A runtime list cell whose tail may be another cell or any Lisp value.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsCell<T: LispContext> {
    /// Value at the head of the cell.
    pub car: LispExp<T>,
    /// Remaining list or dotted tail.
    pub cdr: LispExp<T>,
}

/// Release structural children without recursive traversal or a per-cell buffer.
impl<T: LispContext> Drop for ConsCell<T> {
    fn drop(&mut self) {
        drop_cons(self);
    }
}

/// Iterator over the proper prefix of a cons chain, excluding a dotted tail.
pub struct ConsIter<T: LispContext> {
    pub(super) cursor: LispExp<T>,
}

impl<T: LispContext> Iterator for ConsIter<T> {
    type Item = LispExp<T>;
    fn next(&mut self) -> Option<Self::Item> {
        match &self.cursor {
            LispExp::Cons(cell) => {
                let item = cell.car.clone();
                self.cursor = cell.cdr.clone();
                Some(item)
            }
            _ => None,
        }
    }
}

/// Vector storage with iterative destruction of nested data.
#[derive(Clone, Debug, PartialEq)]
pub struct LispVec<T: LispContext>(pub Vec<LispExp<T>>);
impl<T: LispContext> Deref for LispVec<T> {
    type Target = Vec<LispExp<T>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// An owned traversal position. Iterators retain their existing allocations;
/// no second buffer is created for vector elements or map values.
enum Cursor<T: LispContext> {
    Pair(Option<LispExp<T>>, Option<LispExp<T>>),
    Values(vec::IntoIter<LispExp<T>>),
    Entries(hash_map::IntoValues<String, LispExp<T>>),
    /// A released closure: its body, then the scope it captured.
    Closure(vec::IntoIter<LispExp<T>>, Option<Arc<Env<T>>>),
    /// A released hash table: each key, then its value.
    Table(vec::IntoIter<Slot<T>>, Option<LispExp<T>>),
    /// A released scope: variables, functions and macros, then its parent and
    /// the others that it refers to.
    Scope(
        [Values<T>; 3],
        Option<Arc<Env<T>>>,
        vec::IntoIter<Arc<Env<T>>>,
    ),
}

/// A child handed to the drain: a value, or a scope reached from a closure
/// or from a child scope.
enum Owned<T: LispContext> {
    Value(LispExp<T>),
    Scope(Arc<Env<T>>),
}

impl<T: LispContext> Cursor<T> {
    fn has_remaining(&self) -> bool {
        match self {
            Self::Pair(car, cdr) => car.is_some() || cdr.is_some(),
            Self::Values(values) => values.len() != 0,
            Self::Entries(values) => values.len() != 0,
            Self::Closure(body, env) => body.len() != 0 || env.is_some(),
            Self::Table(slots, value) => slots.len() != 0 || value.is_some(),
            Self::Scope(tables, parent, others) => {
                tables.iter().any(|table| table.len() != 0) || parent.is_some() || others.len() != 0
            }
        }
    }

    /// Release values that own nothing directly; return only a child that may.
    fn next_container(&mut self) -> Option<Owned<T>> {
        loop {
            let value = match self {
                Self::Pair(car, cdr) => car.take().or_else(|| cdr.take()),
                Self::Values(values) => values.next(),
                Self::Entries(values) => values.next(),
                Self::Table(slots, value) => match value.take() {
                    Some(value) => Some(value),
                    None => match slots.next() {
                        Some(Some((key, held))) => {
                            *value = Some(held);
                            Some(key)
                        }
                        Some(None) => continue,
                        None => None,
                    },
                },
                Self::Closure(body, env) => match body.next() {
                    Some(value) => Some(value),
                    None => return env.take().map(Owned::Scope),
                },
                Self::Scope(tables, parent, others) => {
                    match tables.iter_mut().find_map(Iterator::next) {
                        Some(value) => Some(value),
                        None => {
                            let scope = parent.take().or_else(|| others.next());
                            return scope.map(Owned::Scope);
                        }
                    }
                }
            }?;
            if is_container(&value) {
                return Some(Owned::Value(value));
            }
            drop(value);
        }
    }
}

/// Move a scope's bindings and parent into a cursor, leaving it empty.
fn scope_parts<T: LispContext>(env: &mut Env<T>) -> Cursor<T> {
    let (tables, parent, others) = env.take_parts();
    Cursor::Scope(tables, parent, others.into_iter())
}

/// The value of an atom that has no other owner, if it may own further values.
fn atom_contents<T: LispContext>(atom: &mut SharedAtom<T>) -> Option<LispExp<T>> {
    let lock = Arc::get_mut(&mut atom.0)?;
    take_container(lock.get_mut().unwrap_or_else(PoisonError::into_inner))
}

fn drain<T: LispContext>(mut current: Cursor<T>) {
    // One unfinished parent fits inline. Allocate only for deeper branching.
    // Simple chains, flat containers and shallow branching need no work buffer.
    let mut first_parent = None;
    let mut more_parents = Vec::new();
    loop {
        let Some(value) = current.next_container() else {
            match more_parents.pop().or_else(|| first_parent.take()) {
                Some(parent) => {
                    current = parent;
                    continue;
                }
                None => return,
            }
        };

        let child = match value {
            Owned::Value(LispExp::Cons(cell)) => {
                release_cells(cell).map(|(car, cdr)| Cursor::Pair(car, cdr))
            }
            Owned::Value(LispExp::Form(items) | LispExp::Vector(items)) => Arc::into_inner(items)
                .map(|mut owned| Cursor::Values(std::mem::take(&mut owned.0).into_iter())),
            Owned::Value(LispExp::Map(map)) => Arc::into_inner(map)
                .map(|mut owned| Cursor::Entries(std::mem::take(&mut owned.0).into_values())),
            Owned::Value(LispExp::HashTable(mut table)) => {
                table_contents(&mut table).map(|slots| Cursor::Table(slots.into_iter(), None))
            }
            Owned::Value(LispExp::Atom(mut atom)) => {
                atom_contents(&mut atom).map(|value| Cursor::Pair(Some(value), None))
            }
            Owned::Value(LispExp::Lambda(lambda)) => Arc::into_inner(lambda)
                .map(|Lambda { body, env, .. }| Cursor::Closure(body.into_iter(), Some(env))),
            // The emptied scope's own Drop finds nothing left to release.
            Owned::Scope(env) => Arc::into_inner(env).map(|mut env| scope_parts(&mut env)),
            Owned::Value(_) => None,
        };

        if let Some(child) = child {
            if child.has_remaining() {
                if current.has_remaining() {
                    if first_parent.is_none() {
                        first_parent = Some(current);
                    } else {
                        more_parents.push(current);
                    }
                }
                // Replacing an exhausted cursor releases its original buffer.
                current = child;
            }
        }
    }
}

/// What a cell has that may own further values.
type Contents<T> = (Option<LispExp<T>>, Option<LispExp<T>>);

/// Release `cell`, or return it when it is up to us to release it and it may
/// own further values.
fn release_plain<T: LispContext>(cell: Arc<ConsCell<T>>) -> Option<Arc<ConsCell<T>>> {
    if !is_container(&cell.car) && !is_container(&cell.cdr) {
        return None;
    }
    if Arc::strong_count(&cell) == 1 {
        return Some(cell);
    }
    // The others may have released it just now.
    Arc::into_inner(cell).map(Arc::new)
}

/// Release `cell` and those after it while nothing else has them, up to one
/// whose car and cdr both have further values to release: these are returned.
/// So no cursor is needed, nor copies of one, for a list of numbers, symbols,
/// strings or pairs of them, or of lists that somebody else has too.
fn release_cells<T: LispContext>(mut cell: Arc<ConsCell<T>>) -> Option<Contents<T>> {
    loop {
        let mut owned = Arc::into_inner(cell)?;
        // The emptied cell's own Drop sees no structural children.
        let car = take_container(&mut owned.car);
        cell = match (car, take_container(&mut owned.cdr)) {
            (None, None) => return None,
            (None, Some(LispExp::Cons(next))) | (Some(LispExp::Cons(next)), None) => next,
            (Some(LispExp::Cons(first)), Some(LispExp::Cons(next))) => {
                if let Some(first) = release_plain(first) {
                    return Some((Some(LispExp::Cons(first)), Some(LispExp::Cons(next))));
                }
                next
            }
            contents => return Some(contents),
        }
    }
}

fn drop_cons<T: LispContext>(cell: &mut ConsCell<T>) {
    let car = take_container(&mut cell.car);
    match (car, take_container(&mut cell.cdr)) {
        (None, None) => {}
        (None, Some(LispExp::Cons(next))) | (Some(LispExp::Cons(next)), None) => {
            if let Some((car, cdr)) = release_cells(next) {
                drain(Cursor::Pair(car, cdr));
            }
        }
        (car, cdr) => drain(Cursor::Pair(car, cdr)),
    }
}

impl<T: LispContext> Drop for LispVec<T> {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            drain(Cursor::Values(std::mem::take(&mut self.0).into_iter()));
        }
    }
}

/// Map storage with iterative destruction of nested data.
#[derive(Clone, Debug, PartialEq)]
pub struct LispMap<T: LispContext>(pub HashMap<String, LispExp<T>>);

impl<T: LispContext> Deref for LispMap<T> {
    type Target = HashMap<String, LispExp<T>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T: LispContext> Drop for LispMap<T> {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            drain(Cursor::Entries(std::mem::take(&mut self.0).into_values()));
        }
    }
}

/// A lexical closure with required, optional, and rest parameters.
///
/// Parameter names are interned symbol names. Outside this crate a closure
/// is built with [`Lambda::new`] and the `with_` methods, which intern them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Lambda<T: LispContext> {
    /// Required parameter names, in argument order.
    pub params: Vec<Arc<String>>,
    /// Optional parameter names; omitted arguments bind to nil.
    pub optionals: Vec<Arc<String>>,
    /// Parameter collecting arguments beyond the required and optional ones.
    /// Without it, extra arguments cause an arity error.
    pub rest: Option<Arc<String>>,
    /// Body expressions, evaluated in order.
    pub body: Vec<LispExp<T>>,
    /// Captured lexical environment used as the parent of each call scope.
    pub env: Arc<Env<T>>,
    /// Optional Lisp docstring.
    pub doc: Option<Arc<String>>,
    /// What compiles the closure, and its machine code, when `defkernel` made it.
    #[cfg(feature = "native-kernels")]
    pub(crate) kernel: Option<Arc<Kernel<T>>>,
    /// Its body, resolved, once that is worth it. A clone starts without: its
    /// fields can be changed.
    pub(crate) prepared: Prepared<T>,
}

impl<T: LispContext> Lambda<T> {
    /// A closure over `env` with required `params`, running `body`.
    ///
    /// It has no optional or rest parameters and no docstring; the `with_`
    /// methods add them. Hosts build closures here rather than with a struct
    /// literal, which stops compiling when a field is added or changes type.
    pub fn new(params: Vec<String>, body: Vec<LispExp<T>>, env: Arc<Env<T>>) -> Self {
        Self {
            params: params.into_iter().map(intern).collect(),
            optionals: Vec::new(),
            rest: None,
            body,
            env,
            doc: None,
            #[cfg(feature = "native-kernels")]
            kernel: None,
            prepared: Prepared::default(),
        }
    }

    /// The same closure with these optional parameters.
    #[must_use]
    pub fn with_optionals(mut self, optionals: Vec<String>) -> Self {
        self.optionals = optionals.into_iter().map(intern).collect();
        self
    }

    /// The same closure with a rest parameter collecting extra arguments.
    #[must_use]
    pub fn with_rest(mut self, rest: String) -> Self {
        self.rest = Some(intern(rest));
        self
    }

    /// The same closure with a docstring.
    #[must_use]
    pub fn with_doc(mut self, doc: Arc<String>) -> Self {
        self.doc = Some(doc);
        self
    }
}

/// A mutable Lisp value shared through a read/write lock. Equality uses allocation identity.
#[derive(Clone, Debug)]
pub struct SharedAtom<T: LispContext>(pub Arc<RwLock<LispExp<T>>>);

/// The last owner of an atom releases its value through the iterative drain,
/// so an atom holding an atom holding an atom does not recurse. While a weak
/// reference to the lock exists the value is released by ordinary drop.
impl<T: LispContext> Drop for SharedAtom<T> {
    fn drop(&mut self) {
        if let Some(value) = atom_contents(self) {
            drain(Cursor::Pair(Some(value), None));
        }
    }
}

/// A scope releases its bindings and parent through the iterative drain, so
/// chains of scopes and of closures that capture them do not recurse.
impl<T: LispContext> Drop for Env<T> {
    fn drop(&mut self) {
        let parts = scope_parts(self);
        if parts.has_remaining() {
            drain(parts);
        }
    }
}

/// The last owner of a table releases its keys and values through the
/// iterative drain, as an atom does.
impl<T: LispContext> Drop for SharedHashTable<T> {
    fn drop(&mut self) {
        if let Some(slots) = table_contents(self) {
            drain(Cursor::Table(slots.into_iter(), None));
        }
    }
}

impl<T: LispContext> PartialEq for SharedAtom<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// A suspended body or loop, resumed from the innermost frame outward.
///
/// Only statement positions can record continuations. Yields in arguments,
/// conditions, or native primitive execution return [`EvalError::YieldNotAllowed`].
#[derive(Debug)]
pub enum Frame<T: LispContext> {
    /// Resume a body in `env` at `from`, retaining its final value.
    Body {
        /// Expressions of the suspended block.
        forms: Vec<LispExp<T>>,
        /// Index of the next expression to evaluate.
        from: usize,
        /// Lexical environment retained by the continuation.
        env: Arc<Env<T>>,
    },
    /// Finish an interrupted `while` iteration, then retest the condition.
    While {
        /// Loop condition to retest after the interrupted iteration.
        condition: LispExp<T>,
        /// Expressions of the suspended block.
        forms: Vec<LispExp<T>>,
        /// Index of the next expression to evaluate.
        from: usize,
        /// Lexical environment retained by the continuation.
        env: Arc<Env<T>>,
    },
}

/// Frames compare by identity because they represent positions in a running program.
impl<T: LispContext> PartialEq for Frame<T> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

/// Execution state of a cooperative fiber.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FiberStatus {
    Suspended,
    Running,
    Done,
}

/// A fiber's stored continuation and execution state.
#[derive(Debug)]
pub struct FiberState<T: LispContext> {
    /// Innermost frame first. The active resumer owns these frames while Running.
    pub pending: Vec<Frame<T>>,
    pub status: FiberStatus,
}

/// Shared fiber state protected by a read/write lock.
#[derive(Clone, Debug)]
pub struct SharedFiber<T: LispContext>(pub Arc<RwLock<FiberState<T>>>);

impl<T: LispContext> PartialEq for SharedFiber<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Debug)]
pub struct SharedThreadHandle<T: LispContext>(
    pub Arc<RwLock<std::thread::JoinHandle<Result<LispExp<T>, EvalError<T>>>>>,
);

/// Native function signature: evaluated arguments, call environment, and host context.
///
/// The environment is the caller's scope; a lambda instead uses its captured
/// environment. Arguments are values, not syntax. Charge host fuel for expensive
/// work and use [`LispExp::proper_list`] for runtime lists.
///
/// Return a value or an [`EvalError`]. This signature accepts a function pointer;
/// register stateful host services through the context rather than a capturing closure.
///
/// # Example
///
/// ```
/// use risp::{Env, EvalError, LispContext, LispExp, exact_arity};
/// use std::sync::Arc;
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Host;
/// impl LispContext for Host {}
///
/// fn double(
///     args: &[LispExp<Host>],
///     _env: Arc<Env<Host>>,
///     _ctx: &Host,
/// ) -> Result<LispExp<Host>, EvalError<Host>> {
///     exact_arity(args, 1)?;
///     match &args[0] {
///         LispExp::Number(n) => Ok(LispExp::number(n * 2.0)),
///         value => Err(EvalError::WrongArgumentType {
///             expected: "Number".into(),
///             got: value.clone(),
///         }),
///     }
/// }
///
/// let env = Env::new_root();
/// env.set_function(
///     "host-double".into(),
///     LispExp::primitive(double, Some("(host-double NUMBER): Double NUMBER.".into())),
/// );
/// let value = risp::call_callable(
///     &LispExp::symbol("host-double".into()),
///     &[LispExp::number(21.0)],
///     env,
///     &Host,
/// ).unwrap();
/// assert_eq!(value, LispExp::number(42.0));
/// ```
///
pub type LispPrimitive<T> = fn(&[LispExp<T>], Arc<Env<T>>, &T) -> Result<LispExp<T>, EvalError<T>>;

/// A host callable that can capture owned state.
///
/// Captured state must be safe to share between evaluation threads.
/// This Rust interface is not a C ABI: [`crate::module`] has one.
pub type LispNative<T> = dyn Fn(&[LispExp<T>], Arc<Env<T>>, &T) -> Result<LispExp<T>, EvalError<T>>
    + Send
    + Sync
    + 'static;

/// A native function and its Lisp documentation, as [`LispExp::primitive`]
/// makes it.
#[non_exhaustive]
pub struct Primitive<T: LispContext> {
    /// Native implementation invoked with evaluated arguments.
    pub pointer: LispPrimitive<T>,
    /// Lisp docstring; defaults to "No documentation provided." when absent.
    pub doc: Cow<'static, str>,
}

/// A stateful host callable and its Lisp documentation, as
/// [`LispExp::native`] makes it.
#[non_exhaustive]
pub struct Native<T: LispContext> {
    /// The callable, with the state it captured.
    pub callback: Box<LispNative<T>>,
    /// Lisp docstring; defaults to "No documentation provided." when absent.
    pub doc: Cow<'static, str>,
}
