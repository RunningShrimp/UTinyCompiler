use std::collections::BTreeMap;

use super::*;

/// Checks that every operand a dynamic-value instruction consumes is a `Dyn`
/// register. Boxing is the only instruction that consumes a concrete value.
pub(super) fn check_dyn_operands(
    inst: &LirInst,
    def_ty: &BTreeMap<Reg, LirType>,
) -> DiagnosticResult<()> {
    let operands: Vec<Reg> = match inst {
        LirInst::DynUnbox { src, .. } | LirInst::DynUnary { src, .. } => vec![*src],
        LirInst::DynBinary { lhs, rhs, .. } => vec![*lhs, *rhs],
        LirInst::DynContainer { args, .. } => args.clone(),
        _ => return Ok(()),
    };
    for r in operands {
        if let Some(&ty) = def_ty.get(&r) {
            if ty != LirType::Dyn {
                return Err(err(
                    "E-LIR-TYPE",
                    format!("dynamic operand %{} has type {ty:?}, expected Dyn", r.0),
                ));
            }
        }
    }
    Ok(())
}
