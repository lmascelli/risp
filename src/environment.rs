//! Lexical environments with separate variable, function, and macro namespaces.

use super::{LispContext, LispExp};
use crate::lispexp::{canonical, find_interned, intern, is_interned};
use crate::prepared::{self, Found, Frame};
use std::{
    collections::{HashMap, hash_map},
    hash::{BuildHasherDefault, Hasher},
    sync::{
        Arc, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    vec,
};

/// Properties indexed by symbol name, then property key.
type PropertyTable<T> = RwLock<HashMap<String, HashMap<String, LispExp<T>>>>;

/// Property key for variable docstrings, written by `defvar` and read by `variable-doc`.
pub const VARIABLE_DOCUMENTATION: &str = "variable-documentation";

/// An interned symbol name. Tables compare names by allocation, not text.
pub(crate) type Name = Arc<String>;

/// Spreads an address over all 64 bits (Fibonacci hashing).
const SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;

fn address(name: &Name) -> usize {
    Arc::as_ptr(name).addr()
}

/// The one bit of a table filter that `name` sets: six top bits of its
/// spread address. Allocations are aligned, so their low bits say little.
fn filter_bit(name: &Name) -> u64 {
    1 << ((address(name) as u64).wrapping_mul(SPREAD) >> 58)
}

/// Hashes the address a large table is keyed by.
#[derive(Default)]
struct AddressHasher(u64);

impl Hasher for AddressHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(SPREAD);
        }
    }

    fn write_usize(&mut self, address: usize) {
        let spread = (address as u64).wrapping_mul(SPREAD);
        // Buckets come from the low bits and tags from the top seven: fold
        // the well-mixed top half down so both are spread.
        self.0 = spread ^ (spread >> 32);
    }
}

/// Bindings a table keeps in a list before it becomes a hash table.
const FEW: usize = 8;

/// The bindings of one namespace of one scope.
#[derive(Debug)]
enum Entries<T: LispContext> {
    /// Call frames and `let` scopes: searched in order, by allocation.
    Few(Vec<(Name, LispExp<T>)>),
    /// A root or any scope that outgrew the list, keyed by address. The
    /// name kept with the value holds the allocation, so its address
    /// cannot be reused while the binding exists.
    Many(HashMap<usize, (Name, LispExp<T>), BuildHasherDefault<AddressHasher>>),
    /// The variables of a prepared closure while it runs: a view on its slots.
    Frame(Box<Frame<T>>),
    /// The functions or the macros of a scope with a frame that something
    /// keeps: its own, and those of the scopes that it is linked to.
    Linked(Vec<(Name, LispExp<T>)>, Vec<Arc<Env<T>>>, Namespace),
}

impl<T: LispContext> Entries<T> {
    /// A copy of the value: one of a frame can be under another lock.
    fn get(&self, name: &Name) -> Option<LispExp<T>> {
        match self {
            Self::Few(list) => list
                .iter()
                .find(|(key, _)| Arc::ptr_eq(key, name))
                .map(|(_, value)| value.clone()),
            Self::Many(map) => map.get(&address(name)).map(|(_, value)| value.clone()),
            Self::Frame(frame) => frame.get(name),
            Self::Linked(own, links, namespace) => {
                let own = own.iter().find(|(key, _)| Arc::ptr_eq(key, name));
                own.map(|(_, value)| value.clone())
                    .or_else(|| in_links(links, *namespace, name))
            }
        }
    }

