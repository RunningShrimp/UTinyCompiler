use std::collections::BTreeMap;

use super::*;

/// Checks the operand shape of a select: every channel is an opaque `Ptr`
/// handle, a sent value matches its declared type, and a receive case's
/// destination and `ok` locals are `Ptr` addresses. The chosen index is an
/// `I64`.
pub(super) fn check_select_operands(
    inst: &LirInst,
    def_ty: &BTreeMap<Reg, LirType>,
) -> DiagnosticResult<()> {
    let LirInst::Select { dst, cases, .. } = inst else {
        return Ok(());
    };
    let want = |reg: Reg, ty: LirType, what: &str| -> DiagnosticResult<()> {
        match def_ty.get(&reg) {
            Some(&actual) if actual == ty => Ok(()),
            Some(&actual) => Err(err(
                "E-LIR-TYPE",
                format!(
                    "select {what} %{} has type {actual:?}, expected {ty:?}",
                    reg.0
                ),
            )),
            None => Err(err(
                "E-LIR-TYPE",
                format!("select {what} %{} is not defined", reg.0),
            )),
        }
    };
    for case in cases {
        match case {
            LirSelectCase::Send {
                chan,
                value,
                value_ty,
            } => {
                want(*chan, LirType::Ptr, "channel")?;
                want(*value, *value_ty, "send value")?;
            }
            LirSelectCase::Recv { chan, dst, ok, .. } => {
                want(*chan, LirType::Ptr, "channel")?;
                if let Some(dst) = dst {
                    want(*dst, LirType::Ptr, "receive destination local")?;
                }
                if let Some(ok) = ok {
                    want(*ok, LirType::Ptr, "receive ok local")?;
                }
            }
        }
    }
    want(*dst, LirType::I64, "index result")
}
