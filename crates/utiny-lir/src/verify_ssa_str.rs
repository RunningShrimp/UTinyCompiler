use std::collections::BTreeMap;

use super::*;

/// Checks the operand shapes of a [`LirInst::Str`]: the string source is a
/// `Dyn` handle (the LIR string representation) and indices are integers.
pub(super) fn check_string_operands(
    inst: &LirInst,
    def_ty: &BTreeMap<Reg, LirType>,
) -> DiagnosticResult<()> {
    let LirInst::Str { op, args, .. } = inst else {
        return Ok(());
    };
    if args.len() != op.arity() {
        return Err(err(
            "E-LIR-TYPE",
            format!(
                "string instruction takes {} operands, got {}",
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
    let want_int = |r: &Reg, what: &str| -> DiagnosticResult<()> {
        match def_ty.get(r) {
            Some(&ty) if is_int(ty) => Ok(()),
            Some(&ty) => Err(err(
                "E-LIR-TYPE",
                format!("{what} operand %{} must be an integer, got {ty:?}", r.0),
            )),
            None => Ok(()),
        }
    };
    match op {
        LirStrOp::Len => want(&args[0], LirType::Dyn, "string length")?,
        LirStrOp::FromBytes => want(&args[0], LirType::Slice, "bytes to string source")?,
        LirStrOp::Index => {
            want(&args[0], LirType::Dyn, "string index source")?;
            want_int(&args[1], "string index")?;
        }
        LirStrOp::Slice => {
            want(&args[0], LirType::Dyn, "string slice source")?;
            want_int(&args[1], "string slice low")?;
            want_int(&args[2], "string slice high")?;
        }
        LirStrOp::Concat => {
            want(&args[0], LirType::Dyn, "string concat lhs")?;
            want(&args[1], LirType::Dyn, "string concat rhs")?;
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
