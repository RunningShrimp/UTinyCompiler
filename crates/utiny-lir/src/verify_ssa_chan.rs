use std::collections::BTreeMap;

use super::*;

/// Checks the operand shape of a [`LirInst::Chan`]: the operand count must
/// match the op, the first operand (the channel handle) must be a `Ptr`, and a
/// send's value must have the channel's element type.
pub(super) fn check_chan_operands(
    inst: &LirInst,
    def_ty: &BTreeMap<Reg, LirType>,
) -> DiagnosticResult<()> {
    let LirInst::Chan { op, args, .. } = inst else {
        return Ok(());
    };
    if args.len() != op.arity() {
        return Err(err(
            "E-LIR-TYPE",
            format!(
                "channel instruction takes {} operands, got {}",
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
    match op {
        LirChanOp::Make { .. } => {
            if let Some(cap) = args.first() {
                if let Some(&ty) = def_ty.get(cap) {
                    if !is_int(ty) {
                        return Err(err(
                            "E-LIR-TYPE",
                            format!("channel capacity %{} must be an integer, got {ty:?}", cap.0),
                        ));
                    }
                }
            }
        }
        _ => {
            if let Some(chan) = args.first() {
                want(chan, LirType::Ptr, "channel handle")?;
            }
        }
    }
    if let LirChanOp::Send { elem } = op {
        if let Some(value) = args.get(1) {
            want(value, *elem, "channel send value")?;
        }
    }
    Ok(())
}

fn is_int(ty: LirType) -> bool {
    matches!(
        ty,
        LirType::I8
            | LirType::I16
            | LirType::I32
            | LirType::I64
            | LirType::U8
            | LirType::U16
            | LirType::U32
            | LirType::U64
    )
}
