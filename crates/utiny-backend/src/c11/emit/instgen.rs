//! Per-instruction lowering for the `c11-emit` backend (everything that is
//! not arithmetic/comparison/cast, which lives in `arith.rs`, nor a call,
//! which lives in `call.rs`).
//!
//! Memory rules mirror the VM: a fixed-size alloca is a function-scope
//! `_Alignas(16)` array whose bytes are zeroed with `memset` at the position
//! of the instruction (the VM hands out fresh zeroed memory on every
//! execution, e.g. every loop iteration); a runtime-sized alloca is a
//! zero-filled `calloc` block tracked on a per-invocation list; a null
//! address traps `E-VM-NULL-DEREF`; `Gep` wraps through `uintptr_t`.

use std::collections::BTreeMap;

use utiny_lir::{LirInst, LirType, Reg};

use super::arith::{emit_binop, emit_cmp, emit_trap, emit_unop};
use super::call::emit_call;
use super::cast::emit_cast;
use super::fnctx::{AllocaKind, FuncCtx};
use super::writer::Writer;
use crate::c11::emit::analysis::unsupported;
use crate::c11::emit::types::{c_type, is_signed, mask_bits, sext_bits};
use utiny_core::diagnostic::Diagnostic;

fn reg(r: u32) -> String {
    format!("v{r}")
}

/// The C spelling of an integer constant for `ty`, decimal, masking first.
fn const_int_text(ty: LirType, bits: u64) -> String {
    let masked = mask_bits(ty, bits);
    if is_signed(ty) {
        let v = sext_bits(ty, bits);
        if ty == LirType::I64 && v == i64::MIN {
            return "(int64_t)(-9223372036854775807LL - 1)".to_owned();
        }
        let suffix = if ty == LirType::I64 { "LL" } else { "" };
        return format!("({}){}{}", c_type(ty), v, suffix);
    }
    let suffix = match ty {
        LirType::U64 => "ULL",
        LirType::U32 => "u",
        _ => "",
    };
    format!("({}){}{}", c_type(ty), masked, suffix)
}

/// Lowers one non-terminator instruction into the current block.
pub fn emit_inst(
    w: &mut Writer,
    fn_name: &str,
    ctx: &FuncCtx,
    index: &BTreeMap<&str, usize>,
    safety: bool,
    inst: &LirInst,
) -> Result<(), Box<Diagnostic>> {
    match inst {
        LirInst::ConstInt { .. } | LirInst::ConstBool { .. } | LirInst::ConstFloat { .. } => {
            emit_const(w, inst);
        }
        LirInst::BinOp {
            dst,
            op,
            ty,
            lhs,
            rhs,
            checked,
        } => {
            emit_binop(w, fn_name, safety, dst.0, *op, *ty, lhs.0, rhs.0, *checked)?;
        }
        LirInst::UnOp {
            dst,
            op,
            ty,
            src,
            checked,
        } => emit_unop(w, fn_name, safety, dst.0, *op, *ty, src.0, *checked)?,
        LirInst::Cmp {
            dst, op, lhs, rhs, ..
        } => emit_cmp(w, dst.0, *op, lhs.0, rhs.0),
        LirInst::Cast {
            dst,
            kind,
            from,
            to,
            src,
        } => emit_cast(w, fn_name, safety, dst.0, *kind, *from, *to, src.0)?,
        LirInst::Gep { .. }
        | LirInst::PtrDiff { .. }
        | LirInst::Load { .. }
        | LirInst::Store { .. } => emit_memory(w, safety, inst),
        LirInst::Alloca { dst, size, count } => {
            emit_alloca(w, ctx, safety, fn_name, *dst, *size, *count)?;
        }
        LirInst::Call {
            dst, callee, args, ..
        } => emit_call(w, fn_name, ctx, index, dst.as_ref(), callee, args)?,
        // Phi resolution is emitted at the head of the block by `funcgen`;
        // a phi is a no-op at its own position.
        LirInst::Phi { .. } => {}
        // The pre-scan already refuses dynamic values; keep the generator from
        // silently skipping one if that check ever stops running first.
        LirInst::ConstDyn { .. } => {
            return Err(unsupported(
                fn_name,
                "a dynamic-value constant (ConstDyn); dynamic values are outside the c11-emit subset",
            ));
        }
        LirInst::ConstFunc { .. } => {
            return Err(unsupported(
                fn_name,
                "a function pointer constant (ConstFunc); function values are outside the c11-emit subset",
            ));
        }
        LirInst::MakeClosure { .. } | LirInst::CallIndirect { .. } => {
            return Err(unsupported(
                fn_name,
                "a closure or indirect call; function values are outside the c11-emit subset",
            ));
        }
        LirInst::Interface { .. } | LirInst::Chan { .. } | LirInst::Spawn { .. } => {
            return Err(unsupported(
                fn_name,
                "an interface, channel or goroutine instruction; the native runtime is outside the c11-emit subset",
            ));
        }
        LirInst::DynBox { .. }
        | LirInst::DynUnbox { .. }
        | LirInst::DynUnary { .. }
        | LirInst::DynBinary { .. }
        | LirInst::DynContainer { .. } => {
            return Err(unsupported(
                fn_name,
                "a dynamic-value instruction; dynamic values are outside the c11-emit subset",
            ));
        }
        LirInst::Slice { .. } => {
            return Err(unsupported(
                fn_name,
                "a slice instruction; the native slice runtime is outside the c11-emit subset",
            ));
        }
        LirInst::Map { .. } => {
            return Err(unsupported(
                fn_name,
                "a map instruction; the native map runtime is outside the c11-emit subset",
            ));
        }
        LirInst::Str { .. } => {
            return Err(unsupported(
                fn_name,
                "a string instruction; the native string runtime is outside the c11-emit subset",
            ));
        }
    }
    Ok(())
}

