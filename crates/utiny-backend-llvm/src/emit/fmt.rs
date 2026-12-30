//! Pure formatting, naming, and scalar/opcode classification helpers for LLVM IR emission.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::TargetSpec;
use utiny_ir::ssa::arena::TypeId;
use utiny_ir::ssa::inst::{
    AtomicOrdering, AtomicRmwOp, BinOp, CallingConv, FCmpPred, FpCastOp, ICmpPred, Linkage,
    TrapCode,
};
use utiny_ir::ssa::module::SymbolVisibility;
use utiny_ir::ssa::types::{FloatKind, SsaType, SsaTypeTable};

pub(super) fn asm_constraint_allows_imm(raw: &str) -> bool {
    let c = raw.trim();
    if c.is_empty()
        || c.starts_with('=')
        || c.starts_with('*')
        || c.starts_with('~')
        || c.starts_with('!')
        || c.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    let mut in_brace = false;
    for ch in c.chars() {
        match ch {
            '{' => in_brace = true,
            '}' => in_brace = false,
            _ if !in_brace
                && matches!(
                    ch,
                    'i' | 'n'
                        | 's'
                        | 'I'
                        | 'J'
                        | 'K'
                        | 'L'
                        | 'M'
                        | 'N'
                        | 'O'
                        | 'e'
                        | 'E'
                        | 'p'
                        | 'X'
                        | 'g'
                ) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

pub(super) fn mask_bits(val: u128, bits: u32) -> u128 {
    if bits == 0 {
        0
    } else if bits >= 128 {
        val
    } else {
        val & ((1u128 << bits) - 1)
    }
}

pub(super) fn sext_bits(val: u128, from_bits: u32) -> u128 {
    let raw = mask_bits(val, from_bits);
    if from_bits == 0 || from_bits >= 128 {
        raw
    } else if ((raw >> (from_bits - 1)) & 1) != 0 {
        raw | !((1u128 << from_bits) - 1)
    } else {
        raw
    }
}

pub(super) fn build_struct_llvm_names(tt: &SsaTypeTable) -> BTreeMap<TypeId, String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (_, ty) in tt.iter() {
        if let SsaType::Struct {
            name: Some(name), ..
        } = ty
        {
            *counts.entry(name.clone()).or_insert(0) += 1;
        }
    }
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut out = BTreeMap::new();
    for (id, ty) in tt.iter() {
        if let SsaType::Struct {
            name: Some(name), ..
        } = ty
        {
            let base = if counts.get(name).copied().unwrap_or(0) == 1 {
                name.clone()
            } else {
                format!("{name}.t{}", id.0)
            };
            let chosen = if used.insert(base.clone()) {
                base
            } else {
                let mut suffix = 0_u32;
                loop {
                    let alt = format!("{base}.t{}_{suffix}", id.0);
                    if used.insert(alt.clone()) {
                        break alt;
                    }
                    suffix += 1;
                }
            };
            out.insert(id, llvm_ident_inner(&chosen));
        }
    }
    out
}

pub(super) fn is_aggregate(tt: &SsaTypeTable, ty: TypeId) -> bool {
    matches!(
        tt.get(ty),
        Some(SsaType::Struct { .. } | SsaType::Array { .. })
    )
}

pub(super) fn scalar_bit_width(tt: &SsaTypeTable, target: &TargetSpec, ty: TypeId) -> Option<u16> {
    match tt.get(ty)? {
        SsaType::Int { bits } => Some(*bits),
        SsaType::Float(FloatKind::F32) => Some(32),
        SsaType::Float(FloatKind::F64) => Some(64),
        SsaType::Float(FloatKind::F80) => Some(80),
        SsaType::Ptr => Some(u16::from(target.pointer_width) * 8),
        _ => None,
    }
}

pub(super) fn llvm_vis_prefix(linkage: Linkage, vis: SymbolVisibility) -> &'static str {
    if linkage == Linkage::Internal {
        return "";
    }
    match vis {
        SymbolVisibility::Default => "",
        SymbolVisibility::Hidden => "hidden ",
        SymbolVisibility::Protected => "protected ",
    }
}

pub(super) fn cc_prefix(cc: CallingConv) -> &'static str {
    match cc {
        CallingConv::C | CallingConv::Wasm => "",
        CallingConv::Fast => "fastcc ",
    }
}

pub(super) fn binop_str(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "add",
        BinOp::Sub => "sub",
        BinOp::Mul => "mul",
        BinOp::SDiv => "sdiv",
        BinOp::UDiv => "udiv",
        BinOp::SRem => "srem",
        BinOp::URem => "urem",
        BinOp::And => "and",
        BinOp::Or => "or",
        BinOp::Xor => "xor",
        BinOp::Shl => "shl",
        BinOp::LShr => "lshr",
        BinOp::AShr => "ashr",
        BinOp::FAdd => "fadd",
        BinOp::FSub => "fsub",
        BinOp::FMul => "fmul",
        BinOp::FDiv => "fdiv",
        BinOp::FRem => "frem",
    }
}

pub(super) fn icmp_str(pred: ICmpPred) -> &'static str {
    match pred {
        ICmpPred::Eq => "eq",
        ICmpPred::Ne => "ne",
        ICmpPred::Slt => "slt",
        ICmpPred::Sle => "sle",
        ICmpPred::Sgt => "sgt",
        ICmpPred::Sge => "sge",
        ICmpPred::Ult => "ult",
        ICmpPred::Ule => "ule",
        ICmpPred::Ugt => "ugt",
        ICmpPred::Uge => "uge",
    }
}

