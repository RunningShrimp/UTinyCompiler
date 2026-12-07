use std::collections::BTreeMap;

use super::*;

/// Checks the operand shape of a [`LirInst::Interface`]: the operand count
/// must match the op, the receiver is a `Ptr` handle, and an interface call's
/// explicit arguments agree with the method signature embedded in the op.
pub(super) fn check_interface_operands(
    inst: &LirInst,
    def_ty: &BTreeMap<Reg, LirType>,
) -> DiagnosticResult<()> {
    let LirInst::Interface { op, args, .. } = inst else {
        return Ok(());
    };
    if args.len() != op.arity() {
        return Err(err(
            "E-LIR-TYPE",
            format!(
                "interface instruction takes {} operands, got {}",
                op.arity(),
                args.len()
            ),
        ));
    }
    let want = |r: &Reg, expected: LirType, what: &str| -> DiagnosticResult<()> {
        match def_ty.get(r) {
            Some(&ty) if ty == expected => Ok(()),
            Some(&ty) => Err(err(
                "E-LIR-TYPE",
                format!(
                    "{what} operand %{} has type {ty:?}, expected {expected:?}",
                    r.0
                ),
            )),
            None => Ok(()),
        }
    };
    // Make takes the payload, not a handle: its operand may be any scalar.
    if !matches!(op, LirInterfaceOp::Make { .. }) {
        if let Some(receiver) = args.first() {
            want(receiver, LirType::Ptr, "interface handle")?;
        }
    }
    if let LirInterfaceOp::Call { method, .. } = op {
        for (i, (arg, ty)) in args[1..].iter().zip(method.params.iter()).enumerate() {
            want(arg, *ty, &format!("interface call argument {i}"))?;
        }
    }
    Ok(())
}