/// A constant instruction; `emit_inst` sends the three constant forms here
/// and nothing else, so a form that is not one of them would be skipped.
fn emit_const(w: &mut Writer, inst: &LirInst) {
    if let LirInst::ConstInt { dst, ty, bits } = inst {
        w.line(&format!("v{} = {};", dst.0, const_int_text(*ty, *bits)));
    } else if let LirInst::ConstBool { dst, value } = inst {
        let v = if *value { "true" } else { "false" };
        w.line(&format!("v{} = {v};", dst.0));
    } else if let LirInst::ConstFloat { dst, ty, bits } = inst {
        let helper = if *ty == LirType::F32 {
            format!("utiny_f32_bits(0x{:08x}u)", *bits as u32)
        } else {
            format!("utiny_f64_bits(0x{bits:016x}ULL)")
        };
        w.line(&format!("v{} = {helper};", dst.0));
    }
}

/// Address formation and memory access; `emit_inst` sends the four memory
/// forms here and nothing else.
fn emit_memory(w: &mut Writer, safety: bool, inst: &LirInst) {
    if let LirInst::Gep {
        dst,
        base,
        index,
        scale,
    } = inst
    {
        emit_gep(w, dst.0, base.0, index.0, *scale);
    } else if let LirInst::PtrDiff {
        dst,
        ty,
        lhs,
        rhs,
        scale,
    } = inst
    {
        emit_ptr_diff(w, dst.0, *ty, lhs.0, rhs.0, *scale);
    } else if let LirInst::Load { dst, ty, addr } = inst {
        emit_load(w, safety, dst.0, *ty, addr.0);
    } else if let LirInst::Store { ty, addr, src } = inst {
        emit_store(w, safety, *ty, addr.0, src.0);
    }
}

fn emit_gep(w: &mut Writer, dst: u32, base: u32, index: u32, scale: u64) {
    // Converting the index to `uintptr_t` reproduces the interpreter's
    // sign/zero extension bit-for-bit, and unsigned arithmetic wraps exactly
    // like the interpreter's `wrapping_add`/`wrapping_mul`.
    w.line(&format!(
        "v{dst} = (void *)((uintptr_t){} + (uintptr_t){} * (uintptr_t){scale}ULL);",
        reg(base),
        reg(index)
    ));
}

fn emit_ptr_diff(w: &mut Writer, dst: u32, ty: LirType, lhs: u32, rhs: u32, scale: u64) {
    let t = c_type(ty);
    if scale == 0 {
        // The interpreter divides by zero scale as 0 without faulting.
        w.line(&format!("v{dst} = ({t})0;"));
        return;
    }
    w.line(&format!(
        "v{dst} = ({t})((int64_t)((uintptr_t){} - (uintptr_t){}) / (int64_t){scale}ULL);",
        reg(lhs),
        reg(rhs)
    ));
}

fn emit_load(w: &mut Writer, safety: bool, dst: u32, ty: LirType, addr: u32) {
    let t = c_type(ty);
    if safety {
        w.open(&format!("if (({}) == NULL) {{", reg(addr)));
        emit_trap(w, "E-VM-NULL-DEREF");
        w.close("}");
    }
    // A `Ptr` load drops the const qualifier: `const void *` would warn on
    // assignment back into a plain pointer register.
    if ty == LirType::Ptr {
        w.line(&format!("v{dst} = *(void * *){};", reg(addr)));
    } else {
        w.line(&format!("v{dst} = *(const {t} *){};", reg(addr)));
    }
}

fn emit_store(w: &mut Writer, safety: bool, ty: LirType, addr: u32, src: u32) {
    let t = c_type(ty);
    if safety {
        w.open(&format!("if (({}) == NULL) {{", reg(addr)));
        emit_trap(w, "E-VM-NULL-DEREF");
        w.close("}");
    }
    w.line(&format!("*({t} *){} = {};", reg(addr), reg(src)));
}

/// Lowers an alloca the way `FuncCtx::alloca_kind` classified it, which is
/// also how the array was declared and the prelude was chosen: a fixed one
/// zeroes its array here, a non-positive constant count faults, and a runtime
/// count allocates a tracked heap block (the count is read as a signed
/// integer).
fn emit_alloca(
    w: &mut Writer,
    ctx: &FuncCtx,
    safety: bool,
    fn_name: &str,
    dst: Reg,
    size: u64,
    count: Reg,
) -> Result<(), Box<Diagnostic>> {
    let kind = ctx
        .alloca_kind(dst, size, count)
        .map_err(|what| unsupported(fn_name, &what))?;
    match kind {
        AllocaKind::Fixed { bytes } => {
            w.line(&format!("memset(utiny_s{}, 0, (size_t){bytes});", dst.0));
            w.line(&format!("v{} = (void *)utiny_s{};", dst.0, dst.0));
        }
        AllocaKind::NonPositive => {
            if safety {
                emit_trap(w, "E-VM-ARRAY-BOUNDS");
            } else {
                w.line(&format!("memset(utiny_s{}, 0, (size_t){size});", dst.0));
                w.line(&format!("v{} = (void *)utiny_s{};", dst.0, dst.0));
            }
        }
        AllocaKind::Dynamic => {
            let count_text = reg(count.0);
            if safety {
                w.open(&format!("if ((int64_t){count_text} <= 0) {{"));
                emit_trap(w, "E-VM-ARRAY-BOUNDS");
                w.close("}");
            }
            w.line(&format!(
                "v{} = utiny_dyn_alloca((int64_t){count_text}, {size}ULL, &utiny_dyn);",
                dst.0
            ));
        }
    }
    Ok(())
}
