//! Where a prepared closure keeps its local variables, and how they are seen
//! by name from outside.
//!
//! A run has one slot for each variable. What looks a variable up by name, a
//! primitive that reads a setting of its caller, a closure, a form left to the
//! interpreter, needs a scope: the run then lends it a frame, a scope whose
//! table is a view on the slots. The slots move into the frame and back, so
//! nothing is copied, and whatever is assigned there is assigned here.
//!
//! Something may keep the frame: a closure made in the function, mostly. The
//! variables that it can see stay in that frame, their home, and the run
//! reads and writes them there, for as long as it is kept. So a variable has
//! one place, as in the scopes that the interpreter makes.
//!
//! What else is bound by name while the function runs, as `defun` and `defvar`
//! do in its scope, goes to a scope of its own around the next frames; the
//! frames that were kept before are linked to it.
use crate::environment::{Name, Namespace, in_links};
use crate::{Env, LispContext, LispExp};
use std::sync::Arc;

/// A variable of a closure, where it is declared.
#[derive(Clone, Debug)]
pub(super) struct Local {
    name: Name,
    slot: usize,
    /// The one declared before it that is still visible, as a [`Position`].
    outer: Position,
}

/// A point in the text of a closure, as far as variables go: how many of its
/// locals were declared up to the last visible one. Zero sees none.
pub(super) type Position = usize;

/// All the variables of a closure.
#[derive(Clone, Debug, Default)]
pub(crate) struct Locals {
    all: Vec<Local>,
}

impl Locals {
    /// Declare NAME, which is interned, where AT is visible.
    pub(super) fn declare(&mut self, name: Name, slot: usize, at: Position) -> Position {
        self.all.push(Local {
            name,
            slot,
            outer: at,
        });
        self.all.len()
    }

    /// Those visible at AT, the innermost first.
    fn visible(&self, at: Position) -> impl Iterator<Item = &Local> {
        let get = |at: Position| at.checked_sub(1).map(|index| &self.all[index]);
        std::iter::successors(get(at), move |local| get(local.outer))
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &Name> {
        self.all.iter().map(|local| &local.name)
    }
}

/// The value of a slot whose variable is not bound yet, or no longer: a number
/// that no computation gives, and that nothing outside this file is shown.
const UNBOUND: u64 = 0x7FF8_5EED_0FF1_CE01;

fn unbound<T: LispContext>() -> LispExp<T> {
    LispExp::Number(f64::from_bits(UNBOUND))
}

fn is_unbound<T: LispContext>(value: &LispExp<T>) -> bool {
    matches!(value, LispExp::Number(n) if n.to_bits() == UNBOUND)
}

/// Drop VALUE. Most are numbers, which own nothing: those without a call.
#[inline(always)]
pub(super) fn release<T: LispContext>(value: LispExp<T>) {
    if matches!(value, LispExp::Number(_)) {
        std::mem::forget(value);
    }
}

/// The variables of one run.
#[derive(Debug)]
pub(crate) struct Slots<T: LispContext> {
    here: Vec<LispExp<T>>,
    /// Where the others are: for most runs there are none.
    away: Option<Box<Away<T>>>,
}

/// The variables whose home is elsewhere.
#[derive(Clone, Debug)]
struct Away<T: LispContext> {
    /// For each slot, zero if its value is here, or which of the homes has it,
    /// counting from one.
    slots: Vec<usize>,
    homes: Vec<Arc<Env<T>>>,
}

impl<T: LispContext> Slots<T> {
    pub(super) fn none() -> Self {
        Self::new(Vec::new(), 0)
    }

    /// COUNT slots, the first of which have VALUES.
    #[inline]
    pub(super) fn new(mut values: Vec<LispExp<T>>, count: usize) -> Self {
        if values.len() < count {
            values.resize_with(count, unbound);
        }
        Self {
            here: values,
            away: None,
        }
    }

    /// Have COUNT slots at least.
    pub(super) fn make_room(&mut self, count: usize) {
        let count = count.max(self.here.len());
        self.here.resize_with(count, unbound);
        if let Some(away) = &mut self.away {
            away.slots.resize(count, 0);
        }
    }

    /// Release all, and return the vector that they were in.
    #[inline]
    pub(super) fn into_empty(self) -> Vec<LispExp<T>> {
        let mut values = self.here;
        values.clear();
        values
    }

    /// Whether any variable has its home elsewhere.
    #[inline(always)]
    pub(super) fn some_away(&self) -> bool {
        self.away.is_some()
    }

    fn home(&self, slot: usize) -> Option<&Arc<Env<T>>> {
        let away = self.away.as_ref()?;
        Some(&away.homes[away.slots[slot].checked_sub(1)?])
    }

    /// The value of the variable where it is, unless its home is elsewhere.
    #[inline(always)]
    pub(super) fn here(&self, slot: usize) -> Option<&LispExp<T>> {
        if let Some(away) = &self.away
            && away.slots[slot] != 0
        {
            return None;
        }
        Some(&self.here[slot])
    }

