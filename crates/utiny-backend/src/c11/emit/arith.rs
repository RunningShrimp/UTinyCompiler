//! Arithmetic, comparison lowering for the `c11-emit` backend (casts live
//! in `cast.rs`).
//!
//! Every rule mirrors `tests/common/lir_interp.rs` on top of
//! `utiny_core::numerics`: unsigned operands wrap, checked signed arithmetic
//! traps `E-VM-OVERFLOW` (and wraps when safety checks are off, which
//! `-fwrapv` pins for the whole unit), division guards zero and `MIN / -1`,
//! shifts guard the count exactly like `eval_int_op` (signed operand types
//! read the count sign-extended), and every float arithmetic result is
//! canonicalized because the VM never keeps a NaN payload.

use utiny_lir::{BinOpKind, CmpOpKind, LirType, UnOpKind};

use super::writer::Writer;
use crate::c11::emit::types::{
    bin_op_text, c_type, cmp_op_text, is_float, is_signed, min_signed_expr,
};
use utiny_core::diagnostic::Diagnostic;

/// The trap wording of a fault code, mirroring `runtime.rs`; unknown codes
/// degrade to a lowercase reading of the code itself. Kind texts must never
/// contain parentheses: the differential test extracts the code between the
/// last `(` and `)` of the trap line.
pub fn trap_kind(code: &str) -> String {
    match code {
        "E-VM-DIVIDE-BY-ZERO" => "integer division by zero".to_owned(),
        "E-VM-OVERFLOW" => "arithmetic overflow".to_owned(),
        "E-VM-ARRAY-BOUNDS" => "index out of bounds".to_owned(),
        "E-VM-NULL-DEREF" => "null pointer dereference".to_owned(),
        "E-VM-SHIFT-OVERFLOW" => "invalid shift amount".to_owned(),
        "E-VM-FLOAT-TO-INT" => "invalid float-to-int conversion".to_owned(),
        other => other
            .strip_prefix("E-VM-")
            .unwrap_or(other)
            .to_ascii_lowercase()
            .replace('-', " "),
    }
}

/// Emits one trap call; `exit(1)` never returns, so later lines are dead.
pub fn emit_trap(w: &mut Writer, code: &str) {
    let kind = trap_kind(code);
    w.line(&format!("utiny_trap(\"{kind}\", \"{code}\");"));
}

fn reg(r: u32) -> String {
    format!("v{r}")
}

fn canon_of(ty: LirType) -> &'static str {
    if ty == LirType::F32 {
        "utiny_canon_f32"
    } else {
        "utiny_canon_f64"
    }
}

/// Lowers a binary instruction (float ops, bool bit-ops, int wrap/checked,
/// division and shifts each take their own path).
#[allow(clippy::too_many_arguments)]
pub fn emit_binop(
    w: &mut Writer,
    fn_name: &str,
    safety: bool,
    freestanding: bool,
    dst: u32,
    op: BinOpKind,
    ty: LirType,
    lhs: u32,
    rhs: u32,
    checked: bool,
) -> Result<(), Box<Diagnostic>> {
    let unsupported_op = |what: String| crate::c11::emit::analysis::unsupported(fn_name, &what);
    let (vl, vr) = (reg(lhs), reg(rhs));
    if is_float(ty) {
        if !matches!(
            op,
            BinOpKind::Add | BinOpKind::Sub | BinOpKind::Mul | BinOpKind::Div | BinOpKind::Rem
        ) {
            return Err(unsupported_op(format!("a {op:?} on a {ty:?} value")));
        }
        emit_float_binop(w, dst, op, ty, &vl, &vr, freestanding);
        return Ok(());
    }
    if ty == LirType::Bool {
        // The interpreter computes bool And/Or/Xor on the low bit, which is
        // exactly C's `bool & bool` promotion; anything else is refused the
        // way the interpreter refuses it.
        if !matches!(op, BinOpKind::And | BinOpKind::Or | BinOpKind::Xor) {
            return Err(unsupported_op(format!("a {op:?} on a {ty:?} value")));
        }
        let sym = bin_op_text(op).unwrap_or("&");
        w.line(&format!("v{dst} = {vl} {sym} {vr};"));
        return Ok(());
    }
    match op {
        BinOpKind::Shl | BinOpKind::Shr => {
            super::shift::emit_shift(w, safety, dst, op, ty, &vl, &vr, checked)
        }
        BinOpKind::Div | BinOpKind::Rem => emit_divrem(w, dst, op, ty, &vl, &vr, safety, checked),
        _ => emit_addlike(w, dst, op, ty, &vl, &vr, safety, checked),
    }
    Ok(())
}

fn emit_float_binop(
    w: &mut Writer,
    dst: u32,
    op: BinOpKind,
    ty: LirType,
    vl: &str,
    vr: &str,
    freestanding: bool,
) {
    let canon = canon_of(ty);
    if op == BinOpKind::Rem {
        let fmod = match (ty == LirType::F32, freestanding) {
            (true, true) => "__builtin_fmodf",
            (true, false) => "fmodf",
            (false, true) => "__builtin_fmod",
            (false, false) => "fmod",
        };
        w.line(&format!("v{dst} = {canon}({fmod}({vl}, {vr}));"));
    } else {
        let sym = bin_op_text(op).unwrap_or("+");
        w.line(&format!("v{dst} = {canon}({vl} {sym} {vr});"));
    }
}

