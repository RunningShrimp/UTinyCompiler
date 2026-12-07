use std::collections::BTreeMap;

use super::*;

/// Checks the operand shape of call-like instructions: the captured
/// environment, the indirect callee and the deferred thunk are `Ptr` handles.
pub(super) fn check_call_operands(
    inst: &LirInst,
    def_ty: &BTreeMap<Reg, LirType>,
) -> DiagnosticResult<()> {
    let checked = match inst {
        LirInst::MakeClosure { env: Some(env), .. } => *env,
        LirInst::CallIndirect { callee, .. } => *callee,
        LirInst::DeferPush { thunk, .. } => *thunk,
        _ => return Ok(()),
    };
    if let Some(&ty) = def_ty.get(&checked) {
        if ty != LirType::Ptr {
            return Err(err(
                "E-LIR-TYPE",
                format!("call operand %{} has type {ty:?}, expected Ptr", checked.0),
            ));
        }
    }
    Ok(())
}