    fn find(&mut self, name: &Name) -> Option<Found<'_, T>> {
        match self {
            Self::Few(list) | Self::Linked(list, ..) => list
                .iter_mut()
                .find(|(key, _)| Arc::ptr_eq(key, name))
                .map(|(_, value)| Found::Here(value)),
            Self::Many(map) => map
                .get_mut(&address(name))
                .map(|(_, value)| Found::Here(value)),
            Self::Frame(frame) => frame.find(name),
        }
    }

    /// Swap `value` with that of `name`. Returns whether there is such a name.
    fn swap(&mut self, name: &Name, value: &mut LispExp<T>) -> bool {
        match self.find(name) {
            Some(Found::Here(slot)) => std::mem::swap(slot, value),
            Some(Found::Away(home, slot)) => {
                home.with_slot(slot, |slot| std::mem::swap(slot, value));
            }
            Some(Found::Linked(scope)) => {
                return scope.variables.swap(name, filter_bit(name), value);
            }
            None => return false,
        }
        true
    }

    /// Bind `name`, returning the value it replaces.
    fn insert(&mut self, name: Name, mut value: LispExp<T>) -> Option<LispExp<T>> {
        if self.swap(&name, &mut value) {
            return Some(value);
        }
        match self {
            Self::Frame(frame) => frame.add(name, value),
            Self::Linked(own, ..) => own.push((name, value)),
            Self::Few(list) if list.len() < FEW => list.push((name, value)),
            Self::Few(list) => {
                let mut map: HashMap<_, _, _> = std::mem::take(list)
                    .into_iter()
                    .map(|(key, value)| (address(&key), (key, value)))
                    .collect();
                map.insert(address(&name), (name, value));
                *self = Self::Many(map);
            }
            Self::Many(map) => {
                map.insert(address(&name), (name, value));
            }
        }
        None
    }

    /// The names bound here, but for those of linked scopes.
    fn names(&self) -> impl Iterator<Item = &Name> {
        let (few, many, frame) = match self {
            Self::Few(list) | Self::Linked(list, ..) => {
                (Some(list.iter().map(|(name, _)| name)), None, None)
            }
            Self::Many(map) => (None, Some(map.values().map(|(name, _)| name)), None),
            Self::Frame(frame) => (None, None, Some(frame.visible_names())),
        };
        few.into_iter()
            .flatten()
            .chain(many.into_iter().flatten())
            .chain(frame.into_iter().flatten())
    }

    fn is_empty(&self) -> bool {
        let (namespace, links) = self.links();
        self.names().next().is_none() && !links.iter().any(|scope| scope.table(namespace).has_any())
    }

    fn links(&self) -> (Namespace, &[Arc<Env<T>>]) {
        match self {
            Self::Few(_) | Self::Many(_) => (Namespace::Variables, &[]),
            Self::Frame(frame) => (Namespace::Variables, frame.links()),
            Self::Linked(_, links, namespace) => (*namespace, links),
        }
    }
}

/// What the first of LINKS that binds `name` binds it to.
pub(crate) fn in_links<T: LispContext>(
    links: &[Arc<Env<T>>],
    namespace: Namespace,
    name: &Name,
) -> Option<LispExp<T>> {
    let bit = filter_bit(name);
    links
        .iter()
        .find_map(|scope| scope.table(namespace).get(name, bit))
}

/// The values of a table being released, in no particular order.
pub(crate) enum Values<T: LispContext> {
    Few(vec::IntoIter<(Name, LispExp<T>)>),
    Many(hash_map::IntoValues<usize, (Name, LispExp<T>)>),
    Frame(vec::IntoIter<LispExp<T>>, vec::IntoIter<(Name, LispExp<T>)>),
}

impl<T: LispContext> Iterator for Values<T> {
    type Item = LispExp<T>;

    fn next(&mut self) -> Option<LispExp<T>> {
        match self {
            Self::Few(list) => list.next().map(|(_, value)| value),
            Self::Many(map) => map.next().map(|(_, value)| value),
            Self::Frame(slots, added) => slots
                .next()
                .or_else(|| added.next().map(|(_, value)| value)),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = match self {
            Self::Few(list) => list.len(),
            Self::Many(map) => map.len(),
            Self::Frame(slots, added) => slots.len() + added.len(),
        };
        (len, Some(len))
    }
}

impl<T: LispContext> ExactSizeIterator for Values<T> {}

/// One namespace of one scope.
#[derive(Debug)]
struct Table<T: LispContext> {
    /// The bits of every name ever bound here, read without the lock: a
    /// lookup whose bit is clear passes the table by. Bits are set under the
    /// write lock and never cleared, so a reader that sees a bit sees the
    /// binding once it has the read lock.
    filter: AtomicU64,
    entries: RwLock<Entries<T>>,
}

impl<T: LispContext> Table<T> {
    fn new() -> Self {
        Self {
            filter: AtomicU64::new(0),
            entries: RwLock::new(Entries::Few(Vec::new())),
        }
    }

    /// A table holding `bindings`, whose names are interned and distinct.
    fn with(bindings: Vec<(Name, LispExp<T>)>) -> Self {
        let filter = bindings
            .iter()
            .fold(0, |filter, (name, _)| filter | filter_bit(name));
        let entries = if bindings.len() > FEW {
            Entries::Many(
                bindings
                    .into_iter()
                    .map(|(key, value)| (address(&key), (key, value)))
                    .collect(),
            )
        } else {
            Entries::Few(bindings)
        };
        Self {
            filter: AtomicU64::new(filter),
            entries: RwLock::new(entries),
        }
    }

