//! r18-c75/c76: function-local slot allocator with lifetime-aware reuse.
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
//!
//! Ownership (r18-c76): a slot allocated through `alloc_local` belongs to the
//! innermost pushed block scope, or to the whole function when no block scope
//! is active. Only slots owned by the scope being popped may be recycled.
//! Aliased/cloned bindings (block-scope `extern` aliases of a global or
//! parameter cell, prologue global cell bindings, parameter cells, static
//! locals) are persistent and never enter the free table. The lexical `Local`
//! maps are not authoritative for ownership because an alias can carry an
//! outer slot into an inner scope.

use super::*;
use utiny_ir::v2::types::TypeId;

/// Slots newly allocated by one pushed lexical scope.
#[derive(Clone, Default)]
struct SlotScope {
    owned: Vec<usize>,
}

#[derive(Clone)]
pub(super) struct SlotAllocator {
    next_slot: usize,
    slot_types: BTreeMap<usize, TypeId>,
    persistent: BTreeSet<usize>,
    free_by_type: BTreeMap<TypeId, Vec<usize>>,
    free_set: BTreeSet<usize>,
    active_temps: Vec<(usize, TypeId)>,
    scope_frames: Vec<SlotScope>,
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
            // Parameter slots `0..params` live for the whole call.
            persistent: (0..params).collect(),
            free_by_type: BTreeMap::new(),
            free_set: BTreeSet::new(),
            active_temps: Vec::new(),
            scope_frames: Vec::new(),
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
        let binding = match self.take_free(ty) {
            Some(slot) => SlotBinding { slot, fresh: false },
            None => self.alloc_fresh(ty, file, span)?,
        };
        self.track_owned_local(binding.slot);
        Ok(binding)
    }

    pub(super) fn alloc_persistent(
        &mut self,
        ty: TypeId,
        file: &str,
        span: Range<usize>,
    ) -> C11Result<SlotBinding> {
        let binding = self.alloc_fresh(ty, file, span)?;
        self.persistent.insert(binding.slot);
        Ok(binding)
    }

    /// Error-recovery poisoned locals keep a unique untracked slot; they never
    /// emit a `Local` instruction and are never reused.
    pub(super) fn reserve_poisoned(&mut self) -> usize {
        let slot = self.next_slot;
        self.next_slot += 1;
        self.persistent.insert(slot);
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

    /// Starts a pushed lexical scope whose `alloc_local` slots it owns.
    pub(super) fn push_scope(&mut self) {
        self.scope_frames.push(SlotScope::default());
    }

    /// Ends the innermost pushed lexical scope. Only slots this scope itself
    /// allocated are recycled; aliases of outer/global slots are absent from
    /// `owned`. When a jump target makes reuse unsafe the scope's slots stay
    /// reserved for the rest of the function.
    pub(super) fn pop_scope(&mut self, reuse_safe: bool) {
        let Some(frame) = self.scope_frames.pop() else {
            return;
        };
        for slot in frame.owned {
            if !reuse_safe {
                self.persistent.insert(slot);
                continue;
            }
            if self.persistent.contains(&slot) {
                continue;
            }
            if let Some(&ty) = self.slot_types.get(&slot) {
                self.push_free(slot, ty);
            }
        }
    }

    fn track_owned_local(&mut self, slot: usize) {
        if let Some(frame) = self.scope_frames.last_mut() {
            frame.owned.push(slot);
        } else {
            // Root-scope locals live for the whole function call.
            self.persistent.insert(slot);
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
        if self.persistent.contains(&slot) {
            return;
        }
        if self.free_set.insert(slot) {
            self.free_by_type.entry(ty).or_default().push(slot);
        }
    }
}
