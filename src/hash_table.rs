//! Mutable hash tables, as `make-hash-table` makes them.

use super::{LispContext, LispExp};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, PoisonError, RwLock};

/// How a table compares keys: `eql` is the same comparison as `eq`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HashTest {
    Eq,
    Eql,
    Equal,
}

impl HashTest {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Eql => "eql",
            Self::Equal => "equal",
        }
    }
}

/// An entry, or the hole a removed entry leaves until the next compaction.
pub(crate) type Slot<T> = Option<(LispExp<T>, LispExp<T>)>;

/// Indices of the entries whose keys share one hash.
#[derive(Debug)]
enum Indices {
    One(usize),
    Many(Vec<usize>),
}

impl Indices {
    fn as_slice(&self) -> &[usize] {
        match self {
            Self::One(index) => std::slice::from_ref(index),
            Self::Many(indices) => indices,
        }
    }
}

/// Hashes are already mixed: the index map uses them as they are.
#[derive(Default)]
struct Passthrough(u64);

impl Hasher for Passthrough {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = mix(self.0, u64::from(byte));
        }
    }

    fn write_u64(&mut self, hash: u64) {
        self.0 = hash;
    }
}

/// A key and its value, as `maphash` and the listing primitives see them.
pub(crate) type Entry<T> = (LispExp<T>, LispExp<T>);

/// The table behind a hash-table value: entries in insertion order, and an
/// index from key hash to entries.
#[derive(Debug)]
pub(crate) struct HashTable<T: LispContext> {
    test: HashTest,
    slots: Vec<Slot<T>>,
    index: HashMap<u64, Indices, BuildHasherDefault<Passthrough>>,
    count: usize,
}

const SEED: u64 = 0x2545_F491_4F6C_DD1D;

fn mix(hash: u64, word: u64) -> u64 {
    (hash.rotate_left(5) ^ word).wrapping_mul(0x517C_C1B7_2722_0A95)
}

fn finish(mut hash: u64) -> u64 {
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    hash ^ (hash >> 29)
}

/// Bytes of a string or symbol name that its hash reads, with its length.
const HASHED_BYTES: usize = 64;

/// Nodes of a key that an `equal` hash visits: equal keys still hash alike,
/// and a long or cyclic key costs no more than a short one.
const HASHED_NODES: usize = 32;

