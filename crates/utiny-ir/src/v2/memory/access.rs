use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};

use super::allocation::Allocation;
use super::handle::PtrHandle;
use super::store::MemoryStore;

impl MemoryStore {
    pub fn check_live(&self, ptr: PtrHandle, source: &SourceSpan) -> DiagnosticResult<&Allocation> {
        if ptr.is_null() {
            return Err(Diagnostic::runtime_fault(
                "E-VM-NULL-DEREF",
                "null or nil pointer dereference",
                "check pointer for NULL/nil before dereferencing",
                Some(source),
            ));
        }
        let alloc = self.get_alloc(ptr.alloc_id).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-DANGLING-PTR",
                "pointer refers to an unknown allocation",
                "ensure the pointed-to object is still alive",
                Some(source),
            )
        })?;
        if !alloc.alive || alloc.generation != ptr.generation {
            return Err(Diagnostic::runtime_fault(
                "E-VM-DANGLING-PTR",
                "dangling pointer dereference: target lifetime has ended",
                "do not return or dereference pointers to exited stack frames or freed heap objects",
                Some(source),
            ));
        }
        Ok(alloc)
    }

    pub fn check_access(
        &self,
        ptr: PtrHandle,
        len: usize,
        align: usize,
        write: bool,
        source: &SourceSpan,
    ) -> DiagnosticResult<usize> {
        let alloc = self.check_live(ptr, source)?;
        if write && alloc.readonly {
            return Err(Diagnostic::runtime_fault(
                "E-VM-CONST-WRITE",
                "cannot write to const or read-only memory allocation",
                "do not modify const objects or immutable string storage",
                Some(source),
            ));
        }
        if ptr.offset < 0 {
            return Err(Diagnostic::runtime_fault(
                "E-VM-PTR-BOUNDS",
                format!(
                    "pointer offset {} is before start of allocation",
                    ptr.offset
                ),
                "keep pointer offsets within [0, allocation_size)",
                Some(source),
            ));
        }
        let off = ptr.offset as usize;
        let end = off.checked_add(len).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-PTR-BOUNDS",
                "pointer access size overflows offset",
                "keep pointer access within allocation bounds",
                Some(source),
            )
        })?;
        if end > alloc.size {
            return Err(Diagnostic::runtime_fault(
                "E-VM-PTR-BOUNDS",
                format!(
                    "pointer access [{off}..{end}) exceeds allocation size {}",
                    alloc.size
                ),
                "keep pointer dereference within allocated object bounds",
                Some(source),
            ));
        }
        let req_align = align.max(1);
        if off % req_align != 0 {
            return Err(Diagnostic::runtime_fault(
                "E-VM-PTR-ALIGN",
                format!("misaligned pointer access at offset {off} (required align {req_align})"),
                "align pointer offset to the target type alignment",
                Some(source),
            ));
        }
        Ok(off)
    }

    pub fn ptr_add(
        &self,
        ptr: PtrHandle,
        delta_bytes: i64,
        source: &SourceSpan,
    ) -> DiagnosticResult<PtrHandle> {
        let alloc = self.check_live(ptr, source)?;
        let new_off = ptr.offset.checked_add(delta_bytes).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-PTR-BOUNDS",
                "pointer arithmetic overflowed 64-bit offset",
                "keep pointer arithmetic within the same allocation",
                Some(source),
            )
        })?;
        // C11 permits forming one-past-the-end pointer (offset == alloc.size)
        if new_off < 0 || (new_off as u64) > (alloc.size as u64) {
            return Err(Diagnostic::runtime_fault(
                "E-VM-PTR-BOUNDS",
                format!(
                    "pointer arithmetic produced offset {new_off} outside [0, {}]",
                    alloc.size
                ),
                "keep pointer arithmetic within allocation bounds (up to one-past-end)",
                Some(source),
            ));
        }
        Ok(PtrHandle {
            alloc_id: ptr.alloc_id,
            offset: new_off,
            generation: ptr.generation,
        })
    }

    pub fn ptr_diff_bytes(
        &self,
        lhs: PtrHandle,
        rhs: PtrHandle,
        source: &SourceSpan,
    ) -> DiagnosticResult<i64> {
        if lhs.is_null() && rhs.is_null() {
            return Ok(0);
        }
        let _ = self.check_live(lhs, source)?;
        let _ = self.check_live(rhs, source)?;
        if lhs.alloc_id != rhs.alloc_id || lhs.generation != rhs.generation {
            return Err(Diagnostic::runtime_fault(
                "E-VM-PTR-PROVENANCE",
                "pointer subtraction or ordering across distinct allocations is disallowed",
                "only subtract or order pointers belonging to the same array/allocation",
                Some(source),
            ));
        }
        lhs.offset.checked_sub(rhs.offset).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-OVERFLOW",
                "pointer difference overflowed ptrdiff_t",
                "subtract pointers within the same bounded object",
                Some(source),
            )
        })
    }
}
