//! Per-function emission context for the `c11-emit` backend.
//!
//! `FuncCtx::build` walks one `LirFunction` once and records, in definition
//! order, every register the instructions define (parameters are `Reg(0..n)`,
//! so they arrive as C parameters instead), the integer constants (an alloca
//! count is fixed only when a constant defines it), the fixed-size alloca
//! arrays and their byte sizes, the phi temporaries, and whether the function
//! has a runtime-sized alloca needing the per-invocation release list.
//!
//! An alloca is classified in exactly one place, `FuncCtx::alloca_kind`: the
//! array declarations, the module pre-scan and the instruction itself all ask
//! it, so they cannot disagree about which helpers a function needs.

use std::collections::BTreeMap;

use utiny_lir::{LirFunction, LirInst, LirType, Reg};

use super::types::{inst_def, inst_def_ty, is_signed, mask_bits, sext_bits};

/// A prototype generated for an external callee no included header declares.
pub struct ExternProto {
    pub name: String,
    pub ret: LirType,
    pub params: Vec<LirType>,
    /// W13-A: the callee was called with a variadic tail, so the prototype
    /// ends in `, ...` (the fixed parameters are the ones before the tail).
    pub is_variadic: bool,
}

/// What an alloca lowers to. One classification serves the declarations, the
/// pre-scan and the instruction, so they always agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocaKind {
    /// A positive constant count: a function-scope array of `size * count`
    /// bytes.
    Fixed { bytes: u64 },
    /// A constant non-positive count: the VM faults when the instruction
    /// runs. With safety checks off the array holds one element of `size`
    /// bytes.
    NonPositive,
    /// A runtime count: a tracked heap block.
    Dynamic,
}

/// One fixed-size alloca lowered to a function-scope `_Alignas(16)` array.
pub struct FixedAlloca {
    pub dst: Reg,
    pub bytes: u64,
}

/// One phi temporary (`utiny_ph{dst}`), written on incoming edges and read at
/// the head of the phi block: a two-phase copy that keeps swaps and phi
/// cycles well-defined.
pub struct PhiTemp {
    pub dst: Reg,
    pub ty: LirType,
}

pub struct FuncCtx {
    pub reg_ty: BTreeMap<u32, LirType>,
    pub const_ints: BTreeMap<u32, (LirType, u64)>,
    pub params_len: u32,
    pub fixed_allocas: Vec<FixedAlloca>,
    pub phi_temps: Vec<PhiTemp>,
    pub has_dyn_alloca: bool,
    /// Freestanding lane (r19-c3): float helpers use compiler builtins
    /// instead of host `<math.h>` functions/macros.
    pub freestanding: bool,
}

impl FuncCtx {
    /// Builds the context, or fails with a short description of the first
    /// unsupported shape (the caller wraps it into a full diagnostic that
    /// also names the function).
    pub fn build(f: &LirFunction) -> Result<Self, String> {
        let params_len = f.params.len() as u32;
        let mut ctx = Self {
            reg_ty: BTreeMap::new(),
            const_ints: BTreeMap::new(),
            params_len,
            fixed_allocas: Vec::new(),
            phi_temps: Vec::new(),
            has_dyn_alloca: false,
            freestanding: false,
        };
        for (i, ty) in f.params.iter().enumerate() {
            ctx.reg_ty.insert(i as u32, *ty);
        }
        for block in &f.blocks {
            for inst in &block.insts {
                ctx.scan_inst(inst)?;
            }
        }
        // Alloca classification runs after the whole walk: the constant that
        // defines a count may sit in a block that precedes the alloca's block
        // in dominance but not in `blocks` order.
        for block in &f.blocks {
            for inst in &block.insts {
                if let LirInst::Alloca { dst, size, count } = inst {
                    let kind = ctx.alloca_kind(*dst, *size, *count)?;
                    let bytes = match kind {
                        AllocaKind::Fixed { bytes } => bytes,
                        AllocaKind::NonPositive => *size,
                        AllocaKind::Dynamic => {
                            ctx.has_dyn_alloca = true;
                            continue;
                        }
                    };
                    ctx.fixed_allocas.push(FixedAlloca { dst: *dst, bytes });
                }
            }
        }
        Ok(ctx)
    }

    fn scan_inst(&mut self, inst: &LirInst) -> Result<(), String> {
        if let Some(dst) = inst_def(inst) {
            if dst.0 < self.params_len {
                return Err(format!(
                    "an instruction redefining parameter register %{}",
                    dst.0
                ));
            }
            let ty = inst_def_ty(inst).ok_or_else(|| {
                format!(
                    "a call result without a declared type (register %{})",
                    dst.0
                )
            })?;
            self.reg_ty.insert(dst.0, ty);
        }
        if let LirInst::ConstInt { dst, ty, bits } = inst {
            self.const_ints.insert(dst.0, (*ty, *bits));
        }
        if let LirInst::Phi { dst, ty, .. } = inst {
            if !self.phi_temps.iter().any(|p| p.dst == *dst) {
                self.phi_temps.push(PhiTemp { dst: *dst, ty: *ty });
            }
        }
        Ok(())
    }

    /// Classifies the alloca written to `dst`: `size` bytes per element and
    /// `count` elements. A constant count comes from freshly lowered code and
    /// from passes alike (the escape pass, SCCP folding a VLA count), and its
    /// interpreted value decides; anything else is runtime-sized. `Err` when
    /// a fixed array's total size would overflow.
    pub fn alloca_kind(&self, dst: Reg, size: u64, count: Reg) -> Result<AllocaKind, String> {
        match self.const_alloca_count(&count) {
            Some(c) if c > 0 => size
                .checked_mul(c as u64)
                .map(|bytes| AllocaKind::Fixed { bytes })
                .ok_or_else(|| {
                    format!("an alloca whose total size overflows (register %{})", dst.0)
                }),
            Some(_) => Ok(AllocaKind::NonPositive),
            None => Ok(AllocaKind::Dynamic),
        }
    }

    /// The interpreted (sign-extended or masked) value of the constant that
    /// defines `reg`, the way the interpreter reads an alloca count; `None`
    /// when the count is not a compile-time constant.
    fn const_alloca_count(&self, reg: &Reg) -> Option<i64> {
        self.const_ints.get(&reg.0).map(|(ty, bits)| {
            if is_signed(*ty) {
                sext_bits(*ty, *bits)
            } else {
                mask_bits(*ty, *bits) as i64
            }
        })
    }
}
