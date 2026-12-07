use crate::value::object::Object;

const SLOTS_PER_PAGE: usize = 256;

struct Slot {
    generation: u64,
    object: Object,
}

impl Slot {
    pub(crate) fn new(object: Object) -> Self {
        Self {
            generation: 1,
            object,
        }
    }
}

struct Page {
    slots: Vec<Slot>,
}

impl Page {
    pub(crate) fn new() -> Self {
        Self {
            slots: Vec::with_capacity(SLOTS_PER_PAGE),
        }
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Slot> {
        if self.slots.len() >= index {
            None
        } else {
            Some(&self.slots[index])
        }
    }

    pub(crate) fn push(&mut self, object: Object) -> u64 {
        assert!(!self.is_full(), "Page is full");

        let slot = Slot::new(object);
        let generation = slot.generation;

        self.slots.push(slot);

        generation
    }

    pub(crate) fn is_full(&self) -> bool {
        self.slots.len() == SLOTS_PER_PAGE
    }

    pub(crate) fn last_free_index(&self) -> usize {
        self.slots.len()
    }
}

pub(crate) struct Arena {
    pages: Vec<Page>,
}

impl Arena {
    pub(crate) fn new() -> Self {
        Self { pages: Vec::new() }
    }

    fn last_page(&self) -> Option<(&Page, usize)> {
        if self.pages.len() == 0 {
            None
        } else {
            let last_page_index = self.pages.len() - 1;
            Some((&self.pages[last_page_index], last_page_index))
        }
    }

    fn last_page_mut(&mut self) -> Option<(&mut Page, usize)> {
        if self.pages.len() == 0 {
            None
        } else {
            let last_page_index = self.pages.len() - 1;
            Some((&mut self.pages[last_page_index], last_page_index))
        }
    }

    pub(crate) fn allocate(&mut self, object: Object) -> (usize, u64) {
        let (page, page_index) = match self.last_page_mut() {
            None => {
                self.pages.push(Page::new());
                (&mut self.pages[0], 0)
            }
            Some((page, page_index)) => (page, page_index),
        };

        let generation = page.push(object);
        let page_offset = page_index
            .checked_mul(SLOTS_PER_PAGE)
            .expect("Page_offset overflow");
        let index = page_offset
            .checked_add(page.last_free_index())
            .expect("Arena index overflow");
        (index, generation)
    }

    pub(crate) fn get(&self, slot: usize, generation: u64) -> Option<&Object> {
        let slot_index = slot % SLOTS_PER_PAGE;
        let page_index = slot - slot_index * SLOTS_PER_PAGE;

        let slot = self.pages.get(page_index).as_ref()?.get(slot_index)?;

        if slot.generation == generation {
            Some(&slot.object)
        } else {
            None
        }
    }
}