    fn may_hold(&self, bit: u64) -> bool {
        self.filter.load(Ordering::Relaxed) & bit != 0
    }

    fn get(&self, name: &Name, bit: u64) -> Option<LispExp<T>> {
        self.read(name, bit, LispExp::clone)
    }

    /// What `with` makes of the value of `name`. It is called with this table
    /// locked, and is not to release anything.
    #[inline]
    fn read<R>(&self, name: &Name, bit: u64, with: impl FnOnce(&LispExp<T>) -> R) -> Option<R> {
        if !self.may_hold(bit) {
            return None;
        }
        let entries = self
            .entries
            .read()
            .expect("Failed to acquire read lock on env");
        let value = match &*entries {
            Entries::Few(list) => list
                .iter()
                .find(|(key, _)| Arc::ptr_eq(key, name))
                .map(|(_, value)| value),
            Entries::Many(map) => map.get(&address(name)).map(|(_, value)| value),
            Entries::Frame(frame) => frame.here(name),
            Entries::Linked(..) => None,
        };
        if value.is_some() || matches!(*entries, Entries::Few(_) | Entries::Many(_)) {
            return value.map(with);
        }
        let copy = entries.get(name);
        drop(entries);
        copy.map(|value| with(&value))
    }

    /// Bind `name`, which is interned, returning the value it replaces.
    /// The caller drops that value after the lock is released.
    fn insert(&self, name: Name, value: LispExp<T>) -> Option<LispExp<T>> {
        let bit = filter_bit(&name);
        let mut entries = self
            .entries
            .write()
            .expect("Failed to acquire write lock on env");
        self.filter.fetch_or(bit, Ordering::Relaxed);
        entries.insert(name, value)
    }

    /// Swap `value` with that of `name`, for the caller to drop the old one
    /// after the lock is released. Returns whether this table binds the name.
    fn swap(&self, name: &Name, bit: u64, value: &mut LispExp<T>) -> bool {
        self.may_hold(bit)
            && self
                .entries
                .write()
                .expect("Failed to acquire write lock on env")
                .swap(name, value)
    }

    /// Let this table, that of a scope with a frame, find what `scope` binds
    /// too, after what it has.
    fn link(&self, scope: &Arc<Env<T>>, namespace: Namespace) {
        let mut entries = self
            .entries
            .write()
            .expect("Failed to acquire write lock on env");
        match &mut *entries {
            Entries::Frame(frame) => frame.link(scope.clone()),
            Entries::Linked(_, links, _) => links.push(scope.clone()),
            Entries::Few(own) => {
                let own = std::mem::take(own);
                *entries = Entries::Linked(own, vec![scope.clone()], namespace);
            }
            Entries::Many(_) => unreachable!("such a scope binds a few functions at most"),
        }
        // The scope can bind any name later.
        self.filter.store(u64::MAX, Ordering::Relaxed);
    }

    /// Do `change` to the value of `name`, with this table locked. Returns
    /// whether it binds the name.
    fn change(&self, name: &Name, bit: u64, change: &mut dyn FnMut(&mut LispExp<T>)) -> bool {
        if !self.may_hold(bit) {
            return false;
        }
        let mut entries = self
            .entries
            .write()
            .expect("Failed to acquire write lock on env");
        match entries.find(name) {
            Some(Found::Here(slot)) => change(slot),
            Some(Found::Away(home, slot)) => home.with_slot(slot, change),
            Some(Found::Linked(scope)) => return scope.variables.change(name, bit, change),
            None => return false,
        }
        true
    }

    /// Whether anything is bound here, for a table that is mostly empty.
    #[inline]
    fn has_any(&self) -> bool {
        self.filter.load(Ordering::Relaxed) != 0 && self.has_some_still()
    }

    fn has_some_still(&self) -> bool {
        !self
            .entries
            .read()
            .expect("Failed to acquire read lock on env")
            .is_empty()
    }

    fn collect_names(&self, into: &mut Vec<String>) {
        let entries = self
            .entries
            .read()
            .expect("Failed to acquire read lock on env");
        into.extend(entries.names().map(|name| name.to_string()));
        let (namespace, links) = entries.links();
        for scope in links {
            scope.table(namespace).collect_names(into);
        }
    }

