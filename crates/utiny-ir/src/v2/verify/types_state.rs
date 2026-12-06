use crate::MAX_LOCAL_SLOTS;

const SLOT_WORDS: usize = MAX_LOCAL_SLOTS / 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Slots([u64; SLOT_WORDS]);

impl Default for Slots {
    fn default() -> Self {
        Self([0; SLOT_WORDS])
    }
}

impl Slots {
    pub(super) fn contains(self, slot: usize) -> bool {
        self.0[slot / 64] & (1 << (slot % 64)) != 0
    }

    pub(super) fn set(&mut self, slot: usize, value: bool) {
        let mask = 1 << (slot % 64);
        let word = &mut self.0[slot / 64];
        if value {
            *word |= mask;
        } else {
            *word &= !mask;
        }
    }

    pub(super) fn intersect(&mut self, other: Self) -> bool {
        let prev = *self;
        for (w, ow) in self.0.iter_mut().zip(other.0) {
            *w &= ow;
        }
        *self != prev
    }
}

#[derive(Default)]
pub(super) struct LocalEffects {
    writes: Slots,
    initialized: Slots,
}

impl LocalEffects {
    pub(super) fn write(&mut self, slot: usize, initialized: bool) {
        self.writes.set(slot, true);
        self.initialized.set(slot, initialized);
    }

    pub(super) fn apply(&self, mut incoming: Slots) -> Slots {
        for (idx, word) in incoming.0.iter_mut().enumerate() {
            *word = (*word & !self.writes.0[idx]) | self.initialized.0[idx];
        }
        incoming
    }
}
