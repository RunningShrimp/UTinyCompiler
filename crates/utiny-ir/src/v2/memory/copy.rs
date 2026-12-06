use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};

use super::handle::PtrHandle;
use super::store::MemoryStore;
use crate::v2::vm::VmValue;

impl MemoryStore {
    pub fn copy_within_or_between(
        &mut self,
        dst: PtrHandle,
        src: PtrHandle,
        len: usize,
        source: &SourceSpan,
    ) -> DiagnosticResult<()> {
        if len == 0 {
            return Ok(());
        }
        let src_off = self.check_access(src, len, 1, false, source)?;
        let dst_off = self.check_access(dst, len, 1, true, source)?;
        let src_alloc = &self.allocs[(src.alloc_id - 1) as usize];
        let copied_bytes = src_alloc.bytes[src_off..src_off + len].to_vec();
        let copied_prov: Vec<(usize, PtrHandle)> = src_alloc
            .provenance
            .range(src_off..src_off + len)
            .filter(|&(&k, _)| k + 8 <= src_off + len)
            .map(|(&k, &v)| (k - src_off, v))
            .collect();
        let copied_fprov: Vec<(usize, Option<usize>)> = src_alloc
            .func_provenance
            .range(src_off..src_off + len)
            .filter(|&(&k, _)| k + 8 <= src_off + len)
            .map(|(&k, &v)| (k - src_off, v))
            .collect();
        let copied_vprov: Vec<(usize, (usize, VmValue))> = src_alloc
            .value_provenance
            .range(src_off..src_off + len)
            .filter(|&(&k, (sz, _))| k + *sz <= src_off + len)
            .map(|(&k, v)| (k - src_off, v.clone()))
            .collect();

        let dst_alloc = &mut self.allocs[(dst.alloc_id - 1) as usize];
        dst_alloc.bytes[dst_off..dst_off + len].copy_from_slice(&copied_bytes);
        let dst_end = dst_off + len;
        dst_alloc
            .provenance
            .retain(|&k, _| k + 8 <= dst_off || k >= dst_end);
        dst_alloc
            .func_provenance
            .retain(|&k, _| k + 8 <= dst_off || k >= dst_end);
        dst_alloc
            .value_provenance
            .retain(|&k, (sz, _)| k + *sz <= dst_off || k >= dst_end);
        for (rel, handle) in copied_prov {
            dst_alloc.provenance.insert(dst_off + rel, handle);
        }
        for (rel, fidx) in copied_fprov {
            dst_alloc.func_provenance.insert(dst_off + rel, fidx);
        }
        for (rel, val) in copied_vprov {
            dst_alloc.value_provenance.insert(dst_off + rel, val);
        }
        Ok(())
    }
}