    /// Move out the bindings that `chosen` picks, for the caller to drop: here
    /// the lock is held.
    fn extract(&self, chosen: impl Fn(&Name, &LispExp<T>) -> bool) -> Vec<(Name, LispExp<T>)> {
        let mut entries = self
            .entries
            .write()
            .expect("Failed to acquire write lock on env");
        match &mut *entries {
            Entries::Few(list) | Entries::Linked(list, ..) => list
                .extract_if(.., |(name, value)| chosen(name, value))
                .collect(),
            Entries::Many(map) => map
                .extract_if(|_, (name, value)| chosen(name, value))
                .map(|(_, binding)| binding)
                .collect(),
            // Its variables are those of a function that runs: not to be moved.
            Entries::Frame(_) => Vec::new(),
        }
    }

    /// Move the values out, leaving the table empty.
    fn take_values(&mut self) -> Values<T> {
        let entries = self
            .entries
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        match std::mem::replace(entries, Entries::Few(Vec::new())) {
            Entries::Few(list) | Entries::Linked(list, ..) => Values::Few(list.into_iter()),
            Entries::Many(map) => Values::Many(map.into_values()),
            Entries::Frame(frame) => {
                let (slots, added) = frame.into_values();
                Values::Frame(slots.into_iter(), added.into_iter())
            }
        }
    }

    /// Whether a reader or writer holds the lock, for tests of drop order.
    #[cfg(test)]
    fn is_locked(&self) -> bool {
        self.entries.try_write().is_err()
    }

    #[cfg(test)]
    fn binds(&self, name: &str) -> bool {
        let entries = self
            .entries
            .read()
            .expect("Failed to acquire read lock on env");
        entries.names().any(|bound| bound.as_str() == name)
    }

    #[cfg(test)]
    fn clear(&self) {
        let previous = std::mem::replace(
            &mut *self
                .entries
                .write()
                .expect("Failed to acquire write lock on env"),
            Entries::Few(Vec::new()),
        );
        drop(previous);
    }
}

/// The namespace used by shared binding and lookup operations.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Namespace {
    Variables,
    Functions,
    Macros,
}

/// A lexical scope with independent variable, function, and macro bindings.
///
/// Lookups search the current scope before its parents. Symbol properties are
/// global to the root.
///
/// Bindings are keyed by interned symbol names and compared by allocation.
/// Each namespace of a scope keeps a 64-bit filter of the names it binds,
/// read without a lock, so a lookup passes by most scopes that cannot hold
/// the name. Scopes are shared between threads like any other value.
///
/// # Panics
///
/// Binding and property accessors panic if the corresponding lock is poisoned.
#[derive(Debug)]
pub struct Env<T: LispContext> {
    variables: Table<T>,
    functions: Table<T>,
    macros: Table<T>,
    /// Global symbol properties, owned by the root only. Children store `None`;
    /// property accessors walk to the root, so lexical shadowing does not hide properties.
    properties: Option<Box<PropertyTable<T>>>,
    /// Enclosing lexical scope; `None` for the root.
    parent: Option<Arc<Env<T>>>,
}

impl<T: LispContext> Env<T> {
    /// Create an empty root environment without standard functions.
    pub fn new_root() -> Arc<Self> {
        Arc::new(Self {
            variables: Table::new(),
            functions: Table::new(),
            macros: Table::new(),
            properties: Some(Box::new(RwLock::new(HashMap::new()))),
            parent: None,
        })
    }

    /// Create an empty child scope that inherits bindings from `parent`.
    pub fn new_child(parent: &Arc<Env<T>>) -> Arc<Self> {
        Self::with_variables(parent, Vec::new())
    }

    /// A child scope of `parent` binding `variables`, whose names are
    /// interned and distinct: a call frame, built without taking a lock.
    pub(crate) fn with_variables(
        parent: &Arc<Env<T>>,
        variables: Vec<(Name, LispExp<T>)>,
    ) -> Arc<Self> {
        Arc::new(Self {
            variables: Table::with(variables),
            functions: Table::new(),
            macros: Table::new(),
            properties: None,
            parent: Some(parent.clone()),
        })
    }