    #[inline]
    pub(super) fn get(&self, slot: usize) -> LispExp<T> {
        match self.here(slot) {
            Some(value) => value.clone(),
            None => self.with_away(slot, |value| value.clone()),
        }
    }

    /// Whether the variable is non-nil, without a copy of it.
    #[inline]
    pub(super) fn is_truthy(&self, slot: usize) -> bool {
        match self.here(slot) {
            Some(value) => value.is_truthy(),
            None => self.with_away(slot, |value| value.is_truthy()),
        }
    }

    fn is_bound(&self, slot: usize) -> bool {
        match self.here(slot) {
            Some(value) => !is_unbound(value),
            None => self.with_away(slot, |value| !is_unbound(value)),
        }
    }

    /// Do WITH on the value of a variable whose home is elsewhere.
    #[cold]
    #[inline(never)]
    fn with_away<R>(&self, slot: usize, with: impl FnOnce(&LispExp<T>) -> R) -> R {
        let home = self.home(slot).expect("its home is elsewhere");
        home.with_slot(slot, |value| with(value))
    }

    /// Do CHANGE to the value of the variable, wherever that is.
    pub(super) fn change<R>(
        &mut self,
        slot: usize,
        change: impl FnOnce(&mut LispExp<T>) -> R,
    ) -> R {
        match self.home(slot) {
            None => change(&mut self.here[slot]),
            Some(home) => home.with_slot(slot, change),
        }
    }

    /// Assign the variable.
    #[inline]
    pub(super) fn set(&mut self, slot: usize, value: LispExp<T>) {
        // The old value is released when no lock is held.
        release(if self.some_away() {
            self.change(slot, |old| std::mem::replace(old, value))
        } else {
            std::mem::replace(&mut self.here[slot], value)
        });
    }

    /// Bind the variable anew: whatever sees the old one keeps that.
    #[inline]
    pub(super) fn bind(&mut self, slot: usize, value: LispExp<T>) {
        if self.some_away() {
            self.leave(slot);
        }
        release(std::mem::replace(&mut self.here[slot], value));
    }

    /// The variable is no longer in scope, or not yet.
    #[inline]
    pub(super) fn unbind(&mut self, slot: usize) {
        self.bind(slot, unbound());
    }

    /// The slot is no longer what its home knows.
    fn leave(&mut self, slot: usize) {
        let Some(away) = &mut self.away else {
            return;
        };
        let home = std::mem::take(&mut away.slots[slot]);
        if home != 0 && !away.slots.contains(&home) {
            self.forget(home);
        }
    }

    /// Remove a home where none of these slots is.
    fn forget(&mut self, home: usize) {
        let away = self.away.as_mut().expect("it has that home");
        away.homes.swap_remove(home - 1);
        let moved = away.homes.len() + 1;
        for slot in &mut away.slots {
            if *slot == moved {
                *slot = home;
            }
        }
        if away.homes.is_empty() {
            self.away = None;
        }
    }

    /// Bring back the variables whose home nothing else keeps any more.
    #[cold]
    pub(super) fn come_back(&mut self) {
        let count = self.away.as_ref().map_or(0, |away| away.homes.len());
        for home in (1..=count).rev() {
            let away = self.away.as_mut().expect("it has that home");
            // The run may have a weak reference, which it alone upgrades.
            if Arc::strong_count(&away.homes[home - 1]) > 1 {
                continue;
            }
            let env = away.homes[home - 1].clone();
            env.with_frame_locked(|frame| {
                for (slot, away) in away.slots.iter_mut().enumerate() {
                    if *away == home {
                        self.here[slot] = std::mem::replace(&mut frame.slots.here[slot], unbound());
                        *away = 0;
                    }
                }
            });
            self.forget(home);
        }
    }
}

/// What was bound by name in a scope that was lent.
pub(crate) type Additions<T> = Vec<(Name, LispExp<T>)>;

/// The table of variables of a scope that a run lends.
#[derive(Debug)]
pub(crate) struct Frame<T: LispContext> {
    locals: Arc<Locals>,
    /// Those of them that are visible now.
    at: Position,
    slots: Slots<T>,
    /// What was bound here besides: a `defvar`, or a primitive of the host.
    added: Additions<T>,
    /// Scopes with what was bound where this frame sees it, after something
    /// had kept it.
    links: Vec<Arc<Env<T>>>,
}

/// Where a variable of a frame is.
pub(crate) enum Found<'f, T: LispContext> {
    Here(&'f mut LispExp<T>),
    /// In this slot of the home of another frame.
    Away(Arc<Env<T>>, usize),
    /// Among the variables of this scope.
    Linked(Arc<Env<T>>),
}

impl<T: LispContext> Frame<T> {
    pub(super) fn new(locals: Arc<Locals>) -> Self {
        Self {
            locals,
            at: 0,
            slots: Slots::none(),
            added: Vec::new(),
            links: Vec::new(),
        }
    }

    pub(crate) fn links(&self) -> &[Arc<Env<T>>] {
        &self.links
    }

    pub(crate) fn link(&mut self, scope: Arc<Env<T>>) {
        self.links.push(scope);
    }

    pub(crate) fn locals(&self) -> &Locals {
        &self.locals
    }