fn text_hash(hash: u64, text: &str) -> u64 {
    let bytes = text.as_bytes();
    let mut hash = mix(hash, bytes.len() as u64);
    for chunk in bytes[..bytes.len().min(HASHED_BYTES)].chunks(8) {
        let mut word = [0u8; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        hash = mix(hash, u64::from_le_bytes(word));
    }
    hash
}

fn address<P: ?Sized>(pointer: *const P) -> u64 {
    pointer.cast::<()>().addr() as u64
}

/// The hash of a value as `eq` sees it: numbers and names by value,
/// everything else by identity. Values that are `eq` hash alike.
fn identity_hash<T: LispContext>(hash: u64, key: &LispExp<T>) -> u64 {
    if key.is_nil() {
        return mix(hash, 1);
    }
    match key {
        // 0 and -0 are `eq`; their bits are not.
        LispExp::Number(n) if *n == 0.0 => mix(hash, 2),
        LispExp::Number(n) => mix(hash, n.to_bits()),
        LispExp::Symbol(name) => text_hash(mix(hash, 3), name),
        LispExp::String(text) => mix(hash, address(Arc::as_ptr(text))),
        LispExp::Form(items) | LispExp::Vector(items) => mix(hash, address(Arc::as_ptr(items))),
        LispExp::Cons(cell) => mix(hash, address(Arc::as_ptr(cell))),
        LispExp::Map(map) => mix(hash, address(Arc::as_ptr(map))),
        LispExp::Lambda(lambda) => mix(hash, address(Arc::as_ptr(lambda))),
        LispExp::Atom(atom) => mix(hash, address(Arc::as_ptr(&atom.0))),
        LispExp::HashTable(table) => mix(hash, address(Arc::as_ptr(&table.0))),
        LispExp::Fiber(fiber) => mix(hash, address(Arc::as_ptr(&fiber.0))),
        LispExp::ThreadHandle(thread) => mix(hash, address(Arc::as_ptr(&thread.0))),
        LispExp::Primitive { pointer, .. } => mix(hash, *pointer as usize as u64),
        LispExp::Native { callback, .. } => mix(hash, address(Arc::as_ptr(callback))),
    }
}

/// The hash of a value as `equal` sees it: lists, vectors and strings by
/// their contents, up to a fixed number of nodes. Values that are `equal`
/// hash alike; `equal` compares the rest by identity, as `eq` does.
fn equal_hash<T: LispContext>(key: &LispExp<T>) -> u64 {
    let mut hash = SEED;
    let mut pending = vec![key];
    let mut visited = 0;
    while let Some(value) = pending.pop() {
        visited += 1;
        if visited > HASHED_NODES {
            break;
        }
        match value {
            LispExp::String(text) => hash = text_hash(mix(hash, 4), text),
            LispExp::Cons(cell) => {
                hash = mix(hash, 5);
                pending.push(&cell.cdr);
                pending.push(&cell.car);
            }
            LispExp::Form(items) if !items.is_empty() => {
                hash = mix(hash, 5);
                pending.extend(items.iter().rev());
            }
            LispExp::Vector(items) => {
                hash = mix(mix(hash, 6), items.len() as u64);
                pending.extend(items.iter().rev());
            }
            LispExp::Map(map) => hash = mix(mix(hash, 7), map.len() as u64),
            other => hash = identity_hash(hash, other),
        }
    }
    finish(hash)
}

/// Lookups that compare keys, which `equal` pays for in fuel.
pub(crate) type Compare<'a, T, E> = &'a mut dyn FnMut(&LispExp<T>, &LispExp<T>) -> Result<bool, E>;

impl<T: LispContext> HashTable<T> {
    pub(crate) fn new(test: HashTest) -> Self {
        Self {
            test,
            slots: Vec::new(),
            index: HashMap::default(),
            count: 0,
        }
    }

    pub(crate) fn test(&self) -> HashTest {
        self.test
    }

    pub(crate) fn count(&self) -> usize {
        self.count
    }

    fn hash(&self, key: &LispExp<T>) -> u64 {
        match self.test {
            HashTest::Eq | HashTest::Eql => finish(identity_hash(SEED, key)),
            HashTest::Equal => equal_hash(key),
        }
    }

    /// The slot holding `key`, comparing with `same` the keys whose hash matches.
    fn find<E>(
        &self,
        key: &LispExp<T>,
        hash: u64,
        same: Compare<'_, T, E>,
    ) -> Result<Option<usize>, E> {
        let Some(indices) = self.index.get(&hash) else {
            return Ok(None);
        };
        for &at in indices.as_slice() {
            if let Some((held, _)) = &self.slots[at]
                && same(held, key)?
            {
                return Ok(Some(at));
            }
        }
        Ok(None)
    }

    pub(crate) fn get<E>(
        &self,
        key: &LispExp<T>,
        same: Compare<'_, T, E>,
    ) -> Result<Option<LispExp<T>>, E> {
        let at = self.find(key, self.hash(key), same)?;
        Ok(at.and_then(|at| self.slots[at].as_ref().map(|(_, value)| value.clone())))
    }

    /// Bind `key` to `value`, returning the value it replaces for the
    /// caller to drop once the lock is released.
    pub(crate) fn put<E>(
        &mut self,
        key: LispExp<T>,
        value: LispExp<T>,
        same: Compare<'_, T, E>,
    ) -> Result<Option<LispExp<T>>, E> {
        let hash = self.hash(&key);
        if let Some(at) = self.find(&key, hash, same)? {
            let (_, held) = self.slots[at].as_mut().expect("indexed slots hold entries");
            return Ok(Some(std::mem::replace(held, value)));
        }
        let at = self.slots.len();
        self.slots.push(Some((key, value)));
        self.count += 1;
        match self.index.get_mut(&hash) {
            None => {
                self.index.insert(hash, Indices::One(at));
            }
            Some(Indices::One(first)) => {
                let first = *first;
                self.index.insert(hash, Indices::Many(vec![first, at]));
            }
            Some(Indices::Many(indices)) => indices.push(at),
        }
        Ok(None)
    }

    /// Remove `key`, returning its entry for the caller to drop.
    pub(crate) fn remove<E>(
        &mut self,
        key: &LispExp<T>,
        same: Compare<'_, T, E>,
    ) -> Result<Slot<T>, E> {
        let hash = self.hash(key);
        let Some(at) = self.find(key, hash, same)? else {
            return Ok(None);
        };
        let removed = self.slots[at].take();
        self.count -= 1;
        let emptied = match self.index.get_mut(&hash) {
            Some(Indices::Many(indices)) => {
                indices.retain(|&index| index != at);
                indices.is_empty()
            }
            _ => true,
        };
        if emptied {
            self.index.remove(&hash);
        }
        // Holes are squeezed out once they outnumber the entries.
        if self.slots.len() > 16 && self.count < self.slots.len() / 2 {
            self.compact();
        }
        Ok(removed)
    }

    fn compact(&mut self) {
        let slots: Vec<Slot<T>> = std::mem::take(&mut self.slots)
            .into_iter()
            .filter(Option::is_some)
            .collect();
        self.index.clear();
        self.slots = Vec::with_capacity(slots.len());
        for slot in slots {
            let (key, value) = slot.expect("holes were filtered out");
            let hash = self.hash(&key);
            let at = self.slots.len();
            self.slots.push(Some((key, value)));
            match self.index.get_mut(&hash) {
                None => {
                    self.index.insert(hash, Indices::One(at));
                }
                Some(Indices::One(first)) => {
                    let first = *first;
                    self.index.insert(hash, Indices::Many(vec![first, at]));
                }
                Some(Indices::Many(indices)) => indices.push(at),
            }
        }
    }

    /// Empty the table, returning its entries for the caller to drop.
    pub(crate) fn clear(&mut self) -> Vec<Slot<T>> {
        self.index.clear();
        self.count = 0;
        std::mem::take(&mut self.slots)
    }

    /// The entries in insertion order, copied.
    pub(crate) fn entries(&self) -> Vec<Entry<T>> {
        self.slots.iter().flatten().cloned().collect()
    }
}

/// A mutable hash table shared through a read/write lock, as an atom is.
/// Equality uses allocation identity.
#[derive(Clone, Debug)]
pub struct SharedHashTable<T: LispContext>(pub(crate) Arc<RwLock<HashTable<T>>>);

impl<T: LispContext> SharedHashTable<T> {
    pub(crate) fn new(test: HashTest) -> Self {
        Self(Arc::new(RwLock::new(HashTable::new(test))))
    }

    pub(crate) fn read(&self) -> std::sync::RwLockReadGuard<'_, HashTable<T>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn write(&self) -> std::sync::RwLockWriteGuard<'_, HashTable<T>> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T: LispContext> PartialEq for SharedHashTable<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The entries of a table that has no other owner, leaving it empty.
pub(crate) fn table_contents<T: LispContext>(
    table: &mut SharedHashTable<T>,
) -> Option<Vec<Slot<T>>> {
    let lock = Arc::get_mut(&mut table.0)?;
    let table = lock.get_mut().unwrap_or_else(PoisonError::into_inner);
    if table.slots.is_empty() {
        return None;
    }
    Some(table.clear())
}