    /// A child scope of `parent` whose variables are the slots of a prepared
    /// closure, once it has lent them.
    pub(crate) fn with_frame(parent: &Arc<Env<T>>, frame: Frame<T>) -> Arc<Self> {
        let filter = frame
            .locals()
            .names()
            .fold(0, |filter, name| filter | filter_bit(name));
        Arc::new(Self {
            variables: Table {
                filter: AtomicU64::new(filter),
                entries: RwLock::new(Entries::Frame(Box::new(frame))),
            },
            functions: Table::new(),
            macros: Table::new(),
            properties: None,
            parent: Some(parent.clone()),
        })
    }

    /// The frame that [`Self::with_frame`] put here.
    pub(crate) fn frame(&mut self) -> Option<&mut Frame<T>> {
        let entries = self.variables.entries.get_mut();
        match entries.unwrap_or_else(PoisonError::into_inner) {
            Entries::Frame(frame) => Some(frame),
            _ => None,
        }
    }

    /// Run `with` on the frame that is here, for who shares this scope.
    pub(crate) fn with_frame_locked<R>(&self, with: impl FnOnce(&mut Frame<T>) -> R) -> R {
        let mut entries = self
            .variables
            .entries
            .write()
            .expect("Failed to acquire write lock on env");
        match &mut *entries {
            Entries::Frame(frame) => with(frame),
            _ => unreachable!("a frame stays one as long as it is shared"),
        }
    }

    /// Run `with` on the value of a slot whose home is this scope.
    pub(crate) fn with_slot<R>(&self, slot: usize, with: impl FnOnce(&mut LispExp<T>) -> R) -> R {
        self.with_frame_locked(|frame| with(frame.slot(slot)))
    }

    /// Whether anything was bound here besides the variables of the frame.
    /// Nothing else refers to this scope.
    pub(crate) fn has_additions(&mut self) -> bool {
        self.defines_functions() || self.frame().is_some_and(|frame| frame.has_additions())
    }

    /// The same for who shares this scope.
    pub(crate) fn has_shared_additions(&self) -> bool {
        self.defines_functions() || self.with_frame_locked(|frame| frame.has_additions())
    }

    /// Move into `target` what was bound here besides the variables of the
    /// frame.
    pub(crate) fn move_additions(&self, target: &Env<T>) {
        let variables = self.with_frame_locked(|frame| frame.take_additions());
        let [functions, macros] =
            [&self.functions, &self.macros].map(|table| table.extract(|_, _| true));
        for (namespace, bindings) in [
            (Namespace::Variables, variables),
            (Namespace::Functions, functions),
            (Namespace::Macros, macros),
        ] {
            for (name, value) in bindings {
                target.bind(namespace, name, value);
            }
        }
    }

    /// Let this scope, which has a frame, see what `scope` binds: before what
    /// the scopes around this one do.
    pub(crate) fn link(&self, scope: &Arc<Env<T>>) {
        for namespace in [
            Namespace::Variables,
            Namespace::Functions,
            Namespace::Macros,
        ] {
            self.table(namespace).link(scope, namespace);
        }
    }

    fn defines_functions(&self) -> bool {
        self.functions.has_any() || self.macros.has_any()
    }

    /// Put this scope, which nothing else refers to, in another.
    pub(crate) fn move_into(&mut self, parent: &Arc<Env<T>>) {
        if !self.parent.as_ref().is_some_and(|p| Arc::ptr_eq(p, parent)) {
            self.parent = Some(parent.clone());
        }
    }

    /// Whether a scope from this one to the root, excluded, binds functions or
    /// macros, which are then not the same for every closure with one text.
    pub(crate) fn has_functions_of_its_own(&self) -> bool {
        let mut env = self;
        while let Some(parent) = env.parent.as_deref() {
            if env.defines_functions() {
                return true;
            }
            env = parent;
        }
        false
    }

    /// The enclosing scope, or `None` for a root.
    pub fn parent(&self) -> Option<&Arc<Env<T>>> {
        self.parent.as_ref()
    }

    /// Find the root-owned property table without holding locks along the parent chain.
    fn property_owner(&self) -> &Env<T> {
        let mut env = self;
        loop {
            if env.properties.is_some() {
                return env;
            }
            match env.parent.as_deref() {
                Some(parent) => env = parent,
                None => return env,
            }
        }
    }

    /// Set a symbol property in the root, replacing any previous value.
    pub fn put_property(&self, symbol: &str, key: &str, value: LispExp<T>) {
        let owner = self.property_owner();
        if let Some(properties) = &owner.properties {
            let previous = {
                let mut table = properties
                    .write()
                    .expect("Failed to acquire write lock on properties");
                table
                    .entry(symbol.to_string())
                    .or_default()
                    .insert(key.to_string(), value)
            };

            drop(previous);
        }
    }

