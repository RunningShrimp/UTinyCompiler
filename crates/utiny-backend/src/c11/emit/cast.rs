//! Cast lowering for the `c11-emit` backend.
//!
//! `FloatToInt` truncates toward zero FIRST and then range-checks the
//! truncated value (`numerics::eval_float_to_int_c11`), because the raw C
//! conversion would be undefined exactly where the VM traps
//! `E-VM-FLOAT-TO-INT`. `Bitcast` is a same-width reinterpretation: a plain C
//! cast between integers (value-identical under the module two's complement),
//! or an inline `memcpy` when a float is involved.

use utiny_lir::{CastKind, LirType};

use super::arith::emit_trap;
use super::writer::Writer;
use crate::c11::emit::types::{bits_of, c_type, is_float};
use utiny_core::diagnostic::Diagnostic;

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

/// The exact bounds of `eval_float_to_int_c11` as C double literals (all are
/// powers of two, hence exact): (min inclusive, max exclusive).
fn float_to_int_bounds(to: LirType) -> Option<(&'static str, &'static str)> {
    match to {
        LirType::I8 => Some(("-128.0", "128.0")),
        LirType::U8 => Some(("0.0", "256.0")),
        LirType::I16 => Some(("-32768.0", "32768.0")),
        LirType::U16 => Some(("0.0", "65536.0")),
        LirType::I32 => Some(("-2147483648.0", "2147483648.0")),
        LirType::U32 => Some(("0.0", "4294967296.0")),
        LirType::I64 => Some(("-9223372036854775808.0", "9223372036854775808.0")),
        LirType::U64 => Some(("0.0", "18446744073709551616.0")),
        _ => None,
    }
}

/// Lowers a cast.
#[allow(clippy::too_many_arguments)] // one parameter per LIR instruction field
pub fn emit_cast(
    w: &mut Writer,
    fn_name: &str,
    safety: bool,
    freestanding: bool,
    dst: u32,
    kind: CastKind,
    from: LirType,
    to: LirType,
    src: u32,
) -> Result<(), Box<Diagnostic>> {
    let t = c_type(to);
    let vs = reg(src);
    let unsupported = |what: String| crate::c11::emit::analysis::unsupported(fn_name, &what);
    match kind {
        CastKind::Trunc => {
            if to == LirType::Bool {
                // The interpreter narrows to bool with `bits & 1`, not `!= 0`.
                w.line(&format!("v{dst} = (((uint8_t){vs}) & 1) != 0;"));
            } else {
                w.line(&format!("v{dst} = ({t}){vs};"));
            }
        }
        CastKind::Sext if from == LirType::Bool => {
            // `sext(Bool)` widens 1 to all ones, unlike a C bool conversion.
            w.line(&format!("v{dst} = ({vs} != false) ? ({t})-1 : ({t})0;"));
        }
        CastKind::Sext | CastKind::Zext => w.line(&format!("v{dst} = ({t}){vs};")),
        CastKind::Bitcast => {
            if bits_of(from) != bits_of(to) {
                return Err(unsupported(format!(
                    "a Bitcast between different widths ({from:?} -> {to:?})"
                )));
            }
            emit_bitcast(w, dst, from, to, &vs);
        }
        CastKind::IntToFloat | CastKind::FloatToFloat => {
            // The VM canonicalizes these results too (no NaN survives).
            let canon = canon_of(to);
            w.line(&format!("v{dst} = {canon}(({t}){vs});"));
        }
        CastKind::FloatToInt => {
            let Some((min_f, max_f)) = float_to_int_bounds(to) else {
                return Err(unsupported(format!(
                    "a FloatToInt to a non-integer type ({to:?})"
                )));
            };
            emit_float_to_int(w, dst, t, &vs, (min_f, max_f), safety, freestanding);
        }
    }
    Ok(())
}

fn emit_bitcast(w: &mut Writer, dst: u32, from: LirType, to: LirType, vs: &str) {
    let t = c_type(to);
    if !is_float(from) && !is_float(to) {
        w.line(&format!("v{dst} = ({t}){vs};"));
        return;
    }
    let width = bits_of(from) / 8;
    w.open("{");
    if is_float(to) {
        w.line(&format!("{t} utiny_bc;"));
        w.line(&format!("memcpy(&utiny_bc, &{vs}, {width});"));
        w.line(&format!("v{dst} = utiny_bc;"));
    } else {
        let ut = if width == 4 { "uint32_t" } else { "uint64_t" };
        w.line(&format!("{ut} utiny_bc;"));
        w.line(&format!("memcpy(&utiny_bc, &{vs}, {width});"));
        w.line(&format!("v{dst} = ({t})utiny_bc;"));
    }
    w.close("}");
}

fn emit_float_to_int(
    w: &mut Writer,
    dst: u32,
    t: &str,
    vs: &str,
    bounds: (&str, &str),
    safety: bool,
    freestanding: bool,
) {
    let (min_f, max_f) = bounds;
    // The f32 -> f64 widening is exact, matching the interpreter's
    // `f64::from(f32::from_bits(..))`; `min_f`/`max_f` are the exact bounds
    // of the target type.
    let trunc_fn = if freestanding {
        "__builtin_trunc"
    } else {
        "trunc"
    };
    let isfinite_fn = if freestanding {
        "__builtin_isfinite"
    } else {
        "isfinite"
    };
    w.open("{");
    w.line(&format!("double utiny_fv = (double){vs};"));
    w.line(&format!("double utiny_tr = {trunc_fn}(utiny_fv);"));
    let in_range = format!("utiny_tr >= {min_f} && utiny_tr < {max_f}");
    if safety {
        w.open(&format!(
            "if (!{isfinite_fn}(utiny_fv) || !({in_range})) {{"
        ));
        emit_trap(w, "E-VM-FLOAT-TO-INT");
        w.close("}");
        w.line(&format!("v{dst} = ({t})utiny_tr;"));
    } else {
        // Defined fallback: a non-finite or out-of-range value yields 0.
        w.line(&format!(
            "v{dst} = ({isfinite_fn}(utiny_fv) && ({in_range})) ? ({t})utiny_tr : ({t})0;"
        ));
    }
    w.close("}");
}
