//! Escape analysis: whether one allocation site can become a stack slot.

use std::collections::{BTreeMap, BTreeSet};

use super::{ALLOCATORS, FREES, MAX_STACK_SLOT_BYTES};
use crate::passes::cfg;
use crate::{CastKind, LirFunction, LirInst, LirTerminator, LirType, Reg};

/// Cap on the cast chain a size or gep index may follow, so a corrupted
/// constant web cannot loop the scan; lowered code uses one or two casts.
const MAX_CAST_CHAIN: usize = 8;

/// One allocation site that may become a stack slot.
pub(super) struct Site {
    pub block: usize,
    pub inst: usize,
    pub pointer: Reg,
    pub size: u64,
}

/// The first allocation site of `f` whose pointer set never escapes and whose
/// every access provably stays inside the block.
pub(super) fn convertible_site(f: &LirFunction) -> Option<Site> {
    let defs = def_map(f);
    for (bi, b) in f.blocks.iter().enumerate() {
        for (ii, inst) in b.insts.iter().enumerate() {
            let LirInst::Call {
                dst,
                ty,
                callee,
                args,
                ..
            } = inst
            else {
                continue;
            };
            if !ALLOCATORS.contains(&callee.as_str()) || args.len() != 1 {
                continue;
            }
            let (Some(dst), Some(ty)) = (dst, ty) else {
                continue;
            };
            let p = *dst;
            if *ty != LirType::Ptr {
                continue;
            }
            let Some((_, size)) = const_int_value(&defs, args[0], MAX_CAST_CHAIN) else {
                continue;
            };
            if size == 0 || size > MAX_STACK_SLOT_BYTES {
                continue;
            }
            let set = derived_set(f, p);
            if uses_escape(f, &set) || !accesses_fit(f, &defs, &set, p, size) {
                continue;
            }
            return Some(Site {
                block: bi,
                inst: ii,
                pointer: p,
                size,
            });
        }
    }
    None
}

/// The defining instruction of every register of `f`.
fn def_map(f: &LirFunction) -> BTreeMap<Reg, LirInst> {
    let mut defs = BTreeMap::new();
    for b in &f.blocks {
        for inst in &b.insts {
            if let Some(d) = inst.def() {
                defs.insert(d, inst.clone());
            }
        }
    }
    defs
}

/// Resolves an integer constant, following at most `depth` integer casts with
/// the VM's cast semantics. Returns the declared type and the masked value.
fn const_int_value(defs: &BTreeMap<Reg, LirInst>, r: Reg, depth: usize) -> Option<(LirType, u64)> {
    if depth == 0 {
        return None;
    }
    match defs.get(&r)? {
        LirInst::ConstInt { ty, bits, .. } => Some((*ty, *bits)),
        LirInst::Cast {
            kind,
            from,
            to,
            src,
            ..
        } => {
            let (src_ty, v) = const_int_value(defs, *src, depth - 1)?;
            let bits = match kind {
                CastKind::Trunc | CastKind::Bitcast => mask(*to, v),
                CastKind::Zext => mask(*to, mask(*from, v)),
                CastKind::Sext => mask(*to, sext_bits(*from, v)),
                _ => return None, // float casts are not integer constants
            };
            if src_ty != *from {
                return None;
            }
            Some((*to, bits))
        }
        _ => None,
    }
}

fn type_bits(ty: LirType) -> u32 {
    match ty {
        LirType::Bool => 1,
        LirType::I8 | LirType::U8 => 8,
        LirType::I16 | LirType::U16 => 16,
        LirType::I32 | LirType::U32 | LirType::F32 => 32,
        LirType::I64 | LirType::U64 | LirType::F64 | LirType::Ptr | LirType::Dyn => 64,
        // A slice is an opaque runtime handle; it is never integer-folded.
        LirType::Slice => 64,
    }
}

fn mask(ty: LirType, v: u64) -> u64 {
    let bits = type_bits(ty);
    if bits >= 64 {
        v
    } else {
        v & ((1u64 << bits) - 1)
    }
}

fn sext_bits(ty: LirType, v: u64) -> u64 {
    let bits = type_bits(ty);
    if bits >= 64 {
        v
    } else {
        let shift = 64 - bits;
        (((mask(ty, v) << shift) as i64) >> shift) as u64
    }
}

/// The allocation result plus every pointer derived from it by gep.
pub(super) fn derived_set(f: &LirFunction, p: Reg) -> BTreeSet<Reg> {
    let mut set = BTreeSet::from([p]);
    loop {
        let mut grew = false;
        for b in &f.blocks {
            for inst in &b.insts {
                if let LirInst::Gep { dst, base, .. } = inst {
                    if set.contains(base) && set.insert(*dst) {
                        grew = true;
                    }
                }
            }
        }
        if !grew {
            return set;
        }
    }
}