    /// Clone a symbol property from the root, or return `None` if absent.
    pub fn get_property(&self, symbol: &str, key: &str) -> Option<LispExp<T>> {
        let owner = self.property_owner();
        let properties = owner.properties.as_ref()?;
        let table = properties
            .read()
            .expect("Failed to acquire read lock on properties");
        table.get(symbol)?.get(key).cloned()
    }

    fn table(&self, namespace: Namespace) -> &Table<T> {
        match namespace {
            Namespace::Variables => &self.variables,
            Namespace::Functions => &self.functions,
            Namespace::Macros => &self.macros,
        }
    }

    /// Find the nearest binding of the interned `name`, releasing each lock
    /// before visiting the parent.
    fn find(&self, namespace: Namespace, name: &Name) -> Option<LispExp<T>> {
        let bit = filter_bit(name);
        let mut env = self;
        loop {
            if let Some(found) = env.table(namespace).get(name, bit) {
                return Some(found);
            }
            env = env.parent.as_deref()?;
        }
    }

    /// Find the nearest binding of a symbol's name. Keys are interned, so a
    /// hit proves `name` is too; only after a miss can it be another
    /// allocation of the same text, which is then looked up as the interned one.
    fn lookup(&self, namespace: Namespace, name: &Name) -> Option<LispExp<T>> {
        self.find(namespace, name).or_else(|| {
            if is_interned(name) {
                return None;
            }
            self.find(namespace, &find_interned(name)?)
        })
    }

    /// Find the nearest binding of a name given as text. A name nobody has
    /// interned cannot be bound.
    fn lookup_text(&self, namespace: Namespace, name: &str) -> Option<LispExp<T>> {
        self.find(namespace, &find_interned(name)?)
    }

    fn bind(&self, namespace: Namespace, name: Name, val: LispExp<T>) {
        let previous = self.table(namespace).insert(canonical(name), val);
        if !matches!(namespace, Namespace::Variables) {
            prepared::definitions_changed();
        }
        drop(previous);
    }

    /// Clone the nearest variable binding, or return `None` if unbound.
    pub fn get_variable(&self, name: &str) -> Option<LispExp<T>> {
        self.lookup_text(Namespace::Variables, name)
    }

    /// The nearest variable binding of a symbol's name.
    pub(crate) fn variable(&self, name: &Name) -> Option<LispExp<T>> {
        self.lookup(Namespace::Variables, name)
    }

    /// The number bound to an interned name, if it is bound to one.
    #[inline(never)]
    pub(crate) fn number(&self, name: &Name) -> Option<f64> {
        let bit = filter_bit(name);
        let mut env = self;
        loop {
            let found = env.variables.read(name, bit, |value| match value {
                LispExp::Number(n) => Some(*n),
                _ => None,
            });
            if let Some(number) = found {
                return number;
            }
            env = env.parent.as_deref()?;
        }
    }

    /// Return a finite numeric binding greater than or equal to `floor`.
    ///
    /// Returns `None` for an unbound name, another value type, or an invalid number.
    pub fn number_at_least(&self, name: &str, floor: f64) -> Option<f64> {
        match self.get_variable(name) {
            Some(LispExp::Number(n)) if n.is_finite() && n >= floor => Some(n),
            _ => None,
        }
    }

    /// Return the binding's Lisp truth value, or `default` if unbound.
    ///
    /// A binding to `nil` returns `false`, even when `default` is `true`.
    pub fn flag(&self, name: &str, default: bool) -> bool {
        match self.get_variable(name) {
            Some(value) => value.is_truthy(),
            None => default,
        }
    }

    /// Replace the nearest existing variable binding.
    ///
    /// Returns false if unbound; no binding is created in that case.
    pub fn update_variable(&self, name: &str, val: LispExp<T>) -> bool {
        match find_interned(name) {
            Some(name) => self.assign_interned(&name, val).is_ok(),
            None => false,
        }
    }

    /// Replace the nearest binding of a symbol's name, or give the value
    /// back when the name is unbound.
    pub(crate) fn assign(&self, name: &Name, val: LispExp<T>) -> Result<(), LispExp<T>> {
        match self.assign_interned(name, val) {
            Err(val) if !is_interned(name) => match find_interned(name) {
                Some(interned) => self.assign_interned(&interned, val),
                None => Err(val),
            },
            done => done,
        }
    }

