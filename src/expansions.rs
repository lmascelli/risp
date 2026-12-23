//! Macro expansions kept by their call sites, for hosts that ask for them
//! with [`LispContext::cache_macro_expansions`].
//!
//! A call site is a form, known by its allocation. The expansions live in a
//! table beside the forms, not inside them, so forms and vectors keep their
//! size and a host that does not cache pays nothing. Each thread has its own
//! table: a call site that two threads evaluate is expanded once by each.
//!
//! An entry holds a weak reference to its form. That keeps the allocation,
//! and so the address, from going to another form while the entry lives.
//! Entries whose form has been dropped are swept out once the table has
//! doubled since the last sweep; until then they keep their macro and
//! expansion alive.

use crate::types::{Lambda, LispVec};
use crate::{LispContext, LispExp};
use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Weak};

/// The size at which a table first sweeps, and the least it waits after.
const FIRST_SWEEP: usize = 64;

/// The expansion a form made with a macro, and the form, weakly.
struct Kept<T: LispContext> {
    form: Weak<LispVec<T>>,
    by: Arc<Lambda<T>>,
    expansion: LispExp<T>,
}

/// What a table needs of an entry, whatever its host type.
trait Entry {
    fn is_dead(&self) -> bool;
    fn as_any(&self) -> &dyn Any;
}

impl<T: LispContext> Entry for Kept<T> {
    fn is_dead(&self) -> bool {
        self.form.strong_count() == 0
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Hashes the address of a form. Allocations are aligned, so the low bits
/// of an address say little; the multiply moves them up and the shift back.
#[derive(Default)]
struct ByAddress(u64);

impl Hasher for ByAddress {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_usize(self.0 as usize ^ usize::from(byte));
        }
    }

    fn write_usize(&mut self, address: usize) {
        let spread = (address as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = spread ^ (spread >> 32);
    }
}

struct Table {
    entries: HashMap<usize, Box<dyn Entry>, BuildHasherDefault<ByAddress>>,
    sweep_at: usize,
}

thread_local! {
    static KEPT: RefCell<Table> = const {
        RefCell::new(Table {
            entries: HashMap::with_hasher(BuildHasherDefault::new()),
            sweep_at: FIRST_SWEEP,
        })
    };
}

fn address<T: LispContext>(form: &Arc<LispVec<T>>) -> usize {
    Arc::as_ptr(form).addr()
}

/// The expansion `form` keeps, if `by` made it.
pub(crate) fn get<T: LispContext>(
    form: &Arc<LispVec<T>>,
    by: &Arc<Lambda<T>>,
) -> Option<LispExp<T>> {
    KEPT.try_with(|table| {
        let table = table.borrow();
        let kept = table
            .entries
            .get(&address(form))?
            .as_any()
            .downcast_ref::<Kept<T>>()?;
        Arc::ptr_eq(&kept.by, by).then(|| kept.expansion.clone())
    })
    .ok()
    .flatten()
}

/// Keep `expansion`, made by `by`, for `form`, in place of any earlier one.
pub(crate) fn set<T: LispContext>(
    form: &Arc<LispVec<T>>,
    by: Arc<Lambda<T>>,
    expansion: LispExp<T>,
) {
    let entry: Box<dyn Entry> = Box::new(Kept {
        form: Arc::downgrade(form),
        by,
        expansion,
    });
    let released = KEPT.try_with(|table| {
        let mut table = table.borrow_mut();
        let mut released: Vec<_> = table
            .entries
            .insert(address(form), entry)
            .into_iter()
            .collect();
        if table.entries.len() >= table.sweep_at {
            let dead: Vec<usize> = table
                .entries
                .iter()
                .filter(|(_, entry)| entry.is_dead())
                .map(|(&address, _)| address)
                .collect();
            released.extend(
                dead.iter()
                    .filter_map(|address| table.entries.remove(address)),
            );
            table.sweep_at = (2 * table.entries.len()).max(FIRST_SWEEP);
        }
        released
    });
    // Released after the borrow: an expansion's drop may release forms.
    drop(released);
}

/// How many entries this thread's table holds, live or not.
#[cfg(test)]
pub(crate) fn kept_here() -> usize {
    KEPT.with(|table| table.borrow().entries.len())
}
