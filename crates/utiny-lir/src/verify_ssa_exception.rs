use std::collections::BTreeMap;

use super::*;

/// Checks the operand shape of a [`LirInst::Exception`]: the operand count must
/// match the op, a throw value must have the op's value type, and the register
/// a catch defines must carry that type too.
pub(super) fn check_exception_operands(
    inst: &LirInst,
    def_ty: &BTreeMap<Reg, LirType>,
) -> DiagnosticResult<()> {
    let LirInst::Exception { dst, op, args } = inst else {
        return Ok(());
    };
    if args.len() != op.arity() {
        return Err(err(
            "E-LIR-TYPE",
            format!(
                "exception instruction takes {} operands, got {}",
                op.arity(),
                args.len()
            ),
        ));
    }
    if let LirExceptionOp::Throw { value } = op {
        if let Some(v) = args.first() {
            if let Some(&ty) = def_ty.get(v) {
                if ty != *value {
                    return Err(err(
                        "E-LIR-TYPE",
                        format!("throw value %{} has type {ty:?}, expected {value:?}", v.0),
                    ));
                }
            }
        }
    }
    if let (LirExceptionOp::Catch { value }, Some(d)) = (op, dst) {
        if let Some(&ty) = def_ty.get(d) {
            if ty != *value {
                return Err(err(
                    "E-LIR-TYPE",
                    format!("caught value %{} has type {ty:?}, expected {value:?}", d.0),
                ));
            }
        }
    }
    Ok(())
}