    fn assign_interned(&self, name: &Name, mut val: LispExp<T>) -> Result<(), LispExp<T>> {
        let bit = filter_bit(name);
        let mut env = self;
        // It becomes the old value, which is dropped here: no lock is held.
        while !env.variables.swap(name, bit, &mut val) {
            match env.parent.as_deref() {
                Some(parent) => env = parent,
                None => return Err(val),
            }
        }
        Ok(())
    }

    /// Do `change` to the nearest binding of a symbol's name, where it is, and
    /// return whether there is one. Its scope is locked meanwhile: `change`
    /// must neither evaluate anything nor release a value.
    pub(crate) fn change(&self, name: &Name, change: &mut dyn FnMut(&mut LispExp<T>)) -> bool {
        let interned = match is_interned(name) {
            true => Some(name.clone()),
            false => find_interned(name),
        };
        let Some(name) = interned else {
            return false;
        };
        let bit = filter_bit(&name);
        let mut env = Some(self);
        while let Some(scope) = env {
            if scope.variables.change(&name, bit, change) {
                return true;
            }
            env = scope.parent.as_deref();
        }
        false
    }

    /// Clone the nearest function binding, or return `None` if unbound.
    pub fn get_function(&self, name: &str) -> Option<LispExp<T>> {
        self.lookup_text(Namespace::Functions, name)
    }

    /// The nearest function binding of a symbol's name.
    pub(crate) fn function(&self, name: &Name) -> Option<LispExp<T>> {
        self.lookup(Namespace::Functions, name)
    }

    /// Clone the nearest macro binding, or return `None` if unbound.
    pub fn get_macro(&self, name: &str) -> Option<LispExp<T>> {
        self.lookup_text(Namespace::Macros, name)
    }

    /// The nearest macro binding of a symbol's name.
    pub(crate) fn macro_binding(&self, name: &Name) -> Option<LispExp<T>> {
        self.lookup(Namespace::Macros, name)
    }

    /// Bind a macro in this scope, replacing any local binding.
    pub fn set_macro(&self, name: String, val: LispExp<T>) {
        self.bind(Namespace::Macros, intern(name), val);
    }

    /// Bind a macro to a symbol's name in this scope.
    pub(crate) fn bind_macro(&self, name: Name, val: LispExp<T>) {
        self.bind(Namespace::Macros, name, val);
    }

    /// Bind a variable in this scope, replacing any local binding.
    ///
    /// Use [`Self::update_variable`] to modify an existing binding in a parent.
    pub fn set_variable(&self, name: String, val: LispExp<T>) {
        self.bind(Namespace::Variables, intern(name), val);
    }

    /// Bind a variable to a symbol's name in this scope.
    pub(crate) fn bind_variable(&self, name: Name, val: LispExp<T>) {
        self.bind(Namespace::Variables, name, val);
    }

    /// The outermost scope that this one is in.
    pub(crate) fn root(&self) -> &Env<T> {
        let mut env = self;
        while let Some(parent) = env.parent.as_deref() {
            env = parent;
        }
        env
    }

    /// Bind a variable in the root environment.
    ///
    /// Unlike [`Self::set_variable`], this writes to the root even when called
    /// from a child. A nearer binding can still shadow the new root value.
    pub fn set_root_variable(&self, name: String, val: LispExp<T>) {
        self.root().set_variable(name, val);
    }

    /// Bind a symbol's name in the root environment.
    pub(crate) fn bind_root_variable(&self, name: Name, val: LispExp<T>) {
        self.root().bind_variable(name, val);
    }

    /// The variable that `name`, an interned name, is in the root, whatever
    /// the scopes nearer to this one bind it to.
    #[cfg(feature = "native-kernels")]
    pub(crate) fn root_variable(&self, name: &Name) -> Option<LispExp<T>> {
        self.root()
            .table(Namespace::Variables)
            .get(name, filter_bit(name))
    }

    /// Bind a function in this scope, replacing any local binding.
    pub fn set_function(&self, name: String, val: LispExp<T>) {
        self.bind(Namespace::Functions, intern(name), val);
    }

    /// Bind a function to a symbol's name in this scope.
    pub(crate) fn bind_function(&self, name: Name, val: LispExp<T>) {
        self.bind(Namespace::Functions, name, val);
    }

