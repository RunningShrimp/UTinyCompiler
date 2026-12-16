//! Storage arena and its allocation/access surface.

use super::convert::to_hash_key;
use super::value::{DynHashKey, DynVal, RcCell, RefCellState};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};

#[derive(Debug, Default)]
pub struct DynArena {
    pub lists: Vec<Vec<DynVal>>,
    pub dicts: Vec<Vec<(DynHashKey, DynVal, DynVal)>>,
    pub sets: Vec<Vec<(DynHashKey, DynVal)>>,
    pub rc_cells: Vec<RcCell>,
    pub ref_cells: Vec<RefCellState>,
    pub alloc_items: usize,
    pub max_items: usize,
}
impl DynArena {
    pub fn new(max_memory_bytes: usize) -> Self {
        Self {
            lists: Vec::new(),
            dicts: Vec::new(),
            sets: Vec::new(),
            rc_cells: Vec::new(),
            ref_cells: Vec::new(),
            alloc_items: 0,
            max_items: (max_memory_bytes / 16).max(4096),
        }
    }

    /// Rejects a container of `count` items that would not fit the budget,
    /// without charging it: for a value that is built before `new_list` can
    /// store it, so the fault comes before the allocation instead of after.
    pub(super) fn ensure_budget(&self, count: usize, source: &SourceSpan) -> DiagnosticResult<()> {
        if self.alloc_items.saturating_add(count) > self.max_items {
            return Err(Self::budget_fault(source));
        }
        Ok(())
    }

    pub(super) fn charge(&mut self, count: usize, source: &SourceSpan) -> DiagnosticResult<()> {
        self.ensure_budget(count, source)?;
        self.alloc_items = self.alloc_items.saturating_add(count);
        Ok(())
    }

    fn budget_fault(source: &SourceSpan) -> Box<Diagnostic> {
        Diagnostic::runtime_fault(
            "E-VM-MEMORY-BUDGET",
            "dynamic container allocation exceeds VM memory budget",
            "reduce container size or increase max_memory_bytes",
            Some(source),
        )
    }

    pub fn new_list(&mut self, items: Vec<DynVal>, source: &SourceSpan) -> DiagnosticResult<u64> {
        self.charge(items.len().max(1), source)?;
        let id = (self.lists.len() as u64) + 1;
        self.lists.push(items);
        Ok(id)
    }

    pub fn new_dict(
        &mut self,
        pairs: Vec<(DynVal, DynVal)>,
        source: &SourceSpan,
    ) -> DiagnosticResult<u64> {
        self.charge(pairs.len().max(1), source)?;
        let mut entries: Vec<(DynHashKey, DynVal, DynVal)> = Vec::new();
        for (k, v) in pairs {
            let hk = to_hash_key(&k, source)?;
            if let Some(slot) = entries.iter_mut().find(|(ehk, _, _)| *ehk == hk) {
                slot.2 = v;
            } else {
                entries.push((hk, k, v));
            }
        }
        let id = (self.dicts.len() as u64) + 1;
        self.dicts.push(entries);
        Ok(id)
    }

    pub fn new_set(&mut self, items: Vec<DynVal>, source: &SourceSpan) -> DiagnosticResult<u64> {
        self.charge(items.len().max(1), source)?;
        let mut entries: Vec<(DynHashKey, DynVal)> = Vec::new();
        for item in items {
            let hk = to_hash_key(&item, source)?;
            if !entries.iter().any(|(ehk, _)| *ehk == hk) {
                entries.push((hk, item));
            }
        }
        let id = (self.sets.len() as u64) + 1;
        self.sets.push(entries);
        Ok(id)
    }

    pub fn new_object(&mut self, class_id: u32, source: &SourceSpan) -> DiagnosticResult<DynVal> {
        let attrs = self.new_dict(Vec::new(), source)?;
        Ok(DynVal::Object { class_id, attrs })
    }

    pub fn list(&self, id: u64) -> Option<&Vec<DynVal>> {
        id.checked_sub(1).and_then(|i| self.lists.get(i as usize))
    }

    pub fn list_mut(&mut self, id: u64) -> Option<&mut Vec<DynVal>> {
        id.checked_sub(1)
            .and_then(|i| self.lists.get_mut(i as usize))
    }

    pub fn dict(&self, id: u64) -> Option<&Vec<(DynHashKey, DynVal, DynVal)>> {
        id.checked_sub(1).and_then(|i| self.dicts.get(i as usize))
    }

    pub fn dict_mut(&mut self, id: u64) -> Option<&mut Vec<(DynHashKey, DynVal, DynVal)>> {
        id.checked_sub(1)
            .and_then(|i| self.dicts.get_mut(i as usize))
    }

    pub fn set(&self, id: u64) -> Option<&Vec<(DynHashKey, DynVal)>> {
        id.checked_sub(1).and_then(|i| self.sets.get(i as usize))
    }

    pub fn set_mut(&mut self, id: u64) -> Option<&mut Vec<(DynHashKey, DynVal)>> {
        id.checked_sub(1)
            .and_then(|i| self.sets.get_mut(i as usize))
    }
}
