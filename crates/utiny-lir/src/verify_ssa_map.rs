use std::collections::BTreeMap;

use super::*;

/// Checks the operand shape of a [`LirInst::Map`]: the operand count must
/// match the op and the first operand (the map handle) must be a `Ptr`.
pub(super) fn check_map_operands(
    inst: &LirInst,
    def_ty: &BTreeMap<Reg, LirType>,
) -> DiagnosticResult<()> {
    let LirInst::Map { op, args, .. } = inst else {
        return Ok(());
    };
    if args.len() != op.arity() {
        return Err(err(
            "E-LIR-TYPE",
            format!(
                "map instruction takes {} operands, got {}",
                op.arity(),
                args.len()
            ),
        ));
    }
    if let Some(map) = args.first() {
        if let Some(&ty) = def_ty.get(map) {
            if ty != LirType::Ptr {
                return Err(err(
                    "E-LIR-TYPE",
                    format!("map operand %{} has type {ty:?}, expected Ptr", map.0),
                ));
            }
        }
    }
    Ok(())
}
