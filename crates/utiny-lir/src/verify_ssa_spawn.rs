use std::collections::BTreeMap;

use super::*;

/// Checks the operand shape of a goroutine spawn: an indirect target is an
/// opaque `Ptr` handle. A direct spawn names its function and reads only the
/// argument registers, whose types the callee signature owns outside a single
/// function's SSA form.
pub(super) fn check_spawn_operands(
    inst: &LirInst,
    def_ty: &BTreeMap<Reg, LirType>,
) -> DiagnosticResult<()> {
    let LirInst::Spawn { target, .. } = inst else {
        return Ok(());
    };
    let LirSpawnTarget::Indirect { callee, .. } = target else {
        return Ok(());
    };
    if let Some(&ty) = def_ty.get(callee) {
        if ty != LirType::Ptr {
            return Err(err(
                "E-LIR-TYPE",
                format!(
                    "goroutine spawn target %{} has type {ty:?}, expected Ptr",
                    callee.0
                ),
            ));
        }
    }
    Ok(())
}
