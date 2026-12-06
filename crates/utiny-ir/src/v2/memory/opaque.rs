use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};

use super::handle::PtrHandle;
use super::store::MemoryStore;
use crate::v2::vm::VmValue;

impl MemoryStore {
    pub fn write_opaque_value(
        &mut self,
        ptr: PtrHandle,
        size: usize,
        val: VmValue,
        source: &SourceSpan,
    ) -> DiagnosticResult<()> {
        let off = self.check_access(ptr, size, 8, true, source)?;
        let alloc = &mut self.allocs[(ptr.alloc_id - 1) as usize];
        let end = off + size;
        for b in &mut alloc.bytes[off..end] {
            *b = 0x5A;
        }
        alloc.provenance.retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .func_provenance
            .retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .value_provenance
            .retain(|&k, (sz, _)| k + *sz <= off || k >= end);
        alloc.value_provenance.insert(off, (size, val));
        Ok(())
    }

    pub fn read_opaque_value(
        &self,
        ptr: PtrHandle,
        size: usize,
        default_zero: VmValue,
        source: &SourceSpan,
    ) -> DiagnosticResult<VmValue> {
        let off = self.check_access(ptr, size, 8, false, source)?;
        let alloc = &self.allocs[(ptr.alloc_id - 1) as usize];
        if let Some((sz, val)) = alloc.value_provenance.get(&off) {
            if *sz == size {
                return Ok(val.clone());
            }
        }
        if alloc.bytes[off..off + size].iter().all(|&b| b == 0) {
            return Ok(default_zero);
        }
        Err(Diagnostic::runtime_fault(
            "E-VM-PTR-PROVENANCE",
            "attempted to load a reference value without valid provenance",
            "do not forge map/closure/interface handles from raw bytes",
            Some(source),
        ))
    }
}
