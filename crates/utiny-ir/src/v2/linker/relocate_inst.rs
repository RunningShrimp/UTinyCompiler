use super::*;

use super::imports::ResolvedImportTarget;
use super::relocate_call::relocate_call;
use super::relocate_concurrency::relocate_concurrency;
use super::relocate_memory::relocate_memory;
use super::relocate_numeric::relocate_numeric;
use super::relocate_runtime::relocate_runtime;
use super::relocate_value::relocate_value;

pub(super) fn relocate_inst(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
    fremap: &[usize],
    imp_res: &[ResolvedImportTarget],
    itable_base: usize,
) -> InstructionV2 {
    if let Some(out) = relocate_value(inst, &rt, fremap) {
        return out;
    }
    if let Some(out) = relocate_memory(inst, &rt) {
        return out;
    }
    if let Some(out) = relocate_numeric(inst, &rt) {
        return out;
    }
    if let Some(out) = relocate_call(inst, &rt, fremap, imp_res, itable_base) {
        return out;
    }
    if let Some(out) = relocate_concurrency(inst, &rt, fremap) {
        return out;
    }
    if let Some(out) = relocate_runtime(inst, &rt) {
        return out;
    }
    inst.clone()
}
