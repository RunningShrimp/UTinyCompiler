use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};

use super::handle::PtrHandle;
use super::store::MemoryStore;

impl MemoryStore {
    pub fn read_raw(
        &self,
        ptr: PtrHandle,
        len: usize,
        align: usize,
        source: &SourceSpan,
    ) -> DiagnosticResult<&[u8]> {
        let off = self.check_access(ptr, len, align, false, source)?;
        Ok(&self.allocs[(ptr.alloc_id - 1) as usize].bytes[off..off + len])
    }

    pub fn write_raw(
        &mut self,
        ptr: PtrHandle,
        data: &[u8],
        align: usize,
        source: &SourceSpan,
    ) -> DiagnosticResult<()> {
        let off = self.check_access(ptr, data.len(), align, true, source)?;
        let alloc = &mut self.allocs[(ptr.alloc_id - 1) as usize];
        alloc.bytes[off..off + data.len()].copy_from_slice(data);
        // Clear overwritten provenance entries
        let end = off + data.len();
        alloc.provenance.retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .func_provenance
            .retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .value_provenance
            .retain(|&k, (sz, _)| k + *sz <= off || k >= end);
        Ok(())
    }

    pub fn read_ptr_handle(
        &self,
        ptr: PtrHandle,
        source: &SourceSpan,
    ) -> DiagnosticResult<PtrHandle> {
        let off = self.check_access(ptr, 8, 8, false, source)?;
        let alloc = &self.allocs[(ptr.alloc_id - 1) as usize];
        if let Some(&handle) = alloc.provenance.get(&off) {
            return Ok(handle);
        }
        if alloc.bytes[off..off + 8].iter().all(|&b| b == 0) {
            return Ok(PtrHandle::null());
        }
        Err(Diagnostic::runtime_fault(
            "E-VM-PTR-PROVENANCE",
            "attempted to load a pointer from bytes without valid pointer provenance",
            "do not forge pointers from raw integers or union bit-punning",
            Some(source),
        ))
    }

    pub fn write_ptr_handle(
        &mut self,
        ptr: PtrHandle,
        handle: PtrHandle,
        source: &SourceSpan,
    ) -> DiagnosticResult<()> {
        let off = self.check_access(ptr, 8, 8, true, source)?;
        let alloc = &mut self.allocs[(ptr.alloc_id - 1) as usize];
        // Deterministic encoding: alloc_id (zero for null, nonzero deterministic tag otherwise)
        let encoded = if handle.is_null() {
            0_u64.to_le_bytes()
        } else {
            (handle.alloc_id ^ ((handle.offset as u64).rotate_left(17))).to_le_bytes()
        };
        alloc.bytes[off..off + 8].copy_from_slice(&encoded);
        let end = off + 8;
        alloc.provenance.retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .func_provenance
            .retain(|&k, _| k + 8 <= off || k >= end);
        alloc.provenance.insert(off, handle);
        Ok(())
    }

    pub fn read_func_ptr(
        &self,
        ptr: PtrHandle,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<usize>> {
        let off = self.check_access(ptr, 8, 8, false, source)?;
        let alloc = &self.allocs[(ptr.alloc_id - 1) as usize];
        if let Some(&fidx) = alloc.func_provenance.get(&off) {
            return Ok(fidx);
        }
        if alloc.bytes[off..off + 8].iter().all(|&b| b == 0) {
            return Ok(None);
        }
        Err(Diagnostic::runtime_fault(
            "E-VM-PTR-PROVENANCE",
            "attempted to load a function pointer without valid provenance",
            "assign a valid function or NULL to function pointers",
            Some(source),
        ))
    }

    pub fn write_func_ptr(
        &mut self,
        ptr: PtrHandle,
        fidx: Option<usize>,
        source: &SourceSpan,
    ) -> DiagnosticResult<()> {
        let off = self.check_access(ptr, 8, 8, true, source)?;
        let alloc = &mut self.allocs[(ptr.alloc_id - 1) as usize];
        let tag = fidx.map_or(0_u64, |i| (i as u64) + 1);
        alloc.bytes[off..off + 8].copy_from_slice(&tag.to_le_bytes());
        let end = off + 8;
        alloc.provenance.retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .func_provenance
            .retain(|&k, _| k + 8 <= off || k >= end);
        alloc.func_provenance.insert(off, fidx);
        Ok(())
    }
}
