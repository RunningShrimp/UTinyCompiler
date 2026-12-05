//! Shift lowering for the `c11-emit` backend.
//!
//! Follows `numerics::eval_int_op` exactly: the count of a signed operand
//! type is sign-extended (so a negative count faults), unsigned types read
//! the raw bits (a U64 count with bit 63 set reads as negative), and the
//! fault family follows the policy implied by the operand type and the
//! `checked` flag — `C11SignedChecked`/`C11UnsignedWrap` report
//! `E-VM-SHIFT-OVERFLOW`, unchecked signed types report `E-VM-NEGATIVE-SHIFT`
//! and fill beyond the width, checked signed left shifts additionally guard
//! `E-VM-OVERFLOW`. With safety checks off, any out-of-range count yields 0
//! instead of trapping (the C shifts would be undefined there).

use utiny_lir::{BinOpKind, LirType};

use super::arith::emit_trap;
use super::writer::Writer;
use crate::c11::emit::types::{bits_of, c_type, is_signed, max_signed_expr};

/// Lowers a shift.
#[allow(clippy::too_many_arguments)] // one parameter per LIR instruction field
pub fn emit_shift(
    w: &mut Writer,
    safety: bool,
    dst: u32,
    op: BinOpKind,
    ty: LirType,
    vl: &str,
    vr: &str,
    checked: bool,
) {
    let width = u64::from(bits_of(ty));
    let t = c_type(ty);
    let is_shl = op == BinOpKind::Shl;
    if !safety {
        let shift = if is_shl {
            format!("({t})((uint64_t){vl} << utiny_sc)")
        } else if is_signed(ty) {
            format!("({t})((int64_t){vl} >> utiny_sc)")
        } else {
            format!("({t})((uint64_t){vl} >> utiny_sc)")
        };
        w.open("{");
        w.line(&format!("int64_t utiny_sc = (int64_t){vr};"));
        w.open(&format!("if (utiny_sc < 0 || utiny_sc >= {width}) {{"));
        w.line(&format!("v{dst} = ({t})0;"));
        w.mid("} else {");
        w.line(&format!("v{dst} = {shift};"));
        w.close("}");
        w.close("}");
        return;
    }
    w.open("{");
    if is_signed(ty) {
        emit_signed_shift(w, dst, ty, t, vl, vr, width, is_shl, checked);
    } else {
        w.line(&format!("uint64_t utiny_sc = (uint64_t){vr};"));
        w.open(&format!(
            "if ((int64_t)utiny_sc < 0 || utiny_sc >= {width}) {{"
        ));
        emit_trap(w, "E-VM-SHIFT-OVERFLOW");
        w.close("}");
        let sym = if is_shl { "<<" } else { ">>" };
        w.line(&format!("v{dst} = ({t})((uint64_t){vl} {sym} utiny_sc);"));
    }
    w.close("}");
}

/// The signed-operand branch: negative count, over-wide count, then the
/// (possibly overflow-checked) shift itself.
#[allow(clippy::too_many_arguments)] // one parameter per LIR instruction field
fn emit_signed_shift(
    w: &mut Writer,
    dst: u32,
    ty: LirType,
    t: &str,
    vl: &str,
    vr: &str,
    width: u64,
    is_shl: bool,
    checked: bool,
) {
    w.line(&format!("int64_t utiny_sc = (int64_t){vr};"));
    let negative_code = if checked {
        "E-VM-SHIFT-OVERFLOW"
    } else {
        "E-VM-NEGATIVE-SHIFT"
    };
    w.open("if (utiny_sc < 0) {");
    emit_trap(w, negative_code);
    w.close("}");
    w.open(&format!("if (utiny_sc >= {width}) {{"));
    if checked {
        emit_trap(w, "E-VM-SHIFT-OVERFLOW");
    } else {
        // GoWrapping beyond the width: 0, except an arithmetic shift of a
        // negative value fills with ones.
        let fill = if is_shl {
            format!("({t})0")
        } else {
            format!("(({vl} < 0) ? ({t})-1 : ({t})0)")
        };
        w.line(&format!("v{dst} = {fill};"));
    }
    w.mid("} else {");
    if is_shl && checked {
        // sv >= 0 and sv <= MAX >> sc implies the shifted value fits, so the
        // C left shift is defined; MAX >> sc is exact because MAX is 2^(n-1)-1.
        let maxs = max_signed_expr(ty);
        w.open(&format!(
            "if ((int64_t){vl} < 0 || (int64_t){vl} > ({maxs} >> utiny_sc)) {{"
        ));
        emit_trap(w, "E-VM-OVERFLOW");
        w.close("}");
        w.line(&format!("v{dst} = ({t})((int64_t){vl} << utiny_sc);"));
    } else if is_shl {
        // Unsigned math: a signed left shift of a negative value is C
        // undefined behaviour, and the interpreter shifts masked bits anyway.
        w.line(&format!("v{dst} = ({t})((uint64_t){vl} << utiny_sc);"));
    } else {
        w.line(&format!("v{dst} = ({t})((int64_t){vl} >> utiny_sc);"));
    }
    w.close("}");
}