#[allow(clippy::too_many_arguments)] // one parameter per LIR instruction field
fn emit_addlike(
    w: &mut Writer,
    dst: u32,
    op: BinOpKind,
    ty: LirType,
    vl: &str,
    vr: &str,
    safety: bool,
    checked: bool,
) {
    let t = c_type(ty);
    let sym = bin_op_text(op).unwrap_or("|");
    // Only Add/Sub/Mul can overflow; bitwise And/Or/Xor never traps, whatever
    // the `checked` flag says.
    let builtin = match op {
        BinOpKind::Add if safety && checked && is_signed(ty) => Some("__builtin_add_overflow"),
        BinOpKind::Sub if safety && checked && is_signed(ty) => Some("__builtin_sub_overflow"),
        BinOpKind::Mul if safety && checked && is_signed(ty) => Some("__builtin_mul_overflow"),
        _ => None,
    };
    if let Some(builtin) = builtin {
        w.open("{");
        w.line(&format!("{t} utiny_ov;"));
        w.open(&format!("if ({builtin}({vl}, {vr}, &utiny_ov)) {{"));
        emit_trap(w, "E-VM-OVERFLOW");
        w.close("}");
        w.line(&format!("v{dst} = utiny_ov;"));
        w.close("}");
        return;
    }
    // Unsigned wrap is defined C; unchecked signed wrap is pinned by -fwrapv.
    w.line(&format!("v{dst} = ({t})({vl} {sym} {vr});"));
}

#[allow(clippy::too_many_arguments)] // one parameter per LIR instruction field
fn emit_divrem(
    w: &mut Writer,
    dst: u32,
    op: BinOpKind,
    ty: LirType,
    vl: &str,
    vr: &str,
    safety: bool,
    checked: bool,
) {
    let t = c_type(ty);
    let sym = bin_op_text(op).unwrap_or("/");
    let min_result = if op == BinOpKind::Div {
        min_signed_expr(ty).to_owned()
    } else {
        format!("({t})0")
    };
    if is_signed(ty) && safety {
        let mins = min_signed_expr(ty);
        w.open(&format!("if ({vr} == 0) {{"));
        emit_trap(w, "E-VM-DIVIDE-BY-ZERO");
        w.close("}");
        w.open(&format!("if ({vr} == -1 && {vl} == {mins}) {{"));
        if checked {
            emit_trap(w, "E-VM-OVERFLOW");
        }
        w.line(&format!("v{dst} = {min_result};"));
        w.mid("} else {");
        w.line(&format!("v{dst} = ({t})({vl} {sym} {vr});"));
        w.close("}");
        return;
    }
    // Safety off: defined fallbacks instead of traps (divisor 0 -> 0,
    // `MIN / -1` -> MIN and `MIN % -1` -> 0, matching the wrapping policy).
    w.open(&format!("if ({vr} == 0) {{"));
    w.line(&format!("v{dst} = ({t})0;"));
    if is_signed(ty) {
        let mins = min_signed_expr(ty);
        w.mid(&format!("}} else if ({vr} == -1 && {vl} == {mins}) {{"));
        w.line(&format!("v{dst} = {min_result};"));
    }
    w.mid("} else {");
    w.line(&format!("v{dst} = ({t})({vl} {sym} {vr});"));
    w.close("}");
}

#[allow(clippy::too_many_arguments)] // one parameter per LIR instruction field
pub fn emit_unop(
    w: &mut Writer,
    fn_name: &str,
    safety: bool,
    dst: u32,
    op: UnOpKind,
    ty: LirType,
    src: u32,
    checked: bool,
) -> Result<(), Box<Diagnostic>> {
    let t = c_type(ty);
    let vs = reg(src);
    if is_float(ty) {
        // The VM has no complement for a float, and `!` on a float is a
        // negation in C: another program, so it is refused instead.
        if op != UnOpKind::Neg {
            return Err(crate::c11::emit::analysis::unsupported(
                fn_name,
                &format!("a {op:?} on a {ty:?} value"),
            ));
        }
        let canon = canon_of(ty);
        w.line(&format!("v{dst} = {canon}(-{vs});"));
        return Ok(());
    }
    if ty == LirType::Bool {
        if op == UnOpKind::Not {
            w.line(&format!("v{dst} = !{vs};"));
            return Ok(());
        }
        return Err(crate::c11::emit::analysis::unsupported(
            fn_name,
            "a Neg on a Bool value",
        ));
    }
    if op == UnOpKind::Not {
        w.line(&format!("v{dst} = ({t})(~{vs});"));
        return Ok(());
    }
    if safety && checked && is_signed(ty) {
        w.open("{");
        w.line(&format!("{t} utiny_ov;"));
        w.open(&format!(
            "if (__builtin_sub_overflow(({t})0, {vs}, &utiny_ov)) {{"
        ));
        emit_trap(w, "E-VM-OVERFLOW");
        w.close("}");
        w.line(&format!("v{dst} = utiny_ov;"));
        w.close("}");
        return Ok(());
    }
    let sym = if op == UnOpKind::Neg { "-" } else { "~" };
    w.line(&format!("v{dst} = ({t})({sym}{vs});"));
    Ok(())
}

pub fn emit_cmp(w: &mut Writer, dst: u32, op: CmpOpKind, lhs: u32, rhs: u32) {
    let (vl, vr) = (reg(lhs), reg(rhs));
    let sym = cmp_op_text(op);
    w.line(&format!("v{dst} = ({vl} {sym} {vr});"));
}