pub(super) fn fcmp_str(pred: FCmpPred) -> &'static str {
    match pred {
        FCmpPred::Oeq => "oeq",
        FCmpPred::One => "one",
        FCmpPred::Olt => "olt",
        FCmpPred::Ole => "ole",
        FCmpPred::Ogt => "ogt",
        FCmpPred::Oge => "oge",
        FCmpPred::Une => "une",
        FCmpPred::Ord => "ord",
        FCmpPred::Uno => "uno",
    }
}

pub(super) fn fpcast_str(op: FpCastOp) -> &'static str {
    match op {
        FpCastOp::FpTrunc => "fptrunc",
        FpCastOp::FpExt => "fpext",
        FpCastOp::SIToFp => "sitofp",
        FpCastOp::UIToFp => "uitofp",
        FpCastOp::FpToSI => "fptosi",
        FpCastOp::FpToUI => "fptoui",
    }
}

pub(super) fn ordering_str(ord: AtomicOrdering) -> &'static str {
    match ord {
        AtomicOrdering::Relaxed => "monotonic",
        AtomicOrdering::Acquire => "acquire",
        AtomicOrdering::Release => "release",
        AtomicOrdering::AcqRel => "acq_rel",
        AtomicOrdering::SeqCst => "seq_cst",
    }
}

pub(super) fn rmw_str(op: AtomicRmwOp) -> &'static str {
    match op {
        AtomicRmwOp::Xchg => "xchg",
        AtomicRmwOp::Add => "add",
        AtomicRmwOp::Sub => "sub",
        AtomicRmwOp::And => "and",
        AtomicRmwOp::Or => "or",
        AtomicRmwOp::Xor => "xor",
        AtomicRmwOp::Min => "min",
        AtomicRmwOp::Max => "max",
        AtomicRmwOp::UMin => "umin",
        AtomicRmwOp::UMax => "umax",
    }
}

pub(super) fn code_label(code: TrapCode) -> &'static str {
    match code {
        TrapCode::Unreachable => "unreachable",
        TrapCode::DivByZero => "div_by_zero",
        TrapCode::IntOverflow => "int_overflow",
        TrapCode::NullDeref => "null_deref",
        TrapCode::BoundsCheck => "bounds_check",
        TrapCode::ExplicitTrap => "explicit_trap",
    }
}

pub(super) fn format_float_const(tt: &SsaTypeTable, ty: TypeId, bits: u128) -> String {
    match tt.get(ty) {
        Some(SsaType::Float(FloatKind::F32)) => {
            let u = bits as u32;
            let f = f32::from_bits(u);
            let d_bits = if f.is_nan() {
                (u64::from(u >> 31) << 63) | (0x7FFu64 << 52) | (u64::from(u & 0x007F_FFFF) << 29)
            } else {
                (f as f64).to_bits()
            };
            format!("0x{d_bits:016X}")
        }
        Some(SsaType::Float(FloatKind::F80)) => {
            format!("0xK{:020X}", bits & ((1u128 << 80) - 1))
        }
        _ => format!("0x{:016X}", bits as u64),
    }
}

pub(super) fn push_u128(out: &mut String, mut val: u128) {
    if val == 0 {
        out.push('0');
        return;
    }
    let mut buf = [0u8; 39];
    let mut i = buf.len();
    while val > 0 {
        i -= 1;
        buf[i] = b'0' + (val % 10) as u8;
        val /= 10;
    }
    // SAFETY: buf[i..] contains strictly ASCII digits b'0'..=b'9'.
    out.push_str(std::str::from_utf8(&buf[i..]).expect("ascii digits"));
}

#[inline]
pub(super) fn push_u32(out: &mut String, val: u32) {
    push_u128(out, u128::from(val));
}

#[inline]
pub(super) fn write_val_id(out: &mut String, id: utiny_ir::ssa::arena::ValueId) {
    out.push_str("%v");
    push_u32(out, id.0);
}

fn is_bare_llvm_ident(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'$' | b'-'))
        && !name.as_bytes()[0].is_ascii_digit()
}

fn llvm_ident_inner(name: &str) -> String {
    if is_bare_llvm_ident(name) {
        name.to_owned()
    } else {
        let mut out = String::with_capacity(name.len() + 2);
        out.push('"');
        write_escaped_llvm_str(&mut out, name.as_bytes());
        out.push('"');
        out
    }
}

pub(super) fn write_llvm_global_name(out: &mut String, name: &str) {
    out.push('@');
    if is_bare_llvm_ident(name) {
        out.push_str(name);
    } else {
        out.push('"');
        write_escaped_llvm_str(out, name.as_bytes());
        out.push('"');
    }
}

pub(super) fn llvm_global_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 3);
    write_llvm_global_name(&mut out, name);
    out
}

pub(super) fn write_escaped_llvm_str(out: &mut String, bytes: &[u8]) {
    out.reserve(bytes.len());
    for &b in bytes {
        match b {
            0x20..=0x21 | 0x23..=0x5b | 0x5d..=0x7e => out.push(b as char),
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('\\');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0xF) as usize] as char);
            }
        }
    }
}

pub(super) fn escape_llvm_str(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    write_escaped_llvm_str(&mut out, bytes);
    out
}