    /// The value of a slot whose home is this frame.
    pub(crate) fn slot(&mut self, slot: usize) -> &mut LispExp<T> {
        &mut self.slots.here[slot]
    }

    /// The value of a variable where it is, if it is among the slots of this
    /// frame and nothing hides it.
    pub(crate) fn here(&self, name: &Name) -> Option<&LispExp<T>> {
        if self.has_additions() {
            return None;
        }
        let mut visible = self.locals.visible(self.at);
        let local = visible.find(|local| Arc::ptr_eq(&local.name, name))?;
        let value = self.slots.here(local.slot)?;
        (!is_unbound(value)).then_some(value)
    }

    pub(crate) fn get(&self, name: &Name) -> Option<LispExp<T>> {
        let added = self
            .added
            .iter()
            .find(|(bound, _)| Arc::ptr_eq(bound, name));
        if let Some((_, value)) = added {
            return Some(value.clone());
        }
        self.locals
            .visible(self.at)
            .filter(|local| Arc::ptr_eq(&local.name, name))
            .map(|local| self.slots.get(local.slot))
            .find(|value| !is_unbound(value))
            .or_else(|| in_links(&self.links, Namespace::Variables, name))
    }

    pub(crate) fn find(&mut self, name: &Name) -> Option<Found<'_, T>> {
        let mut added = self.added.iter_mut();
        if let Some((_, value)) = added.find(|(bound, _)| Arc::ptr_eq(bound, name)) {
            return Some(Found::Here(value));
        }
        let slot = self
            .locals
            .visible(self.at)
            .filter(|local| Arc::ptr_eq(&local.name, name))
            .map(|local| local.slot)
            .find(|&slot| self.slots.is_bound(slot));
        let Some(slot) = slot else {
            let binds = |scope: &&Arc<Env<T>>| {
                in_links(std::slice::from_ref(*scope), Namespace::Variables, name).is_some()
            };
            return self.links.iter().find(binds).cloned().map(Found::Linked);
        };
        if let Some(home) = self.slots.home(slot) {
            return Some(Found::Away(home.clone(), slot));
        }
        Some(Found::Here(&mut self.slots.here[slot]))
    }

    /// Bind NAME, which is none of those that `find` finds.
    pub(crate) fn add(&mut self, name: Name, value: LispExp<T>) {
        self.added.push((name, value));
    }

    pub(crate) fn has_additions(&self) -> bool {
        !self.added.is_empty()
    }

    /// Move the additions out: when it is all that remains to be kept.
    pub(crate) fn take_additions(&mut self) -> Additions<T> {
        std::mem::take(&mut self.added)
    }

    pub(crate) fn visible_names(&self) -> impl Iterator<Item = &Name> {
        let visible = self.locals.visible(self.at);
        let bound = visible.filter(|local| self.slots.is_bound(local.slot));
        let added = self.added.iter().map(|(name, _)| name);
        bound.map(|local| &local.name).chain(added)
    }

    /// The scopes that the frame needs, moved out for a release that does not
    /// recurse.
    pub(crate) fn take_scopes(&mut self) -> Vec<Arc<Env<T>>> {
        let away = self.slots.away.take();
        let mut scopes = away.map_or_else(Vec::new, |away| away.homes);
        scopes.append(&mut self.links);
        scopes
    }

    /// Give the values up, for the same.
    pub(crate) fn into_values(self) -> (Vec<LispExp<T>>, Additions<T>) {
        (self.slots.here, self.added)
    }

    /// Take SLOTS, those of a run, which are visible as at AT.
    pub(super) fn lend(&mut self, slots: &mut Slots<T>, at: Position) {
        self.at = at;
        std::mem::swap(&mut self.slots, slots);
    }

    /// Give the slots back, when nothing kept the frame.
    pub(super) fn give_back(&mut self, slots: &mut Slots<T>) {
        std::mem::swap(&mut self.slots, slots);
    }

    /// The slots for the run to go on with, when something keeps this frame,
    /// which is that of HOME: what is visible here stays here.
    pub(super) fn share(&mut self, home: &Arc<Env<T>>) -> Slots<T> {
        let count = self.slots.here.len();
        let mut kept = Slots::new(Vec::new(), count);
        // This frame goes on needing the homes of what it can see.
        let mut away = match &self.slots.away {
            Some(away) => away.clone(),
            None => Box::new(Away {
                slots: vec![0; count],
                homes: Vec::with_capacity(1),
            }),
        };
        away.homes.push(home.clone());
        let new = away.homes.len();
        let mut seen = vec![false; count];
        for local in self.locals.visible(self.at) {
            seen[local.slot] = true;
        }
        for (slot, seen) in seen.into_iter().enumerate() {
            if away.slots[slot] != 0 {
                continue;
            }
            if seen {
                away.slots[slot] = new;
            } else {
                // It has a value that a name will have, or none.
                kept.here[slot] = std::mem::replace(&mut self.slots.here[slot], unbound());
            }
        }
        let used = away.slots.contains(&new);
        kept.away = Some(away);
        if !used {
            kept.forget(new);
        }
        kept
    }
}