/// Whether any value of the set is used in a way that lets the address leak:
/// anything but a load or store address, a comparison or ptrdiff operand, a
/// gep base, or the single argument of a void free call.
fn uses_escape(f: &LirFunction, set: &BTreeSet<Reg>) -> bool {
    for b in &f.blocks {
        for inst in &b.insts {
            match inst {
                // The address may be in the set; nothing else of a load can.
                LirInst::Load { .. } => {}
                // A pointer stored into memory escapes.
                LirInst::Store { src, .. } => {
                    if set.contains(src) {
                        return true;
                    }
                }
                // Comparison and ptrdiff operands may be in the set.
                LirInst::Cmp { .. } | LirInst::PtrDiff { .. } => {}
                // Only the base may be in the set; a pointer index escapes.
                LirInst::Gep { index, .. } => {
                    if set.contains(index) {
                        return true;
                    }
                }
                LirInst::Call {
                    dst,
                    ty,
                    callee,
                    args,
                    ..
                } => {
                    if call_use_escapes(dst, ty, callee, args, set) {
                        return true;
                    }
                }
                // BinOp/UnOp/Cast/Alloca/Phi operands all escape.
                other => {
                    if other.uses().iter().any(|u| set.contains(u)) {
                        return true;
                    }
                }
            }
        }
        if terminator_use_escapes(&b.terminator, set) {
            return true;
        }
    }
    false
}

/// A pointer handed back to the caller or branched on escapes too.
fn terminator_use_escapes(t: &LirTerminator, set: &BTreeSet<Reg>) -> bool {
    match t {
        LirTerminator::Return(regs) => regs.iter().any(|r| set.contains(r)),
        LirTerminator::Branch { cond, .. } => set.contains(cond),
        LirTerminator::Jump(_)
        | LirTerminator::AsmGoto { .. }
        | LirTerminator::Trap { .. }
        | LirTerminator::Unreachable => false,
    }
}

/// Whether a call reads a pointer of the set in a way that escapes: any
/// argument except the single pointer of a void free call.
fn call_use_escapes(
    dst: &Option<Reg>,
    ty: &Option<LirType>,
    callee: &str,
    args: &[Reg],
    set: &BTreeSet<Reg>,
) -> bool {
    let is_free = dst.is_none() && ty.is_none() && FREES.contains(&callee) && args.len() == 1;
    args.iter().any(|a| set.contains(a)) && !is_free
}

/// Whether every load and store through the set stays inside the block.
fn accesses_fit(
    f: &LirFunction,
    defs: &BTreeMap<Reg, LirInst>,
    set: &BTreeSet<Reg>,
    base: Reg,
    size: u64,
) -> bool {
    let byte_size = |ty: LirType| match ty {
        LirType::Bool | LirType::I8 | LirType::U8 => 1,
        LirType::I16 | LirType::U16 => 2,
        LirType::I32 | LirType::U32 | LirType::F32 => 4,
        LirType::I64 | LirType::U64 | LirType::F64 | LirType::Ptr | LirType::Dyn => 8,
        LirType::Slice => 8,
    };
    for b in &f.blocks {
        for inst in &b.insts {
            let (addr, ty) = match inst {
                LirInst::Load { ty, addr, .. } => (*addr, *ty),
                LirInst::Store { ty, addr, .. } => (*addr, *ty),
                _ => continue,
            };
            if !set.contains(&addr) {
                continue;
            }
            let Some(offset) = access_offset(defs, base, addr) else {
                return false;
            };
            if offset + i128::from(byte_size(ty)) > i128::from(size) {
                return false;
            }
        }
    }
    true
}

/// The byte offset an access through `addr` lands at: 0 for the block itself,
/// `index * scale` for a gep with a constant non-negative index. `None` for
/// any other address, which keeps the site untouched so out-of-bounds access
/// keeps faulting in the VM.
fn access_offset(defs: &BTreeMap<Reg, LirInst>, base: Reg, addr: Reg) -> Option<i128> {
    if addr == base {
        return Some(0);
    }
    let LirInst::Gep { index, scale, .. } = defs.get(&addr)? else {
        return None;
    };
    let (ty, raw) = const_int_value(defs, *index, MAX_CAST_CHAIN)?;
    let scaled = if cfg::is_signed_int(ty) {
        i128::from(sext_bits(ty, raw) as i64) * i128::from(*scale)
    } else {
        i128::from(raw) * i128::from(*scale)
    };
    if scaled < 0 { None } else { Some(scaled) }
}
