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

/// Checks the operand shapes of a [`LirInst::Slice`]: the source operands are
/// slice handles, indices are integers and the stored/appended value matches
/// the element type named by the op.
pub(super) fn check_slice_operands(
    inst: &LirInst,
    def_ty: &BTreeMap<Reg, LirType>,
) -> DiagnosticResult<()> {
    let LirInst::Slice { op, args, .. } = inst else {
        return Ok(());
    };
    if args.len() != op.arity() {
        return Err(err(
            "E-LIR-TYPE",
            format!(
                "slice instruction takes {} operands, got {}",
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
        LirSliceOp::Make { .. } => {
            for r in args {
                want_int(r, "slice make")?;
            }
        }
        LirSliceOp::Sub { .. } => {
            want(&args[0], LirType::Slice, "slice sub source")?;
            for r in &args[1..] {
                want_int(r, "slice sub index")?;
            }
        }
        LirSliceOp::Len | LirSliceOp::Cap => {
            want(&args[0], LirType::Slice, "slice length/capacity")?;
        }
        LirSliceOp::Get { elem } => {
            want(&args[0], LirType::Slice, "slice get source")?;
            want_int(&args[1], "slice get index")?;
            let _ = elem;
        }
        LirSliceOp::Set { elem } => {
            want(&args[0], LirType::Slice, "slice set target")?;
            want_int(&args[1], "slice set index")?;
            want(&args[2], *elem, "slice set value")?;
        }
        LirSliceOp::Append { elem } => {
            want(&args[0], LirType::Slice, "slice append target")?;
            want(&args[1], *elem, "slice append value")?;
        }
        LirSliceOp::Copy => {
            want(&args[0], LirType::Slice, "slice copy destination")?;
            want(&args[1], LirType::Slice, "slice copy source")?;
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