    /// Move all that this scope binds into `target`, a scope around it, and
    /// return its functions and macros.
    ///
    /// # Errors
    ///
    /// Returns the names, sorted, that are already a function or a macro for
    /// `target`. Nothing is bound there then, and this scope is empty anyway.
    pub(crate) fn publish(&self, target: &Env<T>) -> Result<Vec<(Name, LispExp<T>)>, Vec<String>> {
        let [functions, macros, variables] = [
            Namespace::Functions,
            Namespace::Macros,
            Namespace::Variables,
        ]
        .map(|namespace| (namespace, self.table(namespace).extract(|_, _| true)));
        let defined: Vec<_> = [&functions.1[..], &macros.1[..]].concat();
        let taken =
            |name: &Name| target.function(name).is_some() || target.macro_binding(name).is_some();
        let mut names: Vec<_> = defined
            .iter()
            .filter(|(name, _)| taken(name))
            .map(|(name, _)| name.to_string())
            .collect();
        if !names.is_empty() {
            names.sort();
            return Err(names);
        }
        for (namespace, bindings) in [functions, macros, variables] {
            for (name, value) in bindings {
                target.bind(namespace, name, value);
            }
        }
        Ok(defined)
    }

    /// Unbind the functions and macros of this scope that `chosen` picks, and
    /// return their definitions, for the caller to drop.
    pub(crate) fn withdraw(&self, chosen: impl Fn(&Name, &LispExp<T>) -> bool) -> Vec<LispExp<T>> {
        let withdrawn = [&self.functions, &self.macros]
            .into_iter()
            .flat_map(|table| table.extract(&chosen))
            .map(|(_, definition)| definition)
            .collect();
        prepared::definitions_changed();
        withdrawn
    }

    /// Return visible variable names, sorted and deduplicated across parent scopes.
    pub fn variable_names(&self) -> Vec<String> {
        self.names_in(Namespace::Variables)
    }

    /// Return visible function names, sorted and deduplicated across parent scopes.
    pub fn function_names(&self) -> Vec<String> {
        self.names_in(Namespace::Functions)
    }

    /// Return visible macro names, sorted and deduplicated across parent scopes.
    ///
    /// Macros occupy a separate namespace from functions.
    pub fn macro_names(&self) -> Vec<String> {
        self.names_in(Namespace::Macros)
    }

    fn names_in(&self, namespace: Namespace) -> Vec<String> {
        let mut names = Vec::new();
        let mut env = self;
        loop {
            // Each lock is released before the parent's is taken.
            env.table(namespace).collect_names(&mut names);
            match env.parent.as_deref() {
                Some(parent) => env = parent,
                None => break,
            }
        }
        names.sort();
        names.dedup();
        names
    }

    /// Move the bindings, the parent and the other scopes that a frame refers
    /// to out, leaving the scope empty, for a release that does not recurse.
    /// Properties stay: only a root has them, and roots do not form chains.
    #[allow(clippy::type_complexity)]
    pub(crate) fn take_parts(&mut self) -> ([Values<T>; 3], Option<Arc<Env<T>>>, Vec<Arc<Env<T>>>) {
        let others = match self.frame() {
            Some(frame) => frame.take_scopes(),
            None => Vec::new(),
        };
        (
            [
                self.variables.take_values(),
                self.functions.take_values(),
                self.macros.take_values(),
            ],
            self.parent.take(),
            others,
        )
    }

    /// Whether this scope itself binds the variable `name`, for tests.
    #[cfg(test)]
    pub(crate) fn binds_variable_here(&self, name: &str) -> bool {
        self.variables.binds(name)
    }

    /// Whether no lock of this scope is held, for tests of drop order.
    #[cfg(test)]
    pub(crate) fn is_unlocked(&self) -> bool {
        let properties_free = self
            .properties
            .as_ref()
            .is_none_or(|properties| properties.try_write().is_ok());
        !self.variables.is_locked()
            && !self.functions.is_locked()
            && !self.macros.is_locked()
            && properties_free
    }

    /// Drop every binding of this scope, for benchmarks that reuse a root.
    #[cfg(test)]
    pub(crate) fn clear_bindings(&self) {
        self.variables.clear();
        self.functions.clear();
        self.macros.clear();
    }
}

/// Compare environments by identity; structural comparison could traverse closure cycles.
impl<T: LispContext> PartialEq for Env<T> {
    fn eq(&self, other: &Env<T>) -> bool {
        std::ptr::eq(self, other)
    }
}
