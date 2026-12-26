//! Lexical environments with separate variable, function, and macro namespaces.

use super::{LispContext, LispExp};
use crate::lispexp::{canonical, find_interned, intern, is_interned};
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
}

impl<T: LispContext> Entries<T> {
    fn get(&self, name: &Name) -> Option<&LispExp<T>> {
        match self {
            Self::Few(list) => list
                .iter()
                .find(|(key, _)| Arc::ptr_eq(key, name))
                .map(|(_, value)| value),
            Self::Many(map) => map.get(&address(name)).map(|(_, value)| value),
        }
    }

    fn get_mut(&mut self, name: &Name) -> Option<&mut LispExp<T>> {
        match self {
            Self::Few(list) => list
                .iter_mut()
                .find(|(key, _)| Arc::ptr_eq(key, name))
                .map(|(_, value)| value),
            Self::Many(map) => map.get_mut(&address(name)).map(|(_, value)| value),
        }
    }

    /// Bind `name`, returning the value it replaces.
    fn insert(&mut self, name: Name, value: LispExp<T>) -> Option<LispExp<T>> {
        if let Some(slot) = self.get_mut(&name) {
            return Some(std::mem::replace(slot, value));
        }
        match self {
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

    fn names(&self) -> impl Iterator<Item = &Name> {
        let (few, many) = match self {
            Self::Few(list) => (Some(list.iter().map(|(name, _)| name)), None),
            Self::Many(map) => (None, Some(map.values().map(|(name, _)| name))),
        };
        few.into_iter().flatten().chain(many.into_iter().flatten())
    }
}

/// The values of a table being released, in no particular order.
pub(crate) enum Values<T: LispContext> {
    Few(vec::IntoIter<(Name, LispExp<T>)>),
    Many(hash_map::IntoValues<usize, (Name, LispExp<T>)>),
}

impl<T: LispContext> Iterator for Values<T> {
    type Item = LispExp<T>;

    fn next(&mut self) -> Option<LispExp<T>> {
        match self {
            Self::Few(list) => list.next().map(|(_, value)| value),
            Self::Many(map) => map.next().map(|(_, value)| value),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = match self {
            Self::Few(list) => list.len(),
            Self::Many(map) => map.len(),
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
        if !self.may_hold(bit) {
            return None;
        }
        self.entries
            .read()
            .expect("Failed to acquire read lock on env")
            .get(name)
            .cloned()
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

    /// Replace the binding of `name`, returning the old value, or give the
    /// new one back when this table does not bind the name.
    fn update(&self, name: &Name, bit: u64, value: LispExp<T>) -> Result<LispExp<T>, LispExp<T>> {
        if !self.may_hold(bit) {
            return Err(value);
        }
        let mut entries = self
            .entries
            .write()
            .expect("Failed to acquire write lock on env");
        match entries.get_mut(name) {
            Some(slot) => Ok(std::mem::replace(slot, value)),
            None => Err(value),
        }
    }

    fn collect_names(&self, into: &mut Vec<String>) {
        let entries = self
            .entries
            .read()
            .expect("Failed to acquire read lock on env");
        into.extend(entries.names().map(|name| name.to_string()));
    }

    /// Move out the bindings that `chosen` picks, for the caller to drop: here
    /// the lock is held.
    fn extract(&self, chosen: impl Fn(&Name, &LispExp<T>) -> bool) -> Vec<(Name, LispExp<T>)> {
        let mut entries = self
            .entries
            .write()
            .expect("Failed to acquire write lock on env");
        match &mut *entries {
            Entries::Few(list) => list
                .extract_if(.., |(name, value)| chosen(name, value))
                .collect(),
            Entries::Many(map) => map
                .extract_if(|_, (name, value)| chosen(name, value))
                .map(|(_, binding)| binding)
                .collect(),
        }
    }

    /// Move the values out, leaving the table empty.
    fn take_values(&mut self) -> Values<T> {
        let entries = self
            .entries
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        match std::mem::replace(entries, Entries::Few(Vec::new())) {
            Entries::Few(list) => Values::Few(list.into_iter()),
            Entries::Many(map) => Values::Many(map.into_values()),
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
#[derive(Clone, Copy)]
enum Namespace {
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
        loop {
            match env.variables.update(name, bit, val) {
                Ok(previous) => {
                    drop(previous);
                    return Ok(());
                }
                Err(back) => val = back,
            }
            match env.parent.as_deref() {
                Some(parent) => env = parent,
                None => return Err(val),
            }
        }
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
        [&self.functions, &self.macros]
            .into_iter()
            .flat_map(|table| table.extract(&chosen))
            .map(|(_, definition)| definition)
            .collect()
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

    /// Move the bindings and the parent out, leaving the scope empty, for
    /// a release that does not recurse. Properties stay: only a root has
    /// them, and roots do not form chains.
    pub(crate) fn take_parts(&mut self) -> ([Values<T>; 3], Option<Arc<Env<T>>>) {
        (
            [
                self.variables.take_values(),
                self.functions.take_values(),
                self.macros.take_values(),
            ],
            self.parent.take(),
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
