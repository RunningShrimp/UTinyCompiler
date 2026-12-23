//! r18-c75: function-local slot allocator with lifetime-aware reuse.
//!
//! The frontend used to give every local/temporary a monotonically increasing
//! slot forever, so large functions (kernel `intel_pmu_init`) exhausted the
//! target's 1024-slot budget even though most slots were dead after their
//! statement or block scope. Slots are now reused once dead: temporaries
//! return at statement boundaries, locals at scope exit. Reuse is keyed by the
//! interned IR type so an existing `InstructionV2::Local` declaration (and the
//! verifier/LIR/backend type attached to it) stays valid; a reused slot does
//! not emit a second `Local` instruction (the verifier permits one declaration
//! per slot). Every temporary local is stored before it is loaded, and local
//! declarations always store their initial value (or zero-init), so a reused
//! slot is overwritten before any new read.

use super::*;
use utiny_ir::v2::types::TypeId;

#[derive(Clone)]
pub(super) struct SlotAllocator {
    next_slot: usize,
    slot_types: BTreeMap<usize, TypeId>,
    free_by_type: BTreeMap<TypeId, Vec<usize>>,
    free_set: BTreeSet<usize>,
    active_temps: Vec<(usize, TypeId)>,
}

pub(super) struct SlotBinding {
    pub(super) slot: usize,
    pub(super) fresh: bool,
}

impl SlotAllocator {
    pub(super) fn new(params: usize) -> Self {
        Self {
            next_slot: params,
            slot_types: BTreeMap::new(),
            free_by_type: BTreeMap::new(),
            free_set: BTreeSet::new(),
            active_temps: Vec::new(),
        }
    }

    pub(super) fn alloc_temp(
        &mut self,
        ty: TypeId,
        file: &str,
        span: Range<usize>,
    ) -> C11Result<SlotBinding> {
        if let Some(slot) = self.take_free(ty) {
            self.active_temps.push((slot, ty));
            return Ok(SlotBinding { slot, fresh: false });
        }
        let binding = self.alloc_fresh(ty, file, span)?;
        self.active_temps.push((binding.slot, ty));
        Ok(binding)
    }

    pub(super) fn alloc_local(
        &mut self,
        ty: TypeId,
        file: &str,
        span: Range<usize>,
    ) -> C11Result<SlotBinding> {
        if let Some(slot) = self.take_free(ty) {
            return Ok(SlotBinding { slot, fresh: false });
        }
        self.alloc_fresh(ty, file, span)
    }

    pub(super) fn alloc_persistent(
        &mut self,
        ty: TypeId,
        file: &str,
        span: Range<usize>,
    ) -> C11Result<SlotBinding> {
        self.alloc_fresh(ty, file, span)
    }

    /// Error-recovery poisoned locals keep a unique untracked slot; they never
    /// emit a `Local` instruction and are never reused.
    pub(super) fn reserve_poisoned(&mut self) -> usize {
        let slot = self.next_slot;
        self.next_slot += 1;
        slot
    }

    pub(super) fn active_temps_len(&self) -> usize {
        self.active_temps.len()
    }

    pub(super) fn release_temps_to(&mut self, mark: usize) {
        while self.active_temps.len() > mark {
            let (slot, ty) = self
                .active_temps
                .pop()
                .expect("temp mark is a valid prefix");
            self.push_free(slot, ty);
        }
    }

    /// Releases a scope-local slot once the scope is gone. Poisoned locals are
    /// untracked and therefore skipped.
    pub(super) fn release_scope_slot(&mut self, slot: usize) {
        if let Some(&ty) = self.slot_types.get(&slot) {
            self.push_free(slot, ty);
        }
    }

    fn alloc_fresh(
        &mut self,
        ty: TypeId,
        file: &str,
        span: Range<usize>,
    ) -> C11Result<SlotBinding> {
        let slot = self.next_slot;
        utiny_frontend_spi::local_slot_limit(file, span, slot)?;
        self.next_slot += 1;
        self.slot_types.insert(slot, ty);
        Ok(SlotBinding { slot, fresh: true })
    }

    fn take_free(&mut self, ty: TypeId) -> Option<usize> {
        let slot = self.free_by_type.get_mut(&ty)?.pop()?;
        if self.free_by_type.get(&ty).is_some_and(Vec::is_empty) {
            self.free_by_type.remove(&ty);
        }
        self.free_set.remove(&slot);
        Some(slot)
    }

    fn push_free(&mut self, slot: usize, ty: TypeId) {
        if self.free_set.insert(slot) {
            self.free_by_type.entry(ty).or_default().push(slot);
        }
    }
}
