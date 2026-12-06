use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};

use super::allocation::AllocKind;
use super::handle::PtrHandle;
use super::store::MemoryStore;
use super::value_load::load_value_from_mem;
use super::value_store::store_value_to_mem;
use crate::v2::types::{TypeId, TypeTable};
use crate::v2::vm::VmValue;

/// Encodes a `VmValue` into a standalone little-endian byte buffer (used for C11 `union` byte view).
pub fn encode_union_field(
    table: &TypeTable,
    mem: &mut MemoryStore,
    union_size: usize,
    field_ty: TypeId,
    val: &VmValue,
    source: &SourceSpan,
) -> DiagnosticResult<(Vec<u8>, Option<PtrHandle>)> {
    let tmp = mem.alloc(union_size.max(8), 8, AllocKind::Heap, false, source)?;
    store_value_to_mem(table, mem, tmp, field_ty, val, source)?;
    let alloc = mem.get_alloc(tmp.alloc_id).expect("tmp alloc");
    let bytes = alloc.bytes[..union_size].to_vec();
    let prov = alloc.provenance.get(&0).copied();
    mem.free(tmp, source)?;
    Ok((bytes, prov))
}

/// Decodes a field of `field_ty` from a C11 `union` byte buffer + provenance (enforcing provenance!).
pub fn decode_union_field(
    table: &TypeTable,
    mem: &mut MemoryStore,
    bytes: &[u8],
    provenance: Option<PtrHandle>,
    field_ty: TypeId,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    let sz = bytes.len().max(8);
    let tmp = mem.alloc(sz, 8, AllocKind::Heap, false, source)?;
    if let Some(alloc) = mem.get_alloc_mut(tmp.alloc_id) {
        alloc.bytes[..bytes.len()].copy_from_slice(bytes);
        if let Some(h) = provenance {
            alloc.provenance.insert(0, h);
        }
    }
    let res = load_value_from_mem(table, mem, tmp, field_ty, source);
    let _ = mem.free(tmp, source);
    res
}
