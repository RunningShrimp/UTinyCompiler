//! Address formation and memory access for the `c11-emit` backend: `Gep`,
//! `PtrDiff`, `Load`, `Store` and `Alloca`.
//!
//! Memory rules mirror the VM: a fixed-size alloca is a function-scope
//! `_Alignas(16)` array whose bytes are zeroed with `memset` at the position
//! of the instruction (the VM hands out fresh zeroed memory on every
//! execution, e.g. every loop iteration); a runtime-sized alloca is a
//! zero-filled `calloc` block tracked on a per-invocation list; a null
//! address traps `E-VM-NULL-DEREF`; `Gep` wraps through `uintptr_t`.

use utiny_lir::{LirInst, LirType, Reg};

use super::arith::emit_trap;
use super::fnctx::{AllocaKind, FuncCtx};
use super::types::c_type;
use super::writer::Writer;
use crate::c11::emit::analysis::unsupported;
use utiny_core::diagnostic::Diagnostic;

fn reg(r: u32) -> String {
    format!("v{r}")
}

/// Address formation and memory access for the four forms `emit_inst` sends.
pub fn emit_memory(w: &mut Writer, safety: bool, inst: &LirInst) {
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
    // Converting the index to `uintptr_t` reproduces the interpreter bit for
    // bit; unsigned arithmetic wraps like `wrapping_add`/`wrapping_mul`.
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
pub fn emit_alloca(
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
