use std::collections::BTreeMap;

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};

use super::allocation::{AllocKind, Allocation};
use super::handle::PtrHandle;
use super::store::MemoryStore;

impl MemoryStore {
    pub fn alloc(
        &mut self,
        size: usize,
        align: usize,
        kind: AllocKind,
        readonly: bool,
        source: &SourceSpan,
    ) -> DiagnosticResult<PtrHandle> {
        let new_live = self.live_bytes.checked_add(size).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-MEMORY-BUDGET",
                "allocation overflows VM memory budget",
                "reduce allocation size or increase max_memory_bytes",
                Some(source),
            )
        })?;
        if new_live > self.max_bytes {
            return Err(Diagnostic::runtime_fault(
                "E-VM-MEMORY-BUDGET",
                format!(
                    "allocation of {size} bytes exceeds max_memory_bytes ({})",
                    self.max_bytes
                ),
                "reduce memory usage or increase max_memory_bytes",
                Some(source),
            ));
        }
        let alloc_id = (self.allocs.len() as u64) + 1;
        let generation = self.next_gen;
        self.next_gen += 1;
        self.live_bytes = new_live;
        self.allocs.push(Allocation {
            alloc_id,
            generation,
            kind,
            readonly,
            size,
            align: align.max(1),
            alive: true,
            bytes: vec![0; size],
            provenance: BTreeMap::new(),
            func_provenance: BTreeMap::new(),
            value_provenance: BTreeMap::new(),
        });
        Ok(PtrHandle {
            alloc_id,
            offset: 0,
            generation,
        })
    }

    pub fn free(&mut self, ptr: PtrHandle, source: &SourceSpan) -> DiagnosticResult<()> {
        if ptr.is_null() {
            return Ok(());
        }
        let alloc = self.get_alloc_mut(ptr.alloc_id).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-DOUBLE-FREE",
                "cannot free invalid pointer handle",
                "pass a live heap pointer returned by allocation",
                Some(source),
            )
        })?;
        if !alloc.alive
            || alloc.generation != ptr.generation
            || alloc.kind != AllocKind::Heap
            || ptr.offset != 0
        {
            return Err(Diagnostic::runtime_fault(
                "E-VM-DOUBLE-FREE",
                "invalid free, double free, or non-heap pointer free",
                "free each heap allocation at most once using its base pointer",
                Some(source),
            ));
        }
        let freed_size = alloc.size;
        alloc.alive = false;
        alloc.bytes.clear();
        alloc.provenance.clear();
        alloc.func_provenance.clear();
        self.live_bytes = self.live_bytes.saturating_sub(freed_size);
        Ok(())
    }

    pub fn release_scope(&mut self, frame_depth: usize, scope_depth: usize) {
        for alloc in &mut self.allocs {
            if alloc.alive
                && alloc.kind
                    == (AllocKind::StackScope {
                        frame_depth,
                        scope_depth,
                    })
            {
                alloc.alive = false;
                self.live_bytes = self.live_bytes.saturating_sub(alloc.size);
            }
        }
    }

    pub fn release_frame(&mut self, frame_depth: usize) {
        for alloc in &mut self.allocs {
            if alloc.alive
                && matches!(
                    alloc.kind,
                    AllocKind::StackScope {
                        frame_depth: fd, ..
                    } if fd == frame_depth
                )
            {
                alloc.alive = false;
                self.live_bytes = self.live_bytes.saturating_sub(alloc.size);
            }
        }
    }

    pub fn mark_readonly(&mut self, ptr: PtrHandle) {
        if let Some(alloc) = self.get_alloc_mut(ptr.alloc_id) {
            alloc.readonly = true;
        }
    }

    pub fn release_alloc(&mut self, alloc_id: u64) {
        if let Some(alloc) = self.get_alloc_mut(alloc_id) {
            if alloc.alive {
                let freed = alloc.size;
                alloc.alive = false;
                alloc.bytes.clear();
                alloc.provenance.clear();
                alloc.func_provenance.clear();
                alloc.value_provenance.clear();
                self.live_bytes = self.live_bytes.saturating_sub(freed);
            }
        }
    }
}
