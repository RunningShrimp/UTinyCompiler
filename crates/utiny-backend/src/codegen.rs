//! Full LLVM IR code generator for the C-family subset of `utiny.ir.v2`
//! (`SPEC-NATIVE-001` AC-NATIVE-04, AC-NATIVE-06).
//!
//! Emits deterministic, modern opaque-pointer LLVM IR purely in Rust `std`.
//! Value model:
//! - Scalars (`Bool`/`Int`/`Float`) map to native LLVM SSA values;
//! - `Complex` → `{re, im}` struct, `String` → `{ptr, i64}`, `Slice` → `{ptr, i64, i64}`,
//!   closure `Func` → `{ptr fn, ptr env}`, plain `Func` → `ptr`;
//! - `Array`/non-bitfield `Struct` → first-class LLVM aggregates (SSA);
//! - `Union` and bitfield-containing `Struct` → `[size x i8]` byte arrays with
//!   explicit byte-offset memory semantics via scratch allocas (exact C layout);
//! - deterministic safety traps (`div0`/`overflow`/`bounds`/`null`/`shift`/`cast`/`slice`)
//!   via `libutiny_rt_core` when `--safety-checks on`;
//! - optional DWARF line tables (`!DICompileUnit`/`!DILocation`) when `--debug`.

use utiny_abi::CcId;
use utiny_abi::abi_target;

use crate::spi::{CodegenOptions, native_codegen_error};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use utiny_base::diagnostic::{DiagnosticResult, LineIndex};
use utiny_base::workspace_model::EntrySignaturePolicy;
use utiny_ir::v2::inst::{
    CastMode, CompareOpV2, ComplexOp, FloatOp, InstructionV2, IntOp, OverflowMode, StdlibBuiltinOp,
};
use utiny_ir::v2::module::VerifiedModuleIrV2;
use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{FunctionIrV2, ProgramIrV2, TerminatorV2, VerifiedIrV2};

// --- abi_aggregate ---
// ABI-CC-03/04/05: aggregate arguments and results at the native boundary.
//
// clang 21.0.0 returns an aggregate larger than 16 bytes through a hidden
// sret pointer and passes such an aggregate input as a pointer: SysV marks
// the pointer byval, AAPCS64 passes a bare pointer. A register-sized
// integer-class aggregate is coerced into its measured register classes
// instead of crossing as an LLVM aggregate: AAPCS64 passes i64 for arguments
// and i8/i16/i24/i32/i64 or [2 x i64] for results; SysV splits the shape by
// eightbyte. Floating-point aggregates (HFA/SSE) have no implemented
// coercion and are refused on the native targets. clang wasm32 (measured
// 2026-12-09) coerces a single-field struct whose field fills exactly one
// scalar slot into that scalar (i8/i16/i32/i64, float/double for lone
// float/double fields); every other aggregate crosses through memory: the
// result through a hidden sret pointer (align 4) and inputs through a
// byval pointer (align 4). The measurements live in
// docs/acceptance/evidence/abi-clang-baseline-2026-12-07.md and
// SPEC-ABI-001 section 5.

/// ABI-CC-03: the measured by-value register limit on both supported targets.
const BY_VALUE_LIMIT: u64 = 16;

/// The single aggregate result that the C ABI returns through a hidden
/// pointer, if the signature has one.
fn sret_result(table: &TypeTable, results: &[TypeId]) -> Option<TypeId> {
    match results {
        [only] if is_large_aggregate(table, *only) => Some(*only),
        _ => None,
    }
}

/// The measured baseline passes a large aggregate input as a pointer on both
/// targets; SysV marks it byval, AAPCS64 keeps the bare pointer.
fn large_param(table: &TypeTable, ty: TypeId) -> bool {
    is_large_aggregate(table, ty)
}

fn is_large_aggregate(table: &TypeTable, ty: TypeId) -> bool {
    aggregate_size(table, ty).is_some_and(|size| size > BY_VALUE_LIMIT)
}

fn aggregate_size(table: &TypeTable, ty: TypeId) -> Option<u64> {
    let resolved = table.unwrap_named(ty);
    let aggregate = matches!(
        table.get(resolved),
        Some(TypeKind::Struct { .. } | TypeKind::Union { .. } | TypeKind::Array { .. })
    );
    if !aggregate {
        return None;
    }
    table.size_of(resolved)
}

/// Whether `ty` is an aggregate at all, regardless of size.
fn is_aggregate(table: &TypeTable, ty: TypeId) -> bool {
    aggregate_size(table, ty).is_some()
}

/// clang wasm32 coerces a single-field struct whose field fills exactly one
/// scalar slot into that scalar: i8/i16/i32/i64 by integer width, float or
/// double for a lone float/double field. Multi-field, odd-sized and
/// non-scalar aggregates keep crossing through memory. Measured with
/// Homebrew clang 23.1.5 on 2026-12-09.
fn wasm_scalar_llvm(table: &TypeTable, ty: TypeId) -> Option<&'static str> {
    let resolved = table.unwrap_named(ty);
    let TypeKind::Struct { fields, .. } = table.get(resolved)? else {
        return None;
    };
    let [field] = fields.as_slice() else {
        return None;
    };
    let field_ty = table.unwrap_named(field.ty);
    let (llvm, bytes) = match table.get(field_ty)? {
        TypeKind::Int { width, .. } => match width {
            IntWidth::I8 => ("i8", 1),
            IntWidth::I16 => ("i16", 2),
            IntWidth::I32 => ("i32", 4),
            IntWidth::I64 => ("i64", 8),
        },
        TypeKind::Float { width } => match width {
            FloatWidth::F32 => ("float", 4),
            FloatWidth::F64 => ("double", 8),
        },
        _ => return None,
    };
    (table.size_of(resolved)? == bytes).then_some(llvm)
}

/// One register-class piece of a coerced argument.
struct Chunk {
    offset: u64,
    llvm: String,
}

/// How one extern parameter crosses the boundary.
enum ArgAbi {
    /// First-class LLVM value (scalars, pointers, String and friends).
    Plain,
    /// A slot is allocated and its address passed (aggregates over 16 bytes).
    Pointer { byval: bool, align: u64 },
    /// The aggregate is loaded piece by piece into the natural register classes.
    Split(Vec<Chunk>),
}

/// How the extern result comes back.
enum RetAbi {
    /// A first-class LLVM value.
    Plain,
    /// A coerced register-class value that must be reassembled into an aggregate.
    Coerced { llvm: String },
}

/// The ABI-lowered spelling of an extern signature, shared by the declare
/// line and the call site so both sides always agree.
struct ExternSig {
    /// The result carried through the hidden pointer, when the signature is sret.
    sret: Option<TypeId>,
    /// Lowered LLVM type of the sret storage (empty when not sret).
    sret_llvm: String,
    /// Alignment carried in the sret parameter attribute (8 for the native
    /// targets, the aggregate alignment for wasm32).
    sret_align: u64,
    /// Declared return spelling: void for sret, otherwise the ABI-lowered type.
    ret: String,
    /// How the call site obtains the result.
    ret_abi: RetAbi,
    /// Declared parameter spellings, the hidden sret parameter first.
    params: Vec<String>,
    /// Per-parameter crossing rule, in declaration order.
    args: Vec<ArgAbi>,
}

fn extern_sig(
    table: &TypeTable,
    triple: &str,
    params: &[TypeId],
    results: &[TypeId],
) -> DiagnosticResult<ExternSig> {
    let mut lower = TyLower::new(table);
    let cc = cc_id(triple);
    let wasm = matches!(cc, CcId::WasmAbi);
    let byval = matches!(cc, CcId::Sysv64);
    let sret = if wasm {
        // clang wasm32 returns aggregates through a hidden sret pointer
        // unless they coerce into a single scalar slot (measured 2026-12-09).
        match results {
            [only] if is_aggregate(table, *only) && wasm_scalar_llvm(table, *only).is_none() => {
                Some(*only)
            }
            _ => None,
        }
    } else {
        sret_result(table, results)
    };
    let mut declared = Vec::with_capacity(params.len() + 1);
    let mut sret_llvm = String::new();
    let mut sret_align = 8;
    if let Some(ty) = sret {
        sret_llvm = lower.ty(ty)?;
        let align = if wasm {
            table.align_of(ty).unwrap_or(8)
        } else {
            8
        };
        sret_align = align;
        declared.push(format!("ptr sret({sret_llvm}) align {align}"));
    }
    let mut args = Vec::with_capacity(params.len());
    for (index, &param) in params.iter().enumerate() {
        let lowered = lower.ty(param)?;
        if wasm && is_aggregate(table, param) {
            if let Some(llvm) = wasm_scalar_llvm(table, param) {
                // A single-field struct whose field fills one scalar slot
                // crosses as that scalar (measured 2026-12-09).
                declared.push(llvm.to_owned());
                args.push(ArgAbi::Split(vec![Chunk {
                    offset: 0,
                    llvm: llvm.to_owned(),
                }]));
                continue;
            }
            // clang wasm32 passes every other aggregate input as a byval
            // pointer (measured 2026-12-09).
            let align = table.align_of(param).unwrap_or(8);
            declared.push(format!("ptr byval({lowered}) align {align}"));
            args.push(ArgAbi::Pointer { byval: true, align });
            continue;
        }
        if large_param(table, param) {
            if byval {
                declared.push(format!("ptr byval({lowered}) align 8"));
            } else {
                declared.push("ptr".to_owned());
            }
            args.push(ArgAbi::Pointer { byval, align: 8 });
            continue;
        }
        match register_aggregate(table, param, &format!("parameter {index}"))? {
            Some((size, resolved)) => {
                let chunks = arg_chunks(table, cc, resolved, size);
                declared.push(
                    chunks
                        .iter()
                        .map(|chunk| chunk.llvm.clone())
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                args.push(ArgAbi::Split(chunks));
            }
            None => {
                declared.push(typed(table, param, &lowered));
                args.push(ArgAbi::Plain);
            }
        }
    }
    let (ret, ret_abi) = match sret {
        Some(_) => ("void".to_owned(), RetAbi::Plain),
        None => match results {
            [only] => {
                let scalar = if wasm {
                    wasm_scalar_llvm(table, *only)
                } else {
                    None
                };
                if let Some(llvm) = scalar {
                    (
                        llvm.to_owned(),
                        RetAbi::Coerced {
                            llvm: llvm.to_owned(),
                        },
                    )
                } else {
                    match register_aggregate(table, *only, "result")? {
                        Some((size, resolved)) => {
                            let llvm = ret_chunk(table, cc, resolved, size);
                            (llvm.clone(), RetAbi::Coerced { llvm })
                        }
                        None => {
                            let lowered = lower.ret_ty(results)?;
                            (ret_decl(table, results, &lowered), RetAbi::Plain)
                        }
                    }
                }
            }
            _ => {
                let lowered = lower.ret_ty(results)?;
                (ret_decl(table, results, &lowered), RetAbi::Plain)
            }
        },
    };
    Ok(ExternSig {
        sret,
        sret_llvm,
        sret_align,
        ret,
        ret_abi,
        params: declared,
        args,
    })
}

// --- register_class ---
// ABI-CC-03: the register classes of a small integer aggregate.
//
// The width of a coerced piece is measured, not guessed: SysV splits a
// 9..=16-byte shape by eightbyte and the second piece is only as wide as the
// bytes the field layout actually occupies there (a long followed by a char
// is i64 + i8, three ints are i64 + i32). AAPCS64 uses i64 for every small
// argument and the byte width for every small result.

/// The calling convention of the target triple. The host fallback triple is
/// not one of the two ABI identities, so it falls back to the machine family.
fn cc_id(triple: &str) -> CcId {
    abi_target(triple)
        .map(|target| target.cc_id)
        .unwrap_or_else(|| {
            if triple.starts_with("aarch64") || triple.starts_with("arm64") {
                CcId::Aapcs64
            } else {
                CcId::Sysv64
            }
        })
}

/// A register-sized aggregate that crosses in the integer register classes,
/// or None for anything that stays a first-class LLVM value.
fn register_aggregate(
    table: &TypeTable,
    ty: TypeId,
    position: &str,
) -> DiagnosticResult<Option<(u64, TypeId)>> {
    let Some(size) = aggregate_size(table, ty) else {
        return Ok(None);
    };
    let resolved = table.unwrap_named(ty);
    if size == 0 {
        return Ok(None);
    }
    let align = table.align_of(resolved).unwrap_or(8);
    if align > 8 {
        return Err(native_codegen_error(
            "E-ABI-CC-UNSUPPORTED",
            format!(
                "{position}: a {size}-byte by-value aggregate is over-aligned (align {align} > 8); the over-aligned pass is not implemented (ABI-LAYOUT-05)"
            ),
            "pass the aggregate by pointer, or wait for the over-aligned ABI pass",
        ));
    }
    if contains_float(table, resolved, &mut BTreeSet::new()) {
        return Err(native_codegen_error(
            "E-ABI-CC-UNSUPPORTED",
            format!(
                "{position}: a {size}-byte by-value aggregate contains a floating-point field; the SSE and HFA register classes are not implemented (ABI-CC-03)"
            ),
            "pass the aggregate by pointer, or wait for the floating-point aggregate coercion",
        ));
    }
    Ok(Some((size, resolved)))
}

fn contains_float(table: &TypeTable, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> bool {
    let resolved = table.unwrap_named(ty);
    if !visited.insert(resolved) {
        return false;
    }
    match table.get(resolved) {
        Some(TypeKind::Float { .. } | TypeKind::Complex { .. }) => true,
        Some(TypeKind::Struct { fields, .. }) => fields
            .iter()
            .any(|field| contains_float(table, field.ty, visited)),
        Some(TypeKind::Union { fields, .. }) => fields
            .iter()
            .any(|field| contains_float(table, field.ty, visited)),
        Some(TypeKind::Array { elem, .. }) => contains_float(table, *elem, visited),
        Some(
            TypeKind::Pointer { .. }
            | TypeKind::Func { .. }
            | TypeKind::Rc { .. }
            | TypeKind::RefCell { .. }
            | TypeKind::Map { .. }
            | TypeKind::Chan { .. }
            | TypeKind::Interface { .. }
            | TypeKind::DynValue,
        ) => false,
        _ => false,
    }
}

/// The integer width of a 1..=8-byte register piece.
fn width(bytes: u64) -> &'static str {
    match bytes {
        1 => "i8",
        2 => "i16",
        3 => "i24",
        4 => "i32",
        _ => "i64",
    }
}

fn arg_chunks(table: &TypeTable, cc: CcId, resolved: TypeId, size: u64) -> Vec<Chunk> {
    match cc {
        CcId::Aapcs64 => {
            if size <= 8 {
                vec![Chunk {
                    offset: 0,
                    llvm: "i64".to_owned(),
                }]
            } else {
                vec![Chunk {
                    offset: 0,
                    llvm: "[2 x i64]".to_owned(),
                }]
            }
        }
        CcId::Sysv64 => {
            if size <= 8 {
                vec![Chunk {
                    offset: 0,
                    llvm: width(size).to_owned(),
                }]
            } else {
                let second = second_eightbyte_width(table, resolved, size);
                vec![
                    Chunk {
                        offset: 0,
                        llvm: "i64".to_owned(),
                    },
                    Chunk {
                        offset: 8,
                        llvm: width(second).to_owned(),
                    },
                ]
            }
        }
        CcId::WasmAbi => {
            // Unreachable through extern_sig: every wasm32 aggregate crosses
            // as a byval pointer before register coercion is considered.
            Vec::new()
        }
    }
}

fn ret_chunk(table: &TypeTable, cc: CcId, resolved: TypeId, size: u64) -> String {
    match cc {
        CcId::Aapcs64 => {
            if size <= 8 {
                width(size).to_owned()
            } else {
                "[2 x i64]".to_owned()
            }
        }
        CcId::Sysv64 => {
            if size <= 8 {
                width(size).to_owned()
            } else {
                let second = second_eightbyte_width(table, resolved, size);
                format!("{{ i64, {} }}", width(second))
            }
        }
        CcId::WasmAbi => {
            // Unreachable through extern_sig; see arg_chunks.
            String::new()
        }
    }
}

/// The occupied width of the second eightbyte, measured from the field layout
/// (a long followed by a char occupies one byte, three ints occupy four).
fn second_eightbyte_width(table: &TypeTable, resolved: TypeId, size: u64) -> u64 {
    let mut occupied = vec![false; size as usize];
    mark_occupied(table, resolved, 0, &mut occupied);
    let mut width = 0;
    for (index, taken) in occupied.iter().enumerate().skip(8) {
        if *taken {
            width = index as u64 - 7;
        }
    }
    if width == 0 { 8 } else { width }
}

fn mark_occupied(table: &TypeTable, ty: TypeId, base: u64, occupied: &mut [bool]) {
    let resolved = table.unwrap_named(ty);
    let size = table.size_of(resolved).unwrap_or(0);
    match table.get(resolved) {
        Some(TypeKind::Struct { fields, .. }) => {
            for field in fields {
                if field.bitfield.is_some() {
                    mark_range(base, size, occupied);
                } else {
                    mark_occupied(table, field.ty, base + field.byte_offset, occupied);
                }
            }
        }
        Some(TypeKind::Union { .. }) => mark_range(base, size, occupied),
        Some(TypeKind::Array { elem, len }) => {
            let stride = table.size_of(*elem).unwrap_or(1).max(1);
            for index in 0..*len {
                mark_occupied(table, *elem, base + index * stride, occupied);
            }
        }
        _ => mark_range(base, size, occupied),
    }
}

fn mark_range(base: u64, size: u64, occupied: &mut [bool]) {
    let len = occupied.len();
    let start = (base as usize).min(len);
    let end = ((base + size) as usize).min(len);
    for byte in occupied.iter_mut().take(end).skip(start) {
        *byte = true;
    }
}

// --- abi_cc ---
// ABI-CC-02: the integer extension attributes of the `utiny.abi.v1` C ABI.
//
// clang marks every `i8`/`i16` value crossing a function boundary with
// `signext` (signed) or `zeroext` (unsigned), and `i1` with `zeroext`, on
// definitions, declarations and call sites alike (`SPEC-ABI-001` draft.2,
// section 5).

/// The extension attribute clang attaches to `ty` at a function boundary.
fn ext_attr(table: &TypeTable, ty: TypeId) -> Option<&'static str> {
    match table.get(table.unwrap_named(ty))? {
        TypeKind::Bool => Some("zeroext"),
        TypeKind::Int {
            width: IntWidth::I8 | IntWidth::I16,
            signed,
        } => Some(if *signed { "signext" } else { "zeroext" }),
        TypeKind::Enum { underlying, .. } => ext_attr(table, *underlying),
        _ => None,
    }
}

/// `lowered` with its extension attribute inserted after the type.
fn typed(table: &TypeTable, ty: TypeId, lowered: &str) -> String {
    match ext_attr(table, ty) {
        Some(attr) => format!("{lowered} {attr}"),
        None => lowered.to_owned(),
    }
}

/// The return type of a signature with its attribute prefixed: define,
/// declare and call spell return attributes before the type.
fn ret_decl(table: &TypeTable, results: &[TypeId], lowered: &str) -> String {
    match results {
        [one] => match ext_attr(table, *one) {
            Some(attr) => format!("{attr} {lowered}"),
            None => lowered.to_owned(),
        },
        _ => lowered.to_owned(),
    }
}

// --- coerce_int ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    /// Converts an integer/bool SSA value to the exact LLVM integer type of `to_ty`
    /// (sign/zero extension or truncation as required).
    fn coerce_int(
        &mut self,
        from_ty: TypeId,
        val: &str,
        to_ty: TypeId,
    ) -> DiagnosticResult<String> {
        let from_r = self.ctx.resolved(from_ty);
        let to_r = self.ctx.resolved(to_ty);
        if from_r == to_r {
            return Ok(val.to_owned());
        }
        let (fbits, fsigned) = self.ctx.int_bits_signed(from_r)?;
        let (tbits, _) = self.ctx.int_bits_signed(to_r)?;
        let fit = self.llvm_ty(from_r)?;
        let tit = self.llvm_ty(to_r)?;
        if fit == tit {
            return Ok(val.to_owned());
        }
        let r = self.v();
        if tbits < fbits {
            self.line(format!("{r} = trunc {fit} {val} to {tit}"));
        } else if fsigned {
            self.line(format!("{r} = sext {fit} {val} to {tit}"));
        } else {
            self.line(format!("{r} = zext {fit} {val} to {tit}"));
        }
        Ok(r)
    }

    fn widen_i64(&mut self, from_ty: TypeId, val: &str) -> DiagnosticResult<String> {
        let resolved = self.ctx.resolved(from_ty);
        match self.ctx.kind(resolved)? {
            TypeKind::Int { width: _, signed } => {
                let it = self.llvm_ty(resolved)?;
                if it == "i64" {
                    return Ok(val.to_owned());
                }
                let r = self.v();
                if *signed {
                    self.line(format!("{r} = sext {it} {val} to i64"));
                } else {
                    self.line(format!("{r} = zext {it} {val} to i64"));
                }
                Ok(r)
            }
            TypeKind::Bool => {
                let r = self.v();
                self.line(format!("{r} = zext i1 {val} to i64"));
                Ok(r)
            }
            _ => Ok(val.to_owned()),
        }
    }

    // ------------------------------------------------------------- int ops

    fn emit_int_op(
        &mut self,
        ty: TypeId,
        op: IntOp,
        overflow: OverflowMode,
        _source: &utiny_base::diagnostic::SourceSpan,
    ) -> DiagnosticResult<()> {
        let (bits, signed) = self.ctx.int_bits_signed(ty)?;
        let it = self.llvm_ty(ty)?;
        let safety = self.em.opts.safety_checks;
        match op {
            IntOp::Neg => {
                let (_, a) = self.pop()?;
                if safety && signed && matches!(overflow, OverflowMode::Checked) {
                    let min_val = sign_bit_value(bits);
                    let c = self.v();
                    self.line(format!("{c} = icmp ne {it} {a}, {min_val}"));
                    self.guard(c, "utiny_rt_trap_overflow");
                }
                let r = self.v();
                self.line(format!("{r} = sub {it} 0, {a}"));
                self.push(ty, r);
            }
            IntOp::BitNot => {
                let (_, a) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = xor {it} {a}, -1"));
                self.push(ty, r);
            }
            IntOp::Shl | IntOp::Shr => {
                let (bty, b0) = self.pop()?;
                let (_, a) = self.pop()?;
                // LLVM requires both shift operands to share the same integer type.
                let b = self.coerce_int(bty, &b0, ty)?;
                if safety {
                    let c = self.v();
                    self.line(format!("{c} = icmp ult {it} {b}, {bits}"));
                    self.guard(c, "utiny_rt_trap_shift");
                }
                let r = self.v();
                let name = match (op, signed) {
                    (IntOp::Shl, _) => "shl",
                    (IntOp::Shr, true) => "ashr",
                    (IntOp::Shr, false) => "lshr",
                    _ => unreachable!(),
                };
                self.line(format!("{r} = {name} {it} {a}, {b}"));
                self.push(ty, r);
            }
            IntOp::Div | IntOp::Rem => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                if safety {
                    let c = self.v();
                    self.line(format!("{c} = icmp ne {it} {b}, 0"));
                    self.guard(c, "utiny_rt_trap_div0");
                    if signed {
                        let min_val = sign_bit_value(bits);
                        let c1 = self.v();
                        self.line(format!("{c1} = icmp ne {it} {a}, {min_val}"));
                        let c2 = self.v();
                        self.line(format!("{c2} = icmp ne {it} {b}, -1"));
                        let c3 = self.v();
                        self.line(format!("{c3} = or i1 {c1}, {c2}"));
                        self.guard(c3, "utiny_rt_trap_overflow");
                    }
                }
                let r = self.v();
                let name = match (op, signed) {
                    (IntOp::Div, true) => "sdiv",
                    (IntOp::Rem, true) => "srem",
                    (IntOp::Div, false) => "udiv",
                    (IntOp::Rem, false) => "urem",
                    _ => unreachable!(),
                };
                self.line(format!("{r} = {name} {it} {a}, {b}"));
                self.push(ty, r);
            }
            IntOp::Add | IntOp::Sub | IntOp::Mul => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let base = match op {
                    IntOp::Add => "add",
                    IntOp::Sub => "sub",
                    IntOp::Mul => "mul",
                    _ => unreachable!(),
                };
                if safety && signed && matches!(overflow, OverflowMode::Checked) {
                    let p = if signed { "s" } else { "u" };
                    self.em.decl(format!(
                        "declare {{{it}, i1}} @llvm.{p}{base}.with.overflow.i{bits}({it}, {it})"
                    ));
                    let r = self.v();
                    self.line(format!(
                        "{r} = call {{{it}, i1}} @llvm.{p}{base}.with.overflow.i{bits}({it} {a}, {it} {b})"
                    ));
                    let ov = self.v();
                    self.line(format!("{ov} = extractvalue {{{it}, i1}} {r}, 1"));
                    let notov = self.v();
                    self.line(format!("{notov} = xor i1 {ov}, 1"));
                    self.guard(notov, "utiny_rt_trap_overflow");
                    let val = self.v();
                    self.line(format!("{val} = extractvalue {{{it}, i1}} {r}, 0"));
                    self.push(ty, val);
                } else {
                    let r = self.v();
                    self.line(format!("{r} = {base} {it} {a}, {b}"));
                    self.push(ty, r);
                }
            }
            IntOp::BitAnd | IntOp::BitOr | IntOp::BitXor => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let name = match op {
                    IntOp::BitAnd => "and",
                    IntOp::BitOr => "or",
                    IntOp::BitXor => "xor",
                    _ => unreachable!(),
                };
                let r = self.v();
                self.line(format!("{r} = {name} {it} {a}, {b}"));
                self.push(ty, r);
            }
        }
        Ok(())
    }
}

// --- emit_builtin ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- builtins

    fn emit_builtin(
        &mut self,
        op: StdlibBuiltinOp,
        aux_ty: Option<TypeId>,
        _source: &utiny_base::diagnostic::SourceSpan,
    ) -> DiagnosticResult<()> {
        match op {
            StdlibBuiltinOp::WriteStdoutByte => {
                let (ity, v) = self.pop()?;
                let v32 = self.widen_i32(ity, &v)?;
                self.em.decl("declare i32 @putchar(i32)");
                self.line(format!("call i32 @putchar(i32 {v32})"));
                let i32_ty = self.find_int_ty(IntWidth::I32, true)?;
                self.push(i32_ty, v32);
            }
            StdlibBuiltinOp::WriteStdoutStr | StdlibBuiltinOp::WriteStderrStr => {
                let (_, s) = self.pop()?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64}} {s}, 1"));
                self.em.decl("declare i64 @fwrite(ptr, i64, i64, ptr)");
                let stream_global = stdout_global(
                    &self.em.triple,
                    matches!(op, StdlibBuiltinOp::WriteStderrStr),
                );
                self.em
                    .decl(format!("@\"{stream_global}\" = external global ptr"));
                let sg = self.v();
                self.line(format!("{sg} = load ptr, ptr @\"{stream_global}\""));
                self.line(format!(
                    "call i64 @fwrite(ptr {sp}, i64 1, i64 {sl}, ptr {sg})"
                ));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, sl);
            }
            StdlibBuiltinOp::AllocBytes => {
                let (ity, v) = self.pop()?;
                let v64 = self.widen_i64(ity, &v)?;
                self.em.decl_malloc();
                let sz = self.v();
                self.line(format!("{sz} = call i64 @llvm.umax.i64(i64 {v64}, i64 1)"));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {sz})"));
                self.push(aux_ty.unwrap_or(TypeId(13)), p);
            }
            StdlibBuiltinOp::ReallocBytes => {
                let (ity, sz) = self.pop()?;
                let (_, p) = self.pop()?;
                let sz64 = self.widen_i64(ity, &sz)?;
                self.em.decl("declare ptr @realloc(ptr, i64)");
                let r = self.v();
                self.line(format!("{r} = call ptr @realloc(ptr {p}, i64 {sz64})"));
                self.push(aux_ty.unwrap_or(TypeId(13)), r);
            }
            StdlibBuiltinOp::FreeBytes => {
                let (_, p) = self.pop()?;
                self.em.decl("declare void @free(ptr)");
                self.line(format!("call void @free(ptr {p})"));
            }
            StdlibBuiltinOp::MemCopy => {
                let (nty, n) = self.pop()?;
                let (_, src) = self.pop()?;
                let (_, dst) = self.pop()?;
                let n64 = self.widen_i64(nty, &n)?;
                self.em.decl("declare ptr @memcpy(ptr, ptr, i64)");
                self.line(format!("call ptr @memcpy(ptr {dst}, ptr {src}, i64 {n64})"));
                self.push(aux_ty.unwrap_or(TypeId(13)), dst);
            }
            StdlibBuiltinOp::MathSqrt
            | StdlibBuiltinOp::MathFloor
            | StdlibBuiltinOp::MathCeil
            | StdlibBuiltinOp::MathFabs
            | StdlibBuiltinOp::MathSin
            | StdlibBuiltinOp::MathCos
            | StdlibBuiltinOp::MathLog
            | StdlibBuiltinOp::MathExp
            | StdlibBuiltinOp::MathTan
            | StdlibBuiltinOp::MathRound
            | StdlibBuiltinOp::MathTrunc => {
                let (_, a) = self.pop()?;
                let name = match op {
                    StdlibBuiltinOp::MathSqrt => "sqrt",
                    StdlibBuiltinOp::MathFloor => "floor",
                    StdlibBuiltinOp::MathCeil => "ceil",
                    StdlibBuiltinOp::MathFabs => "fabs",
                    StdlibBuiltinOp::MathSin => "sin",
                    StdlibBuiltinOp::MathCos => "cos",
                    StdlibBuiltinOp::MathLog => "log",
                    StdlibBuiltinOp::MathExp => "exp",
                    StdlibBuiltinOp::MathTan => "tan",
                    StdlibBuiltinOp::MathRound => "round",
                    StdlibBuiltinOp::MathTrunc => "trunc",
                    _ => unreachable!(),
                };
                self.em.decl(format!("declare double @{name}(double)"));
                let r = self.v();
                self.line(format!("{r} = call double @{name}(double {a})"));
                let c = self.canon_nan(&r, FloatWidth::F64);
                let f64_ty = TypeId(11);
                self.push(f64_ty, c);
            }
            StdlibBuiltinOp::MathPow | StdlibBuiltinOp::MathFmod | StdlibBuiltinOp::MathAtan2 => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let name = match op {
                    StdlibBuiltinOp::MathPow => "pow",
                    StdlibBuiltinOp::MathFmod => "fmod",
                    StdlibBuiltinOp::MathAtan2 => "atan2",
                    _ => unreachable!(),
                };
                self.em
                    .decl(format!("declare double @{name}(double, double)"));
                let r = self.v();
                self.line(format!("{r} = call double @{name}(double {a}, double {b})"));
                let c = self.canon_nan(&r, FloatWidth::F64);
                self.push(TypeId(11), c);
            }
            StdlibBuiltinOp::FormatI64 => {
                let (ity, v) = self.pop()?;
                let v64 = self.widen_i64(ity, &v)?;
                self.rt_str_fn("utiny_format_i64", "{ptr, i64}", &["i64"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_format_i64(i64 {v64})"
                ));
                self.push(TypeId(14), r);
            }
            StdlibBuiltinOp::FormatU64 => {
                let (_, v) = self.pop()?;
                let to = self.llvm_ty(TypeId(9))?;
                let mut val = v;
                if to != "i64" {
                    let r = self.v();
                    let from_ty = self.pop().map(|x| x.0).unwrap_or(TypeId(9));
                    let _ = from_ty;
                    self.line(format!("{r} = zext i32 {val} to i64"));
                    val = r;
                }
                self.rt_str_fn("utiny_format_u64", "{ptr, i64}", &["i64"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_format_u64(i64 {val})"
                ));
                self.push(TypeId(14), r);
            }
            StdlibBuiltinOp::FormatF64 => {
                let (_, v) = self.pop()?;
                self.rt_str_fn("utiny_format_f64", "{ptr, i64}", &["double"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_format_f64(double {v})"
                ));
                self.push(TypeId(14), r);
            }
            StdlibBuiltinOp::FormatF64Prec => {
                let (pty, pv) = self.pop()?;
                let (_, v) = self.pop()?;
                let p32 = self.widen_i32(pty, &pv)?;
                self.rt_str_fn("utiny_format_f64_prec", "{ptr, i64}", &["double", "i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_format_f64_prec(double {v}, i32 {p32})"
                ));
                self.push(TypeId(14), r);
            }
            StdlibBuiltinOp::ParseI64 => {
                let (_, s) = self.pop()?;
                self.rt_str_fn("utiny_parse_i64", "{i64, i1}", &["{ptr, i64}"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{i64, i1}} @utiny_parse_i64({{ptr, i64}} {s})"
                ));
                let iv = self.v();
                self.line(format!("{iv} = extractvalue {{i64, i1}} {r}, 0"));
                let ok = self.v();
                self.line(format!("{ok} = extractvalue {{i64, i1}} {r}, 1"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, iv);
                self.push(TypeId(1), ok);
            }
            StdlibBuiltinOp::ParseF64 => {
                let (_, s) = self.pop()?;
                self.rt_str_fn("utiny_parse_f64", "{double, i1}", &["{ptr, i64}"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{double, i1}} @utiny_parse_f64({{ptr, i64}} {s})"
                ));
                let fv = self.v();
                self.line(format!("{fv} = extractvalue {{double, i1}} {r}, 0"));
                let ok = self.v();
                self.line(format!("{ok} = extractvalue {{double, i1}} {r}, 1"));
                self.push(TypeId(11), fv);
                self.push(TypeId(1), ok);
            }
            StdlibBuiltinOp::Utf8CharLen => {
                let (_, s) = self.pop()?;
                self.rt_str_fn("utiny_utf8_len", "i64", &["{ptr, i64}"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_utf8_len({{ptr, i64}} {s})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            StdlibBuiltinOp::Utf8DecodeChar => {
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let off = self.widen_i64(ity, &iv)?;
                self.rt_str_fn("utiny_utf8_decode", "{i32, i64}", &["{ptr, i64}", "i64"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{i32, i64}} @utiny_utf8_decode({{ptr, i64}} {s}, i64 {off})"
                ));
                let cp = self.v();
                self.line(format!("{cp} = extractvalue {{i32, i64}} {r}, 0"));
                let w = self.v();
                self.line(format!("{w} = extractvalue {{i32, i64}} {r}, 1"));
                let u32_ty = self.find_int_ty(IntWidth::I32, false)?;
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(u32_ty, cp);
                self.push(i64_ty, w);
            }
            StdlibBuiltinOp::Utf8EncodeChar => {
                let (ity, v) = self.pop()?;
                let v32 = self.widen_i32(ity, &v)?;
                self.rt_str_fn("utiny_utf8_encode", "{ptr, i64}", &["i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_utf8_encode(i32 {v32})"
                ));
                self.push(TypeId(14), r);
            }
        }
        Ok(())
    }

    fn widen_i32(&mut self, from_ty: TypeId, val: &str) -> DiagnosticResult<String> {
        let resolved = self.ctx.resolved(from_ty);
        let it = self.llvm_ty(resolved)?;
        if it == "i32" {
            return Ok(val.to_owned());
        }
        let r = self.v();
        match self.ctx.kind(resolved)? {
            TypeKind::Int { signed, .. } => {
                if *signed {
                    self.line(format!("{r} = sext {it} {val} to i32"));
                } else {
                    self.line(format!("{r} = zext {it} {val} to i32"));
                }
            }
            TypeKind::Bool => {
                self.line(format!("{r} = zext i1 {val} to i32"));
            }
            _ => {
                self.line(format!("{r} = trunc {it} {val} to i32"));
            }
        }
        Ok(r)
    }
}

// --- emit_cast ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_cast(
        &mut self,
        from: TypeId,
        to: TypeId,
        mode: CastMode,
        _source: &utiny_base::diagnostic::SourceSpan,
    ) -> DiagnosticResult<()> {
        let (_, v) = self.pop()?;
        let from_r = self.ctx.resolved(from);
        let to_r = self.ctx.resolved(to);
        let to_llvm = self.llvm_ty(to_r)?;
        match mode {
            CastMode::IntToInt => {
                let (fbits, fsigned) = self.ctx.int_bits_signed(from_r)?;
                let (tbits, _) = self.ctx.int_bits_signed(to_r)?;
                let from_llvm = self.llvm_ty(from_r)?;
                let r = self.v();
                if tbits < fbits {
                    self.line(format!("{r} = trunc {from_llvm} {v} to {to_llvm}"));
                } else if tbits > fbits {
                    if fsigned {
                        self.line(format!("{r} = sext {from_llvm} {v} to {to_llvm}"));
                    } else {
                        self.line(format!("{r} = zext {from_llvm} {v} to {to_llvm}"));
                    }
                } else {
                    self.push(to_r, v);
                    return Ok(());
                }
                self.push(to_r, r);
            }
            CastMode::IntToFloat => {
                let (_, fsigned) = self.ctx.int_bits_signed(from_r)?;
                let from_llvm = self.llvm_ty(from_r)?;
                let r = self.v();
                if fsigned {
                    self.line(format!("{r} = sitofp {from_llvm} {v} to {to_llvm}"));
                } else {
                    self.line(format!("{r} = uitofp {from_llvm} {v} to {to_llvm}"));
                }
                self.push(to_r, r);
            }
            CastMode::FloatToIntC11 => {
                let from_llvm = self.llvm_ty(from_r)?;
                let from_width = match self.ctx.kind(from_r)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let (tbits, tsigned) = self.ctx.int_bits_signed(to_r)?;
                if self.em.opts.safety_checks {
                    let (min_fp, max_fp) = float_int_bounds(from_width, tbits, tsigned);
                    let c1 = self.v();
                    self.line(format!("{c1} = fcmp oge {from_llvm} {v}, {min_fp}"));
                    let c2 = self.v();
                    self.line(format!("{c2} = fcmp olt {from_llvm} {v}, {max_fp}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_cast");
                }
                let r = self.v();
                if tsigned {
                    self.line(format!("{r} = fptosi {from_llvm} {v} to {to_llvm}"));
                } else {
                    self.line(format!("{r} = fptoui {from_llvm} {v} to {to_llvm}"));
                }
                self.push(to_r, r);
            }
            CastMode::FloatToIntGo => {
                let from_llvm = self.llvm_ty(from_r)?;
                let from_width = match self.ctx.kind(from_r)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let (tbits, tsigned) = self.ctx.int_bits_signed(to_r)?;
                let (min_fp, max_fp) = float_int_bounds(from_width, tbits, tsigned);
                let isnan = self.v();
                self.line(format!("{isnan} = fcmp uno {from_llvm} {v}, {v}"));
                let lo = self.v();
                self.line(format!("{lo} = fcmp olt {from_llvm} {v}, {min_fp}"));
                let hi = self.v();
                self.line(format!("{hi} = fcmp oge {from_llvm} {v}, {max_fp}"));
                let min_c = go_int_min_const(tbits, tsigned);
                let max_c = go_int_max_const(tbits, tsigned);
                // convert for the in-range case
                let conv = self.v();
                if tsigned {
                    self.line(format!("{conv} = fptosi {from_llvm} {v} to {to_llvm}"));
                } else {
                    self.line(format!("{conv} = fptoui {from_llvm} {v} to {to_llvm}"));
                }
                let s1b = self.v();
                self.line(format!(
                    "{s1b} = select i1 {lo}, {to_llvm} {min_c}, {to_llvm} {conv}"
                ));
                let s2 = self.v();
                self.line(format!(
                    "{s2} = select i1 {hi}, {to_llvm} {max_c}, {to_llvm} {s1b}"
                ));
                let s3 = self.v();
                self.line(format!(
                    "{s3} = select i1 {isnan}, {to_llvm} 0, {to_llvm} {s2}"
                ));
                self.push(to_r, s3);
            }
            CastMode::FloatToFloat => {
                let from_llvm = self.llvm_ty(from_r)?;
                let to_width = match self.ctx.kind(to_r)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let from_width = match self.ctx.kind(from_r)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                if from_width == to_width {
                    self.push(to_r, v);
                    return Ok(());
                }
                let r = self.v();
                match (from_width, to_width) {
                    (FloatWidth::F64, FloatWidth::F32) => {
                        self.line(format!("{r} = fptrunc {from_llvm} {v} to {to_llvm}"));
                        let c = self.canon_nan(&r, FloatWidth::F32);
                        self.push(to_r, c);
                    }
                    _ => {
                        self.line(format!("{r} = fpext {from_llvm} {v} to {to_llvm}"));
                        self.push(to_r, r);
                    }
                }
            }
            CastMode::ScalarToBool => {
                let from_llvm = self.llvm_ty(from_r)?;
                let r = self.v();
                match self.ctx.kind(from_r)? {
                    TypeKind::Float { .. } => {
                        self.line(format!("{r} = fcmp une {from_llvm} {v}, 0.0"));
                    }
                    TypeKind::Complex { elem } => {
                        let ft = match elem {
                            FloatWidth::F32 => "float",
                            FloatWidth::F64 => "double",
                        };
                        let re = self.v();
                        self.line(format!("{re} = extractvalue {from_llvm} {v}, 0"));
                        let im = self.v();
                        self.line(format!("{im} = extractvalue {from_llvm} {v}, 1"));
                        let cre = self.v();
                        self.line(format!("{cre} = fcmp une {ft} {re}, 0.0"));
                        let cim = self.v();
                        self.line(format!("{cim} = fcmp une {ft} {im}, 0.0"));
                        self.line(format!("{r} = or i1 {cre}, {cim}"));
                    }
                    TypeKind::Pointer { .. }
                    | TypeKind::Func {
                        is_closure: false, ..
                    } => {
                        // `if (ptr)` truthiness is `ptr != null` (LLVM requires the
                        // null literal, not integer `0`, for a pointer comparison).
                        self.line(format!("{r} = icmp ne {from_llvm} {v}, null"));
                    }
                    _ => {
                        self.line(format!("{r} = icmp ne {from_llvm} {v}, 0"));
                    }
                }
                self.push(to_r, r);
            }
            CastMode::BoolToInt => {
                let r = self.v();
                self.line(format!("{r} = zext i1 {v} to {to_llvm}"));
                self.push(to_r, r);
            }
            CastMode::FloatToComplex => {
                let from_width = match self.ctx.kind(from_r)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let to_width = match self.ctx.kind(to_r)? {
                    TypeKind::Complex { elem } => *elem,
                    _ => unreachable!(),
                };
                let ft = match to_width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let re = match (from_width, to_width) {
                    (FloatWidth::F32, FloatWidth::F64) => {
                        let c = self.v();
                        self.line(format!("{c} = fpext float {v} to double"));
                        c
                    }
                    (FloatWidth::F64, FloatWidth::F32) => {
                        let c = self.v();
                        self.line(format!("{c} = fptrunc double {v} to float"));
                        self.canon_nan(&c, FloatWidth::F32)
                    }
                    _ => v,
                };
                let a = self.v();
                self.line(format!("{a} = insertvalue {to_llvm} undef, {ft} {re}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {to_llvm} {a}, {ft} 0.0, 1"));
                self.push(to_r, b);
            }
            CastMode::ComplexToComplex => {
                let from_width = match self.ctx.kind(from_r)? {
                    TypeKind::Complex { elem } => *elem,
                    _ => unreachable!(),
                };
                let to_width = match self.ctx.kind(to_r)? {
                    TypeKind::Complex { elem } => *elem,
                    _ => unreachable!(),
                };
                if from_width == to_width {
                    self.push(to_r, v);
                    return Ok(());
                }
                let fft = match from_width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let tft = match to_width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let conv = if matches!((from_width, to_width), (FloatWidth::F64, FloatWidth::F32)) {
                    "fptrunc"
                } else {
                    "fpext"
                };
                let from_llvm = self.llvm_ty(from_r)?;
                let re = self.v();
                self.line(format!("{re} = extractvalue {from_llvm} {v}, 0"));
                let im = self.v();
                self.line(format!("{im} = extractvalue {from_llvm} {v}, 1"));
                let re2 = self.v();
                self.line(format!("{re2} = {conv} {fft} {re} to {tft}"));
                let im2 = self.v();
                self.line(format!("{im2} = {conv} {fft} {im} to {tft}"));
                let a = self.v();
                self.line(format!("{a} = insertvalue {to_llvm} undef, {tft} {re2}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {to_llvm} {a}, {tft} {im2}, 1"));
                self.push(to_r, b);
            }
            CastMode::PtrToPtr => self.push(to_r, v),
            CastMode::PtrToInt => {
                let from_llvm = self.llvm_ty(from_r)?;
                let r = self.v();
                self.line(format!("{r} = ptrtoint {from_llvm} {v} to {to_llvm}"));
                self.push(to_r, r);
            }
            CastMode::StrToPtr => {
                // ConstString lowers to a {ptr, i64} fat value; a char* view is its address field.
                let fat = self.llvm_ty(from_r)?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {fat} {v}, 0"));
                self.push(to_r, r);
            }
            CastMode::IntToPtr => {
                let from_llvm = self.llvm_ty(from_r)?;
                let r = self.v();
                self.line(format!("{r} = inttoptr {from_llvm} {v} to {to_llvm}"));
                self.push(to_r, r);
            }
            CastMode::BytesToString => self.emit_bytes_to_string(&v, to_r),
            CastMode::StringToBytes => self.emit_string_to_bytes(&v, to_r),
            CastMode::RunesToString => {
                // pops []rune slice -> build UTF-8 string via rt_core helper
                self.rt_str_fn("utiny_runes_to_str", "{ptr, i64}", &["ptr", "i64"]);
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {v}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {v}, 1"));
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_runes_to_str(ptr {sp}, i64 {sl})"
                ));
                self.push(to_r, r);
            }
            CastMode::StringToRunes => {
                // 24-byte slice results are passed through an explicit out-pointer
                // (ABI-safe on arm64 & x86_64; avoids sret vs register-return mismatch).
                self.rt_str_fn("utiny_str_to_runes", "void", &["{ptr, i64}", "ptr"]);
                let slot = self.v();
                self.line(format!("{slot} = alloca {{ptr, i64, i64}}, align 8"));
                self.line(format!(
                    "call void @utiny_str_to_runes({{ptr, i64}} {v}, ptr {slot})"
                ));
                let r = self.v();
                self.line(format!("{r} = load {{ptr, i64, i64}}, ptr {slot}, align 8"));
                self.push(to_r, r);
            }
            CastMode::RuneToString => {
                self.rt_str_fn("utiny_utf8_encode", "{ptr, i64}", &["i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_utf8_encode(i32 {v})"
                ));
                self.push(to_r, r);
            }
            CastMode::ChanToDir => {
                // Channel directionality is checked statically; the native handle is `ptr`.
                self.push(to_r, v);
            }
        }
        Ok(())
    }
}

// --- emit_cast_slices ---
// Slice↔string aggregate casts for the LLVM-IR codegen path, split out of
// `emit_cast.rs` to keep that dispatch file within the layout budget.

impl<'e, 'a> FuncCodegen<'e, 'a> {
    /// `[]byte {ptr, len, cap} -> string {ptr, len}` (copies backing bytes).
    fn emit_bytes_to_string(&mut self, v: &str, to_r: TypeId) {
        let sp = self.v();
        self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {v}, 0"));
        let sl = self.v();
        self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {v}, 1"));
        let buf = self.copy_bytes(&sp, &sl);
        let a = self.v();
        self.line(format!(
            "{a} = insertvalue {{ptr, i64}} undef, ptr {buf}, 0"
        ));
        let b = self.v();
        self.line(format!("{b} = insertvalue {{ptr, i64}} {a}, i64 {sl}, 1"));
        self.push(to_r, b);
    }

    /// `string {ptr, len} -> []byte {ptr, len, cap=len}` (copies backing bytes).
    fn emit_string_to_bytes(&mut self, v: &str, to_r: TypeId) {
        let sp = self.v();
        self.line(format!("{sp} = extractvalue {{ptr, i64}} {v}, 0"));
        let sl = self.v();
        self.line(format!("{sl} = extractvalue {{ptr, i64}} {v}, 1"));
        let buf = self.copy_bytes(&sp, &sl);
        let a = self.v();
        self.line(format!(
            "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {buf}, 0"
        ));
        let b = self.v();
        self.line(format!(
            "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {sl}, 1"
        ));
        let c = self.v();
        self.line(format!(
            "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {sl}, 2"
        ));
        self.push(to_r, c);
    }

    fn copy_bytes(&mut self, src: &str, len: &str) -> String {
        self.em.decl_malloc();
        self.em.decl("declare ptr @memcpy(ptr, ptr, i64)");
        self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
        let sz = self.v();
        self.line(format!("{sz} = call i64 @llvm.umax.i64(i64 {len}, i64 1)"));
        let buf = self.v();
        self.line(format!("{buf} = call ptr @malloc(i64 {sz})"));
        // Guard against memcpy(buf, NULL, 0) on nil slices (C11 7.24.1p2 / UBSan).
        let nonempty = self.v();
        self.line(format!("{nonempty} = icmp sgt i64 {len}, 0"));
        let n = self.trap_counter;
        self.trap_counter += 1;
        self.line(format!(
            "br i1 {nonempty}, label %bcopy{n}, label %bdone{n}"
        ));
        let _ = writeln!(self.out, "bcopy{n}:");
        self.line(format!("call ptr @memcpy(ptr {buf}, ptr {src}, i64 {len})"));
        self.line(format!("br label %bdone{n}"));
        let _ = writeln!(self.out, "bdone{n}:");
        buf
    }
}

// --- emit_complex_op ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- complex ops

    fn emit_complex_op(&mut self, ty: TypeId, op: ComplexOp) -> DiagnosticResult<()> {
        let width = match self.ctx.kind(ty)? {
            TypeKind::Complex { elem } => *elem,
            _ => unreachable!(),
        };
        let ft = match width {
            FloatWidth::F32 => "float",
            FloatWidth::F64 => "double",
        };
        let ct = self.llvm_ty(ty)?;
        let fty = match width {
            FloatWidth::F32 => self.find_float_ty(FloatWidth::F32)?,
            FloatWidth::F64 => self.find_float_ty(FloatWidth::F64)?,
        };
        match op {
            ComplexOp::Make => {
                let (_, im) = self.pop()?;
                let (_, re) = self.pop()?;
                let a = self.v();
                self.line(format!("{a} = insertvalue {ct} undef, {ft} {re}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {ct} {a}, {ft} {im}, 1"));
                self.push(ty, b);
            }
            ComplexOp::Real => {
                let (_, c) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {ct} {c}, 0"));
                self.push(fty, r);
            }
            ComplexOp::Imag => {
                let (_, c) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {ct} {c}, 1"));
                self.push(fty, r);
            }
            ComplexOp::Neg => {
                let (_, c) = self.pop()?;
                let re = self.v();
                self.line(format!("{re} = extractvalue {ct} {c}, 0"));
                let im = self.v();
                self.line(format!("{im} = extractvalue {ct} {c}, 1"));
                let nre = self.v();
                self.line(format!("{nre} = fneg {ft} {re}"));
                let nim = self.v();
                self.line(format!("{nim} = fneg {ft} {im}"));
                let a = self.v();
                self.line(format!("{a} = insertvalue {ct} undef, {ft} {nre}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {ct} {a}, {ft} {nim}, 1"));
                self.push(ty, b);
            }
            ComplexOp::Add | ComplexOp::Sub => {
                let (_, y) = self.pop()?;
                let (_, x) = self.pop()?;
                let fname = match op {
                    ComplexOp::Add => "fadd",
                    _ => "fsub",
                };
                let xr = self.v();
                self.line(format!("{xr} = extractvalue {ct} {x}, 0"));
                let xi = self.v();
                self.line(format!("{xi} = extractvalue {ct} {x}, 1"));
                let yr = self.v();
                self.line(format!("{yr} = extractvalue {ct} {y}, 0"));
                let yi = self.v();
                self.line(format!("{yi} = extractvalue {ct} {y}, 1"));
                let rr = self.v();
                self.line(format!("{rr} = {fname} {ft} {xr}, {yr}"));
                let ri = self.v();
                self.line(format!("{ri} = {fname} {ft} {xi}, {yi}"));
                let cr = self.canon_nan(&rr, width);
                let ci = self.canon_nan(&ri, width);
                let a = self.v();
                self.line(format!("{a} = insertvalue {ct} undef, {ft} {cr}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {ct} {a}, {ft} {ci}, 1"));
                self.push(ty, b);
            }
            ComplexOp::Mul | ComplexOp::Div => {
                let (_, y) = self.pop()?;
                let (_, x) = self.pop()?;
                let xr = self.v();
                self.line(format!("{xr} = extractvalue {ct} {x}, 0"));
                let xi = self.v();
                self.line(format!("{xi} = extractvalue {ct} {x}, 1"));
                let yr = self.v();
                self.line(format!("{yr} = extractvalue {ct} {y}, 0"));
                let yi = self.v();
                self.line(format!("{yi} = extractvalue {ct} {y}, 1"));
                let (rr, ri);
                if matches!(op, ComplexOp::Mul) {
                    let t1 = self.v();
                    self.line(format!("{t1} = fmul {ft} {xr}, {yr}"));
                    let t2 = self.v();
                    self.line(format!("{t2} = fmul {ft} {xi}, {yi}"));
                    let t3 = self.v();
                    self.line(format!("{t3} = fmul {ft} {xr}, {yi}"));
                    let t4 = self.v();
                    self.line(format!("{t4} = fmul {ft} {xi}, {yr}"));
                    let r1 = self.v();
                    self.line(format!("{r1} = fsub {ft} {t1}, {t2}"));
                    let r2 = self.v();
                    self.line(format!("{r2} = fadd {ft} {t3}, {t4}"));
                    rr = r1;
                    ri = r2;
                } else {
                    let d1 = self.v();
                    self.line(format!("{d1} = fmul {ft} {yr}, {yr}"));
                    let d2 = self.v();
                    self.line(format!("{d2} = fmul {ft} {yi}, {yi}"));
                    let den = self.v();
                    self.line(format!("{den} = fadd {ft} {d1}, {d2}"));
                    let n1 = self.v();
                    self.line(format!("{n1} = fmul {ft} {xr}, {yr}"));
                    let n2 = self.v();
                    self.line(format!("{n2} = fmul {ft} {xi}, {yi}"));
                    let nre = self.v();
                    self.line(format!("{nre} = fadd {ft} {n1}, {n2}"));
                    let n3 = self.v();
                    self.line(format!("{n3} = fmul {ft} {xi}, {yr}"));
                    let n4 = self.v();
                    self.line(format!("{n4} = fmul {ft} {xr}, {yi}"));
                    let nim = self.v();
                    self.line(format!("{nim} = fsub {ft} {n3}, {n4}"));
                    let r1 = self.v();
                    self.line(format!("{r1} = fdiv {ft} {nre}, {den}"));
                    let r2 = self.v();
                    self.line(format!("{r2} = fdiv {ft} {nim}, {den}"));
                    rr = r1;
                    ri = r2;
                }
                let cr = self.canon_nan(&rr, width);
                let ci = self.canon_nan(&ri, width);
                let a = self.v();
                self.line(format!("{a} = insertvalue {ct} undef, {ft} {cr}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {ct} {a}, {ft} {ci}, 1"));
                self.push(ty, b);
            }
        }
        Ok(())
    }

    fn find_float_ty(&self, width: FloatWidth) -> DiagnosticResult<TypeId> {
        Ok(match width {
            FloatWidth::F32 => TypeId(10),
            FloatWidth::F64 => TypeId(11),
        })
    }
}

// --- emit_dyn_box ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------ DynValue lowering

    /// `DynBox { from_ty }`: box the popped static value into a `utiny_dyn_t*`
    /// (`box_vm_value` parity). DynValue inputs pass through unchanged.
    fn emit_dyn_box(&mut self, from_ty: TypeId) -> DiagnosticResult<()> {
        let dyn_ty = self.dyn_ty()?;
        let resolved = self.ctx.resolved(from_ty);
        let kind = self.ctx.kind(resolved)?.clone();
        let (_, val) = self.pop()?;
        let r = self.v();
        match &kind {
            TypeKind::DynValue => {
                // already boxed: identity
                self.push(dyn_ty, val);
                return Ok(());
            }
            TypeKind::Bool => {
                self.rt_str_fn("utiny_dyn_bool", "ptr", &["i32"]);
                let e = self.v();
                self.line(format!("{e} = zext i1 {val} to i32"));
                self.line(format!("{r} = call ptr @utiny_dyn_bool(i32 {e})"));
            }
            TypeKind::Int { width, signed } => {
                // sign/zero-extend to i64 then box as bigint.
                let ext = if *width == IntWidth::I64 {
                    val.clone()
                } else {
                    let e = self.v();
                    let op = if *signed { "sext" } else { "zext" };
                    self.line(format!("{e} = {op} i{} {val} to i64", width.bits()));
                    e
                };
                self.rt_str_fn("utiny_dyn_int_i64", "ptr", &["i64"]);
                self.line(format!("{r} = call ptr @utiny_dyn_int_i64(i64 {ext})"));
            }
            TypeKind::Enum { .. } => {
                let (bits, signed) = self.ctx.int_bits_signed(resolved)?;
                let ext = if bits == 64 {
                    val.clone()
                } else {
                    let e = self.v();
                    let op = if signed { "sext" } else { "zext" };
                    self.line(format!("{e} = {op} i{bits} {val} to i64"));
                    e
                };
                self.rt_str_fn("utiny_dyn_int_i64", "ptr", &["i64"]);
                self.line(format!("{r} = call ptr @utiny_dyn_int_i64(i64 {ext})"));
            }
            TypeKind::Float { width } => {
                // widen f32 -> f64 bits (VM `box_vm_value` canonicalizes to f64)
                let bits64 = self.v();
                match width {
                    FloatWidth::F32 => {
                        let w = self.v();
                        self.line(format!("{w} = fpext float {val} to double"));
                        self.line(format!("{bits64} = bitcast double {w} to i64"));
                    }
                    FloatWidth::F64 => {
                        self.line(format!("{bits64} = bitcast double {val} to i64"));
                    }
                }
                self.rt_str_fn("utiny_dyn_float_bits", "ptr", &["i64"]);
                self.line(format!(
                    "{r} = call ptr @utiny_dyn_float_bits(i64 {bits64})"
                ));
            }
            TypeKind::Complex { elem } => {
                // {re, im} -> widen to f64 pair bits
                let cx_llvm = self.llvm_ty(resolved)?;
                let re = self.v();
                self.line(format!("{re} = extractvalue {cx_llvm} {val}, 0"));
                let im = self.v();
                self.line(format!("{im} = extractvalue {cx_llvm} {val}, 1"));
                let (re64, im64) = match elem {
                    FloatWidth::F32 => {
                        let a = self.v();
                        self.line(format!("{a} = fpext float {re} to double"));
                        let b = self.v();
                        self.line(format!("{b} = fpext float {im} to double"));
                        (a, b)
                    }
                    FloatWidth::F64 => (re, im),
                };
                let rb = self.v();
                self.line(format!("{rb} = bitcast double {re64} to i64"));
                let ib = self.v();
                self.line(format!("{ib} = bitcast double {im64} to i64"));
                self.rt_str_fn("utiny_dyn_complex_bits", "ptr", &["i64", "i64"]);
                self.line(format!(
                    "{r} = call ptr @utiny_dyn_complex_bits(i64 {rb}, i64 {ib})"
                ));
            }
            TypeKind::String => {
                // {ptr, i64} -> utiny_dyn_str(data, len)
                let dp = self.v();
                self.line(format!("{dp} = extractvalue {{ptr, i64}} {val}, 0"));
                let ln = self.v();
                self.line(format!("{ln} = extractvalue {{ptr, i64}} {val}, 1"));
                self.rt_str_fn("utiny_dyn_str", "ptr", &["ptr", "i64"]);
                self.line(format!("{r} = call ptr @utiny_dyn_str(ptr {dp}, i64 {ln})"));
            }
            TypeKind::Func { is_closure, .. } => {
                self.rt_str_fn("utiny_dyn_func", "ptr", &["i32", "ptr", "i32"]);
                // Recover the compile-time fn index recorded when the fn value was
                // created (ConstFunc / MakeClosure, propagated via locals).
                let idx = self.fn_val_to_idx.get(&val).copied().ok_or_else(|| {
                    native_codegen_error(
                        "E-NATIVE-UNSUPPORTED-INST",
                        format!("dynamic call target `{val}` is not a module-local function"),
                        "only functions defined in this program can be boxed for dynamic calls",
                    )
                })? as u32;
                // Only functions actually boxed as DynValue need a CallDyn dispatch case.
                self.em.dyn_call_fns.insert(idx as usize);
                if *is_closure {
                    // {ptr fn, ptr env} aggregate: env is the runtime second field.
                    let ep = self.v();
                    self.line(format!("{ep} = extractvalue {{ptr, ptr}} {val}, 1"));
                    self.line(format!(
                        "{r} = call ptr @utiny_dyn_func(i32 {idx}, ptr {ep}, i32 1)"
                    ));
                } else {
                    self.line(format!(
                        "{r} = call ptr @utiny_dyn_func(i32 {idx}, ptr null, i32 0)"
                    ));
                }
            }
            TypeKind::Unit => {
                // `None`/`NoneType` boxes to the Null dynamic value.
                self.rt_str_fn("utiny_dyn_null", "ptr", &[]);
                self.line(format!("{r} = call ptr @utiny_dyn_null()"));
            }
            _ => {
                return Err(native_codegen_error(
                    "E-NATIVE-UNSUPPORTED-TYPE",
                    format!(
                        "DynBox from static type {kind:?} is not yet supported by native lowering"
                    ),
                    "supported: bool/int/enum/float/complex/string/func/unit/dyn (containers via DynContainer)",
                ));
            }
        }
        self.push(dyn_ty, r);
        Ok(())
    }

    /// Recovers the IR function index for a function-pointer SSA value that names a
    /// global function symbol (produced by `ConstFunc`/`MakeClosure`).
    /// `DynConst { lit }`: materialize a constant dynamic value.
    fn emit_dyn_const(&mut self, lit: &utiny_ir::v2::inst::DynLiteral) -> DiagnosticResult<()> {
        use utiny_ir::v2::inst::DynLiteral as L;
        let dyn_ty = self.dyn_ty()?;
        let r = self.v();
        match lit {
            L::Null => {
                self.rt_str_fn("utiny_dyn_null", "ptr", &[]);
                self.line(format!("{r} = call ptr @utiny_dyn_null()"));
            }
            L::Bool(b) => {
                self.rt_str_fn("utiny_dyn_bool", "ptr", &["i32"]);
                let v = if *b { 1 } else { 0 };
                self.line(format!("{r} = call ptr @utiny_dyn_bool(i32 {v})"));
            }
            L::BigInt(dec) => {
                // intern the decimal literal as a string constant, parse at runtime
                let bytes = dec.as_bytes().to_vec();
                let gid = self.em.intern_string(&bytes);
                self.rt_str_fn("utiny_bigint_parse_decimal_n", "ptr", &["ptr", "i64"]);
                self.rt_str_fn("utiny_dyn_int_bigint", "ptr", &["ptr"]);
                let bp = self.v();
                self.line(format!(
                    "{bp} = getelementptr [{} x i8], ptr @\"str{gid}\", i64 0, i64 0",
                    bytes.len()
                ));
                let bi = self.v();
                self.line(format!(
                    "{bi} = call ptr @utiny_bigint_parse_decimal_n(ptr {bp}, i64 {})",
                    bytes.len()
                ));
                self.line(format!("{r} = call ptr @utiny_dyn_int_bigint(ptr {bi})"));
            }
            L::Float(bits) => {
                self.rt_str_fn("utiny_dyn_float_bits", "ptr", &["i64"]);
                self.line(format!("{r} = call ptr @utiny_dyn_float_bits(i64 {bits})"));
            }
            L::Complex { re_bits, im_bits } => {
                self.rt_str_fn("utiny_dyn_complex_bits", "ptr", &["i64", "i64"]);
                self.line(format!(
                    "{r} = call ptr @utiny_dyn_complex_bits(i64 {re_bits}, i64 {im_bits})"
                ));
            }
            L::Str(b) => {
                let gid = self.em.intern_string(b);
                self.rt_str_fn("utiny_dyn_str", "ptr", &["ptr", "i64"]);
                let dp = self.v();
                self.line(format!(
                    "{dp} = getelementptr [{} x i8], ptr @\"str{gid}\", i64 0, i64 0",
                    b.len()
                ));
                self.line(format!(
                    "{r} = call ptr @utiny_dyn_str(ptr {dp}, i64 {})",
                    b.len()
                ));
            }
            L::Bytes(b) => {
                let gid = self.em.intern_string(b);
                self.rt_str_fn("utiny_dyn_bytes", "ptr", &["ptr", "i64"]);
                let dp = self.v();
                self.line(format!(
                    "{dp} = getelementptr [{} x i8], ptr @\"str{gid}\", i64 0, i64 0",
                    b.len()
                ));
                self.line(format!(
                    "{r} = call ptr @utiny_dyn_bytes(ptr {dp}, i64 {})",
                    b.len()
                ));
            }
        }
        self.push(dyn_ty, r);
        Ok(())
    }
}

// --- emit_dyn_call_dispatch ---
impl<'a> Emitter<'a> {
    // ------------------------------------------------------ dynamic call dispatch

    /// Emits `@utiny_dyn_call_dispatch(ptr callee, i64 argc, ptr argv) -> ptr`, a
    /// switch over every dynamically-reachable function index (`dyn_call_fns`).
    /// Each case unpacks the namespace/closure env (first param) plus the fixed
    /// DynValue arguments and tail-calls the concrete function (`CallDyn` parity).
    fn emit_dyn_call_dispatch(
        &mut self,
        out: &mut String,
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        if self.dyn_call_fns.is_empty() {
            return Ok(());
        }
        self.rt("utiny_dyn_func_idx");
        self.rt("utiny_dyn_func_env");
        self.rt("utiny_dyn_func_has_env");
        self.decl("declare i32 @utiny_dyn_func_idx(ptr)".to_owned());
        self.decl("declare ptr @utiny_dyn_func_env(ptr)".to_owned());
        self.decl("declare i32 @utiny_dyn_func_has_env(ptr)".to_owned());
        self.decl("declare void @utiny_dyn_trap_bad_call() cold noreturn".to_owned());
        let vis = self.fn_visibility("");
        let _ = writeln!(
            out,
            "define {vis}ptr @utiny_dyn_call_dispatch(ptr %callee, i64 %argc, ptr %argv) {{"
        );
        let _ = writeln!(out, "entry:");
        let _ = writeln!(out, "  %idx = call i32 @utiny_dyn_func_idx(ptr %callee)");
        let _ = writeln!(out, "  %env = call ptr @utiny_dyn_func_env(ptr %callee)");
        let _ = writeln!(
            out,
            "  %has_env = call i32 @utiny_dyn_func_has_env(ptr %callee)"
        );
        let _ = writeln!(out, "  switch i32 %idx, label %trap [");
        let fns: Vec<usize> = self.dyn_call_fns.iter().copied().collect();
        for idx in &fns {
            let _ = writeln!(out, "    i32 {idx}, label %fn{idx}");
        }
        let _ = writeln!(out, "  ]");
        let _ = writeln!(out, "trap:");
        let _ = writeln!(out, "  call void @utiny_dyn_trap_bad_call()");
        let _ = writeln!(out, "  unreachable");
        let mut ctx = TyLower::new(self.table);
        for idx in &fns {
            let f = &ir.functions[*idx];
            let has_env = self.plan.expects_env.contains(idx);
            let env_off = usize::from(has_env);
            let ret = ctx.ret_ty(&f.results)?;
            let name = self.llvm_fn_name(ir, *idx);
            let _ = writeln!(out, "fn{idx}:");
            // build call args: [env (if any)] + argv[0..user_params]
            let mut call_args: Vec<String> = Vec::new();
            for (pi, &pty) in f.params.iter().enumerate() {
                let p_llvm = ctx.ty(pty)?;
                if has_env && pi == 0 {
                    call_args.push(format!("{p_llvm} %env"));
                } else {
                    let ai = pi - env_off;
                    let gp = format!("%av{idx}_{ai}");
                    let _ = writeln!(out, "  {gp} = getelementptr ptr, ptr %argv, i64 {ai}");
                    let av = format!("%avv{idx}_{ai}");
                    let _ = writeln!(out, "  {av} = load ptr, ptr {gp}, align 8");
                    call_args.push(format!("{p_llvm} {av}"));
                }
            }
            let fname = llvm_name(&name);
            if f.results.is_empty() {
                let _ = writeln!(out, "  call void {fname}({})", call_args.join(", "));
                let _ = writeln!(out, "  ret ptr null");
            } else {
                let _ = writeln!(
                    out,
                    "  %r{idx} = call {ret} {fname}({})",
                    call_args.join(", ")
                );
                let _ = writeln!(out, "  ret {ret} %r{idx}");
            }
        }
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        Ok(())
    }

    // ------------------------------------------------------ interface deep eq

    /// Emits the structural (deep) equality runtime for interface payloads
    /// (`vm_values_equal` parity, Phase 1 M3-d): one `__eq_<N>(ptr, ptr) -> i1`
    /// per concrete type plus a `@utiny_iface_deep_eq` switch dispatcher keyed by
    /// the descriptor's `concrete_ty` word. Identity-comparable payloads
    /// (slice/map/func/chan) fall back to null-identity exactly as the VM does.
    fn emit_iface_deep_eq(&mut self, out: &mut String, ir: &ProgramIrV2) -> DiagnosticResult<()> {
        // Collect every concrete type that can appear as an interface payload:
        // empty-interface identity descriptors + all itable concrete types.
        let mut concrete: BTreeSet<u32> = self.idesc_types.iter().copied().collect();
        for it in &ir.itables {
            concrete.insert(it.concrete_ty.0);
        }
        if concrete.is_empty()
            && self.needed_eq_types.is_empty()
            && self.needed_eq_c_types.is_empty()
        {
            return Ok(());
        }
        // Forward-declare the helpers referenced by eq bodies (String compare and
        // the nested-interface recursive dispatcher). Declarations are flushed
        // alongside the other runtime decls in `emit_string_globals`.
        self.rt("utiny_str_eq");
        self.decl("declare i8 @utiny_str_eq({ptr, i64}, {ptr, i64})".to_owned());
        // NOTE: `@utiny_iface_deep_eq` is defined below in this same module; LLVM
        // permits forward references to module-local function symbols, so no
        // explicit `declare` is needed (and one would collide with the `define`).
        // Emit per-type eq functions first (recursive), then the dispatcher.
        let ids: Vec<u32> = concrete.iter().copied().collect();
        for id in &ids {
            self.gen_eq_fn(out, TypeId(*id))?;
        }
        let extra_eq: Vec<TypeId> = self.needed_eq_types.iter().copied().collect();
        for ty in extra_eq {
            self.gen_eq_fn(out, ty)?;
        }
        let extra_eq_c: Vec<TypeId> = self.needed_eq_c_types.iter().copied().collect();
        let vis = self.fn_visibility("");
        let san = self.sanitizer_attr_suffix();
        for ty in extra_eq_c {
            self.gen_eq_fn(out, ty)?;
            let id = ty.0;
            let _ = writeln!(
                out,
                "define {vis}i8 @\"__eq_c_{id}\"(ptr %a, ptr %b){san} {{"
            );
            let _ = writeln!(out, "entry:");
            let _ = writeln!(out, "  %r = call i1 @\"__eq_{id}\"(ptr %a, ptr %b)");
            let _ = writeln!(out, "  %z = zext i1 %r to i8");
            let _ = writeln!(out, "  ret i8 %z");
            let _ = writeln!(out, "}}");
            let _ = writeln!(out);
        }
        // Dispatcher: nil-safe (a nil interface desc is null), then read both
        // concrete_ty words, bail on mismatch, switch. Returns true only for
        // both-nil; one-nil → false; both non-nil → per-type structural eq.
        let _ = writeln!(
            out,
            "define {vis}i1 @utiny_iface_deep_eq(ptr %da, ptr %pa, ptr %db, ptr %pb){san} {{"
        );
        let _ = writeln!(out, "entry:");
        let _ = writeln!(out, "  %na = icmp eq ptr %da, null");
        let _ = writeln!(out, "  %nb = icmp eq ptr %db, null");
        let _ = writeln!(out, "  %both_nil = and i1 %na, %nb");
        let _ = writeln!(out, "  %one_nil = xor i1 %na, %nb");
        let _ = writeln!(out, "  br i1 %one_nil, label %neq, label %chk_nil");
        let _ = writeln!(out, "chk_nil:");
        let _ = writeln!(out, "  br i1 %both_nil, label %eq_nil, label %load_ty");
        let _ = writeln!(out, "eq_nil:");
        let _ = writeln!(out, "  ret i1 true");
        let _ = writeln!(out, "load_ty:");
        let _ = writeln!(out, "  %ca = load i32, ptr %da, align 4");
        let _ = writeln!(out, "  %cb = load i32, ptr %db, align 4");
        let _ = writeln!(out, "  %same = icmp eq i32 %ca, %cb");
        let _ = writeln!(out, "  br i1 %same, label %go, label %neq");
        let _ = writeln!(out, "go:");
        let _ = writeln!(out, "  switch i32 %ca, label %neq [");
        for id in &ids {
            let _ = writeln!(out, "    i32 {id}, label %eq{id}");
        }
        let _ = writeln!(out, "  ]");
        for id in &ids {
            let _ = writeln!(out, "eq{id}:");
            let _ = writeln!(out, "  %r{id} = call i1 @\"__eq_{id}\"(ptr %pa, ptr %pb)");
            let _ = writeln!(out, "  ret i1 %r{id}");
        }
        let _ = writeln!(out, "neq:");
        let _ = writeln!(out, "  ret i1 false");
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        Ok(())
    }

    /// Emits a single `define i1 @__eq_<N>(ptr %a, ptr %b)` for `ty` (memoised).
    /// The function is named by the RAW `ty.0` — this is exactly the `concrete_ty`
    /// word stored in `@__idesc_N` / `@__itab_N` and used by the dispatcher switch
    /// (which may be a `Named` id); the body resolves the underlying kind itself.
    fn gen_eq_fn(&mut self, out: &mut String, ty: TypeId) -> DiagnosticResult<()> {
        let id = ty.0;
        if !self.eq_fns_emitted.insert(id) {
            return Ok(());
        }
        let mut g = EqGen::new(self.table);
        let body = g.gen_root(ty)?;
        let vis = self.fn_visibility("");
        let san = self.sanitizer_attr_suffix();
        let _ = writeln!(out, "define {vis}i1 @\"__eq_{id}\"(ptr %a, ptr %b){san} {{");
        out.push_str(&body);
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        Ok(())
    }

    fn emit_header(&mut self, out: &mut String, module_id: &str) {
        let _ = writeln!(out, "; ModuleID = '{}'", escape_comment(module_id));
        let _ = writeln!(
            out,
            "source_filename = \"{}\"",
            escape_llvm_string(module_id.as_bytes())
        );
        let _ = writeln!(out, "target datalayout = \"{}\"", self.datalayout);
        let _ = writeln!(out, "target triple = \"{}\"", self.triple);
        let _ = writeln!(out);
    }

    fn decl(&mut self, d: impl Into<String>) {
        self.decls.insert(d.into());
    }

    fn decl_malloc(&mut self) {
        self.decls.insert("declare ptr @malloc(i64)".to_owned());
    }

    fn rt(&mut self, name: &'static str) {
        self.uses_rt.insert(name);
    }

    fn emit_runtime_decls(&mut self, out: &mut String) {
        let _ = out;
    }

    fn flush_decls(&mut self, out: &mut String) {
        let decls = std::mem::take(&mut self.decls);
        let had = !decls.is_empty();
        for d in &decls {
            let _ = writeln!(out, "{d}");
        }
        if had {
            let _ = writeln!(out);
        }
    }

    fn clear_decls(&mut self) {
        self.decls.clear();
    }

    // ------------------------------------------------------------------ fns

    fn llvm_fn_name(&self, ir: &ProgramIrV2, idx: usize) -> String {
        if let Some(name) = self.fn_name_overrides.get(&idx) {
            return name.clone();
        }
        let f = &ir.functions[idx];
        if f.name == "main" && self.entry_policy == EntrySignaturePolicy::UnitReturn {
            "utiny_user_main".to_owned()
        } else {
            f.name.clone()
        }
    }

    fn fn_sig(
        &self,
        ir: &ProgramIrV2,
        idx: usize,
        ctx: &mut TyLower<'_>,
    ) -> DiagnosticResult<(String, Vec<String>, String)> {
        let f = &ir.functions[idx];
        let ret = ctx.ret_ty(&f.results)?;
        let mut params = Vec::with_capacity(f.params.len());
        for &p in &f.params {
            params.push(ctx.ty(p)?);
        }
        let name = self.llvm_fn_name(ir, idx);
        Ok((ret, params, name))
    }

    fn emit_entry_wrapper(&mut self, out: &mut String, ir: &ProgramIrV2) -> DiagnosticResult<()> {
        if self.entry_policy != EntrySignaturePolicy::UnitReturn {
            return Ok(());
        }
        let Some(main_idx) = ir.functions.iter().position(|f| f.name == "main") else {
            return Ok(());
        };
        let mut ctx = TyLower::new(self.table);
        let (ret, _params, name) = self.fn_sig(ir, main_idx, &mut ctx)?;
        debug_assert_eq!(ret, "void");
        let san_attrs = self.sanitizer_attr_suffix();
        let _ = writeln!(out, "define i32 @main(){san_attrs} {{");
        let _ = writeln!(out, "entry:");
        let _ = writeln!(out, "  call void {}()", llvm_name(&name));
        let _ = writeln!(out, "  ret i32 0");
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        Ok(())
    }
}

// --- emit_dyn_unbox ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    /// `DynUnboxAt { to_ty }`: unbox a dynamic value into a static value
    /// (`unbox_dyn_value` parity). Type mismatch traps at runtime.
    fn emit_dyn_unbox(
        &mut self,
        to_ty: TypeId,
        _source: &utiny_base::diagnostic::SourceSpan,
    ) -> DiagnosticResult<()> {
        let resolved = self.ctx.resolved(to_ty);
        let kind = self.ctx.kind(resolved)?.clone();
        let (_, val) = self.pop()?;
        let r = self.v();
        match &kind {
            TypeKind::Bool => {
                self.rt_str_fn("utiny_dyn_unbox_bool", "i32", &["ptr"]);
                let c = self.v();
                self.line(format!("{c} = call i32 @utiny_dyn_unbox_bool(ptr {val})"));
                self.line(format!("{r} = icmp ne i32 {c}, 0"));
                self.push(resolved, r);
            }
            TypeKind::Int { width, signed } => {
                self.rt_str_fn("utiny_dyn_unbox_i64", "i64", &["ptr"]);
                let v64 = self.v();
                self.line(format!("{v64} = call i64 @utiny_dyn_unbox_i64(ptr {val})"));
                let narrowed = if *width == IntWidth::I64 {
                    v64.clone()
                } else {
                    let t = self.v();
                    self.line(format!("{t} = trunc i64 {v64} to i{}", width.bits()));
                    t
                };
                let _ = signed;
                self.push(resolved, narrowed);
            }
            TypeKind::Float { width } => {
                self.rt_str_fn("utiny_dyn_unbox_f64_bits", "i64", &["ptr"]);
                let b = self.v();
                self.line(format!(
                    "{b} = call i64 @utiny_dyn_unbox_f64_bits(ptr {val})"
                ));
                let d = self.v();
                self.line(format!("{d} = bitcast i64 {b} to double"));
                match width {
                    FloatWidth::F64 => self.push(resolved, d),
                    FloatWidth::F32 => {
                        let f = self.v();
                        self.line(format!("{f} = fptrunc double {d} to float"));
                        self.push(resolved, f);
                    }
                }
            }
            TypeKind::Complex { elem } => {
                // out-param {re, im} f64 pair; narrow to f32 if needed
                self.rt_str_fn("utiny_dyn_unbox_complex_bits", "void", &["ptr", "ptr"]);
                let out = self.v();
                self.line(format!("{out} = alloca {{double, double}}, align 8"));
                self.line(format!(
                    "call void @utiny_dyn_unbox_complex_bits(ptr {val}, ptr {out})"
                ));
                match elem {
                    FloatWidth::F64 => {
                        let r2 = self.v();
                        self.line(format!(
                            "{r2} = load {{double, double}}, ptr {out}, align 8"
                        ));
                        self.push(resolved, r2);
                    }
                    FloatWidth::F32 => {
                        let re64 = self.v();
                        self.line(format!("{re64} = load double, ptr {out}, align 8"));
                        let imp = self.v();
                        self.line(format!("{imp} = getelementptr i8, ptr {out}, i64 8"));
                        let im64 = self.v();
                        self.line(format!("{im64} = load double, ptr {imp}, align 8"));
                        let re = self.v();
                        self.line(format!("{re} = fptrunc double {re64} to float"));
                        let im = self.v();
                        self.line(format!("{im} = fptrunc double {im64} to float"));
                        let a = self.v();
                        self.line(format!(
                            "{a} = insertvalue {{float, float}} undef, float {re}, 0"
                        ));
                        let r2 = self.v();
                        self.line(format!(
                            "{r2} = insertvalue {{float, float}} {a}, float {im}, 1"
                        ));
                        self.push(resolved, r2);
                    }
                }
            }
            TypeKind::String => {
                // returns {ptr, i64} via out-param to match the 16-byte aggregate ABI
                let out = self.v();
                self.line(format!("{out} = alloca {{ptr, i64}}, align 8"));
                self.rt_str_fn("utiny_dyn_unbox_str", "void", &["ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_dyn_unbox_str(ptr {val}, ptr {out})"
                ));
                let r2 = self.v();
                self.line(format!("{r2} = load {{ptr, i64}}, ptr {out}, align 8"));
                self.push(resolved, r2);
            }
            _ => {
                return Err(native_codegen_error(
                    "E-NATIVE-UNSUPPORTED-TYPE",
                    format!(
                        "DynUnbox to static type {kind:?} is not yet supported by native lowering"
                    ),
                    "supported: bool/int/float/complex/string",
                ));
            }
        }
        Ok(())
    }

    /// `DynContainerAt { op, arity }`: container construction/mutation/inspection.
    /// Mirrors the VM's `DynContainerAt` exactly: each op has a FIXED operand count
    /// and only value-producing ops push a result (mutations push nothing). `CallDyn`
    /// is handled separately (function-pointer dispatch table).
    fn emit_dyn_container(
        &mut self,
        op: utiny_ir::v2::inst::DynContainerOp,
        arity: usize,
    ) -> DiagnosticResult<()> {
        use utiny_ir::v2::inst::DynContainerOp as O;
        let dyn_ty = self.dyn_ty()?;
        // VM `eval_container_non_call` pop_count / result-kind table (parity).
        // Result kinds: Dyn (boxed), I64 (static int), Bool (static bool), None (mutation).
        #[derive(Clone, Copy, PartialEq)]
        enum CR {
            Dyn,
            I64,
            Bool,
            None,
        }
        let (pop_count, result): (usize, CR) = match op {
            O::MakeTuple | O::MakeList | O::MakeSet => (arity, CR::Dyn),
            O::MakeDict => (arity * 2, CR::Dyn),
            O::MakeObject { .. } => (0, CR::Dyn),
            O::ObjGetAttr => (2, CR::Dyn),
            O::ObjHasAttr => (2, CR::Bool),
            O::ListPush
            | O::ListExtend
            | O::ListRemove
            | O::DelItem
            | O::DictUpdate
            | O::SetAdd
            | O::SetDiscard
            | O::ObjDelAttr => (2, CR::None),
            O::SetUnion | O::SetInter | O::SetDiff => (2, CR::Dyn),
            O::ListPop | O::DictKeys | O::DictValues | O::DictItems | O::ObjAttrsDict => {
                (1, CR::Dyn)
            }
            O::ObjClassId => (1, CR::I64),
            O::ListReverse | O::ListSort => (1, CR::None),
            O::ListInsert | O::SetItem | O::ObjSetAttr => (3, CR::None),
            O::DictGetDefault | O::DictPop => (3, CR::Dyn),
            O::SliceGet => (4, CR::Dyn),
            O::SliceSet => (5, CR::None),
            O::CallDyn => {
                return self.emit_dyn_call(arity);
            }
        };
        let mut args = Vec::with_capacity(pop_count);
        for _ in 0..pop_count {
            args.push(self.pop()?);
        }
        args.reverse();
        let code = dyn_container_opcode(&op);
        // MakeObject passes its class_id as argv[0] (boxed int) for the C dispatcher.
        let effective_arity = if matches!(op, O::MakeObject { .. }) {
            1
        } else {
            pop_count
        };
        let arr = self.v();
        self.line(format!("{arr} = alloca [{effective_arity} x ptr], align 8"));
        if let O::MakeObject { class_id } = op {
            // box the compile-time class_id as a DynValue int into argv[0]
            self.rt_str_fn("utiny_dyn_int_i64", "ptr", &["i64"]);
            let boxed = self.v();
            self.line(format!(
                "{boxed} = call ptr @utiny_dyn_int_i64(i64 {class_id})"
            ));
            let gp = self.v();
            self.line(format!(
                "{gp} = getelementptr [{effective_arity} x ptr], ptr {arr}, i64 0, i64 0"
            ));
            self.line(format!("store ptr {boxed}, ptr {gp}, align 8"));
        } else {
            for (i, (_, v)) in args.iter().enumerate() {
                let gp = self.v();
                self.line(format!(
                    "{gp} = getelementptr [{effective_arity} x ptr], ptr {arr}, i64 0, i64 {i}"
                ));
                self.line(format!("store ptr {v}, ptr {gp}, align 8"));
            }
        }
        self.rt_str_fn(
            "utiny_dyn_container_dispatch",
            "ptr",
            &["i32", "i64", "ptr"],
        );
        let r = self.v();
        self.line(format!(
            "{r} = call ptr @utiny_dyn_container_dispatch(i32 {code}, i64 {effective_arity}, ptr {arr})"
        ));
        match result {
            CR::Dyn => self.push(dyn_ty, r),
            CR::I64 => {
                // dispatcher boxed the int; unbox to a static i64 (VM returns Int{I64}).
                self.rt_str_fn("utiny_dyn_unbox_i64", "i64", &["ptr"]);
                let v = self.v();
                self.line(format!("{v} = call i64 @utiny_dyn_unbox_i64(ptr {r})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, v);
            }
            CR::Bool => {
                self.rt_str_fn("utiny_dyn_unbox_bool", "i32", &["ptr"]);
                let c = self.v();
                self.line(format!("{c} = call i32 @utiny_dyn_unbox_bool(ptr {r})"));
                let v = self.v();
                self.line(format!("{v} = icmp ne i32 {c}, 0"));
                self.push(TypeId(1), v);
            }
            CR::None => {}
        }
        Ok(())
    }

    /// `CallDyn`: invoke a boxed function value with `arity` DynValue args.
    /// `argv` layout from the dispatcher: [callee, arg0..argN]. We pop callee last.
    fn emit_dyn_call(&mut self, arity: usize) -> DiagnosticResult<()> {
        let dyn_ty = self.dyn_ty()?;
        // Pop args then the callee (VM pops args[rev] then callee).
        let mut args = Vec::with_capacity(arity);
        for _ in 0..arity {
            args.push(self.pop()?);
        }
        args.reverse();
        let (_, callee) = self.pop()?;
        // Build argv of the call args.
        let arr = self.v();
        self.line(format!("{arr} = alloca [{arity} x ptr], align 8"));
        for (i, (_, v)) in args.iter().enumerate() {
            let gp = self.v();
            self.line(format!(
                "{gp} = getelementptr [{arity} x ptr], ptr {arr}, i64 0, i64 {i}"
            ));
            self.line(format!("store ptr {v}, ptr {gp}, align 8"));
        }
        // `@utiny_dyn_call_dispatch` is defined module-locally in
        // `emit_dyn_call_dispatch`; a bare forward `call` suffices (no `declare`,
        // which would collide with the `define` flushed later).
        let r = self.v();
        self.line(format!(
            "{r} = call ptr @utiny_dyn_call_dispatch(ptr {callee}, i64 {arity}, ptr {arr})"
        ));
        self.push(dyn_ty, r);
        Ok(())
    }
}

// --- emit_function ---
impl<'a> Emitter<'a> {
    fn emit_function(
        &mut self,
        out: &mut String,
        ir: &ProgramIrV2,
        idx: usize,
        f: &FunctionIrV2,
    ) -> DiagnosticResult<()> {
        let mut ctx = TyLower::new(self.table);
        let (ret, params, name) = self.fn_sig(ir, idx, &mut ctx)?;
        let ret_decl = ret_decl(self.table, &f.results, &ret);
        let vis = self.fn_visibility(&name);
        let dbg_ref = if self.opts.debug {
            Some(self.dwarf_subprogram(out, f))
        } else {
            None
        };
        let param_list = params
            .iter()
            .zip(&f.params)
            .enumerate()
            .map(|(i, (t, &ty))| format!("{} %arg{i}", typed(self.table, ty, t)))
            .collect::<Vec<_>>()
            .join(", ");
        let san_attrs = self.sanitizer_attr_suffix();
        match dbg_ref {
            Some(dbg) => {
                let _ = writeln!(
                    out,
                    "define {vis}{ret_decl} {}({param_list}){san_attrs} !dbg !{dbg} {{",
                    llvm_name(&name)
                );
            }
            None => {
                let _ = writeln!(
                    out,
                    "define {vis}{ret_decl} {}({param_list}){san_attrs} {{",
                    llvm_name(&name)
                );
            }
        }

        // Local slot allocation (params + Local declarations)
        let locals = collect_local_tys(f, self.table)?;
        let defer_frame_block = self.defer_recover_blocks.get(&idx).copied();
        let needs_cleanup_frame = self.cleanup_frame_fns.contains(&idx);
        let mut fc = FuncCodegen {
            em: self,
            ir,
            fn_idx: idx,
            dbg_scope: dbg_ref,
            cur_dbg: None,
            has_defer_frame: defer_frame_block.is_some(),
            needs_cleanup_frame,
            cleanup_marker_slot: None,
            ctx,
            vstack: Vec::new(),
            locals: Vec::with_capacity(locals.len()),
            fn_val_to_idx: std::collections::BTreeMap::new(),
            fn_slot_to_idx: std::collections::BTreeMap::new(),
            vcounter: 0,
            trap_counter: 0,
            out: String::new(),
        };
        let _ = writeln!(fc.out, "entry:");
        for (slot, ty_opt) in locals.iter().enumerate() {
            if let Some(ty) = ty_opt {
                let llvm_ty = fc.ctx.ty(*ty)?;
                let align = fc.ctx.align_of(*ty);
                let _ = writeln!(fc.out, "  %slot{slot} = alloca {llvm_ty}, align {align}");
                fc.locals.push(Some((*ty, format!("%slot{slot}"))));
            } else {
                fc.locals.push(None);
            }
        }
        for (pidx, &pty) in f.params.iter().enumerate() {
            let llvm_ty = fc.ctx.ty(pty)?;
            let align = fc.ctx.align_of(pty);
            let _ = writeln!(
                fc.out,
                "  store {llvm_ty} %arg{pidx}, ptr %slot{pidx}, align {align}"
            );
        }
        // defer-recover landing pad: setjmp at entry, branch to recover_block on recover
        if let Some(rb) = defer_frame_block {
            fc.emit_defer_frame_setup(rb)?;
        }
        // RAII frame marker: drain this frame's cleanups at every `ret` (VM parity)
        if needs_cleanup_frame {
            fc.rt_str_fn("utiny_cleanup_frame_enter", "ptr", &[]);
            let marker_slot = fc.v();
            let _ = writeln!(fc.out, "  {marker_slot} = alloca ptr, align 8");
            let m = fc.v();
            let _ = writeln!(fc.out, "  {m} = call ptr @utiny_cleanup_frame_enter()");
            let _ = writeln!(fc.out, "  store ptr {m}, ptr {marker_slot}, align 8");
            fc.cleanup_marker_slot = Some(marker_slot);
        }

        for (bidx, block) in f.blocks.iter().enumerate() {
            if bidx != 0 {
                let _ = writeln!(fc.out, "bb{bidx}:");
            }
            for inst in &block.instructions {
                fc.emit_inst(inst)?;
            }
            fc.emit_terminator(&block.terminator)?;
        }
        out.push_str(&fc.out);
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);

        // Optional env-compatible trampoline `$clo`
        if self.plan.trampoline.contains(&idx) {
            let mut ctx2 = TyLower::new(self.table);
            let ret2 = ctx2.ret_ty(&f.results)?;
            let ret2_decl = self::ret_decl(self.table, &f.results, &ret2);
            let real_params = f
                .params
                .iter()
                .map(|&p| ctx2.ty(p))
                .collect::<DiagnosticResult<Vec<_>>>()?;
            let clo_params = std::iter::once("ptr %env".to_owned())
                .chain(
                    real_params
                        .iter()
                        .zip(&f.params)
                        .enumerate()
                        .map(|(i, (t, &ty))| format!("{} %a{i}", typed(self.table, ty, t))),
                )
                .collect::<Vec<_>>()
                .join(", ");
            let call_args = real_params
                .iter()
                .zip(&f.params)
                .enumerate()
                .map(|(i, (t, &ty))| format!("{} %a{i}", typed(self.table, ty, t)))
                .collect::<Vec<_>>()
                .join(", ");
            let clo_name = llvm_name(&format!("{name}$clo"));
            let plain_name = llvm_name(&name);
            let clo_vis = self.fn_visibility(&format!("{name}$clo"));
            let _ = writeln!(
                out,
                "define {clo_vis}{ret2_decl} {clo_name}({clo_params}){san_attrs} {{"
            );
            let _ = writeln!(out, "entry:");
            if f.results.is_empty() {
                let _ = writeln!(out, "  call void {plain_name}({call_args})");
                let _ = writeln!(out, "  ret void");
            } else {
                let _ = writeln!(
                    out,
                    "  %r = call {ret2_decl} {}({call_args})",
                    llvm_name(&name)
                );
                let _ = writeln!(out, "  ret {ret2} %r");
            }
            let _ = writeln!(out, "}}");
            let _ = writeln!(out);
        }
        Ok(())
    }

    // ---------------------------------------------------------------- dwarf

    fn dwarf_subprogram(&mut self, _out: &mut str, f: &FunctionIrV2) -> usize {
        // Associate the subprogram with the source file of its first span-carrying
        // instruction (falling back to the first known file), so each function's
        // DWARF scope matches the file its body actually came from (lldb needs this
        // to map breakpoints onto the right file/line table).
        let file = f
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .find_map(|i| span_of_inst(i).map(|s| s.file.clone()))
            .or_else(|| self.opts.sources.keys().next().cloned())
            .unwrap_or_else(|| "unknown".to_owned());
        let file_id = self.dwarf_file(&file);
        let node_id = self.next_dwarf_node();
        self.dwarf_nodes.push(format!(
            "!{node_id} = distinct !DISubprogram(name: \"{}\", scope: !{file_id}, file: !{file_id}, line: 1, type: !1000, scopeLine: 1, spFlags: DISPFlagDefinition, unit: !998, retainedNodes: !999)",
            f.name.replace('\\', "\\\\").replace('"', "\\\"")
        ));
        node_id
    }

    fn next_dwarf_node(&mut self) -> usize {
        let id = self.dwarf_next;
        self.dwarf_next += 1;
        id
    }

    /// Emits (and memoises) a line-0 `!DILocation` scoped to `scope`, used as the
    /// fallback `!dbg` for span-less instructions inside a debug function so every
    /// emitted instruction carries a valid debug location.
    fn dwarf_location_line0(&mut self, scope: usize) -> Option<usize> {
        if !self.opts.debug {
            return None;
        }
        if let Some(&id) = self.dwarf_line0.get(&scope) {
            return Some(id);
        }
        let node_id = self.next_dwarf_node();
        self.dwarf_nodes.push(format!(
            "!{node_id} = !DILocation(line: 0, scope: !{scope})"
        ));
        self.dwarf_line0.insert(scope, node_id);
        Some(node_id)
    }

    fn dwarf_location(
        &mut self,
        span: &utiny_base::diagnostic::SourceSpan,
        scope: usize,
    ) -> Option<usize> {
        if !self.opts.debug {
            return None;
        }
        let src = self.opts.sources.get(&span.file)?;
        let idx = self
            .line_indices
            .entry(span.file.clone())
            .or_insert_with(|| LineIndex::from_str(src));
        let loc = idx.location(src, span.start, span.end.max(span.start + 1));
        self.dwarf_file(&span.file);
        let node_id = self.next_dwarf_node();
        self.dwarf_nodes.push(format!(
            "!{node_id} = !DILocation(line: {}, column: {}, scope: !{scope})",
            loc.line, loc.column
        ));
        Some(node_id)
    }

    fn dwarf_file(&mut self, path: &str) -> usize {
        if let Some(id) = self.dwarf_files.get(path) {
            return *id;
        }
        let id = self.next_dwarf_node();
        self.dwarf_files.insert(path.to_owned(), id);
        let name = escape_llvm_string(path.as_bytes());
        self.dwarf_nodes.push(format!(
            "!{id} = !DIFile(filename: \"{name}\", directory: \".\")"
        ));
        id
    }

    fn emit_dwarf_footer(&mut self, out: &mut String) {
        if !self.opts.debug {
            self.clear_decls();
            return;
        }
        let _ = writeln!(out, "!llvm.dbg.cu = !{{!998}}");
        let _ = writeln!(out, "!llvm.module.flags = !{{!996, !997}}");
        let _ = writeln!(out, "!996 = !{{i32 2, !\"Dwarf Version\", i32 4}}");
        let _ = writeln!(out, "!997 = !{{i32 2, !\"Debug Info Version\", i32 3}}");
        let main_file = self
            .dwarf_files
            .keys()
            .next()
            .cloned()
            .unwrap_or_else(|| "unknown".to_owned());
        let fid = self.dwarf_file(&main_file);
        let _ = writeln!(
            out,
            "!998 = distinct !DICompileUnit(language: DW_LANG_C11, file: !{fid}, producer: \"utiny 0.1\", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug, enums: !999, retainedTypes: !999, globals: !999, imports: !999)"
        );
        // `!999` is the empty element list reused as the subroutine-type's types
        // array; `!1000` is a valid void DISubroutineType referenced by subprograms.
        let _ = writeln!(out, "!999 = !{{}}");
        let _ = writeln!(out, "!1000 = !DISubroutineType(types: !999)");
        let nodes = std::mem::take(&mut self.dwarf_nodes);
        for n in nodes {
            let _ = writeln!(out, "{n}");
        }
    }
}

// --- emit_inst ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- instructions

    fn emit_inst(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        self.cur_dbg = self
            .dbg_scope
            .and_then(|scope| span_of_inst(inst).and_then(|s| self.em.dwarf_location(s, scope)));
        // Clang requires EVERY instruction (incl. calls) inside a `!dbg` function to
        // carry a `!dbg` location. Instructions without a `SourceSpan` (e.g. CallDirect,
        // runtime glue) fall back to a line-0 location scoped to the function's
        // subprogram so `--debug` IR always validates.
        if self.cur_dbg.is_none() {
            if let Some(scope) = self.dbg_scope {
                self.cur_dbg = self.em.dwarf_location_line0(scope);
            }
        }
        match inst {
            InstructionV2::ConstUnit
            | InstructionV2::ConstBool(_)
            | InstructionV2::ConstInt { .. }
            | InstructionV2::ConstFloat { .. }
            | InstructionV2::ConstComplex { .. }
            | InstructionV2::ConstString(_)
            | InstructionV2::ConstNull(_)
            | InstructionV2::ConstFunc { .. }
            | InstructionV2::ZeroInit(_)
            | InstructionV2::Local(..) => self.emit_const_family(inst),
            InstructionV2::LoadLocal(_)
            | InstructionV2::StoreLocal(_)
            | InstructionV2::Drop
            | InstructionV2::MakeArray { .. }
            | InstructionV2::MakeStruct { .. }
            | InstructionV2::MakeUnion { .. }
            | InstructionV2::IndexArrayAt { .. }
            | InstructionV2::SetArrayElemAt { .. }
            | InstructionV2::ProjectField { .. }
            | InstructionV2::SetField { .. }
            | InstructionV2::ReadUnionFieldAt { .. }
            | InstructionV2::WriteUnionFieldAt { .. }
            | InstructionV2::WrapNamed { .. }
            | InstructionV2::UnwrapNamed { .. } => self.emit_memory_family(inst),
            InstructionV2::StackAllocAt { .. }
            | InstructionV2::HeapAllocAt { .. }
            | InstructionV2::GlobalCell { .. }
            | InstructionV2::HeapFreeAt { .. }
            | InstructionV2::MarkReadonly { .. }
            | InstructionV2::LoadPtrAt { .. }
            | InstructionV2::StorePtrAt { .. }
            | InstructionV2::PtrAddAt { .. }
            | InstructionV2::PtrDiffAt { .. }
            | InstructionV2::FieldPtr { .. } => self.emit_ptr_family(inst),
            InstructionV2::SliceMakeAt { .. }
            | InstructionV2::SliceSubAt { .. }
            | InstructionV2::SliceLen(_)
            | InstructionV2::SliceCap(_)
            | InstructionV2::SliceGetAt { .. } => self.emit_slice_family(inst),
            InstructionV2::SliceSetAt { .. }
            | InstructionV2::SliceAppendAt { .. }
            | InstructionV2::SliceCopyAt { .. }
            | InstructionV2::SliceFromArrayPtr { .. } => self.emit_slice_ops_family(inst),
            InstructionV2::StringLen
            | InstructionV2::StringIndexAt { .. }
            | InstructionV2::StringSliceAt { .. }
            | InstructionV2::StringConcatAt { .. }
            | InstructionV2::SelectAt { .. }
            | InstructionV2::DynBox { .. }
            | InstructionV2::DynUnboxAt { .. }
            | InstructionV2::DynConst { .. } => self.emit_runtime_family(inst),
            InstructionV2::IntOpAt { .. } => self.emit_int_family(inst),
            InstructionV2::FloatOpAt { .. } | InstructionV2::ComplexOpAt { .. } => {
                self.emit_float_family(inst)
            }
            InstructionV2::CompareAt { .. } | InstructionV2::Not => self.emit_compare_family(inst),
            InstructionV2::CastAt { .. } => self.emit_cast_family(inst),
            InstructionV2::CallDirect { .. }
            | InstructionV2::CallIndirectAt { .. }
            | InstructionV2::CallExtern { .. }
            | InstructionV2::MakeClosure { .. }
            | InstructionV2::BuiltinAt { .. }
            | InstructionV2::SpawnGoroutineDirect { .. }
            | InstructionV2::SpawnGoroutineIndirect { .. } => self.emit_call_family(inst),
            InstructionV2::MakeInterface { .. }
            | InstructionV2::CallInterfaceAt { .. }
            | InstructionV2::TypeAssertAt { .. }
            | InstructionV2::WidenInterface { .. }
            | InstructionV2::InterfaceTypeId(_) => self.emit_interface_family(inst),
            InstructionV2::MapMake { .. }
            | InstructionV2::MapGetAt { .. }
            | InstructionV2::MapSetAt { .. }
            | InstructionV2::MapDeleteAt { .. }
            | InstructionV2::MapLen(_)
            | InstructionV2::MapEntriesAt { .. } => self.emit_map_family(inst),
            InstructionV2::ChanMakeAt { .. }
            | InstructionV2::ChanSendAt { .. }
            | InstructionV2::ChanRecvAt { .. }
            | InstructionV2::ChanCloseAt { .. }
            | InstructionV2::ChanLen(_)
            | InstructionV2::ChanCap(_) => self.emit_chan_family(inst),
            InstructionV2::DeferPush { .. }
            | InstructionV2::DeferRun { .. }
            | InstructionV2::PanicAt { .. }
            | InstructionV2::Recover { .. }
            | InstructionV2::TryPush { .. }
            | InstructionV2::TryPop
            | InstructionV2::ThrowAt { .. }
            | InstructionV2::CatchValue { .. }
            | InstructionV2::RethrowAt { .. }
            | InstructionV2::ClearException
            | InstructionV2::CleanupPush { .. } => self.emit_control_family(inst),
            InstructionV2::RcNewAt { .. }
            | InstructionV2::RcClone { .. }
            | InstructionV2::RcDropAt { .. }
            | InstructionV2::RcDerefAt { .. }
            | InstructionV2::RcAsPtrAt { .. }
            | InstructionV2::RcStrongCount { .. }
            | InstructionV2::RefCellNewAt { .. }
            | InstructionV2::RefCellBorrowAt { .. }
            | InstructionV2::RefCellReleaseAt { .. } => self.emit_rc_family(inst),
            InstructionV2::DynUnaryAt { .. }
            | InstructionV2::DynBinaryAt { .. }
            | InstructionV2::DynContainerAt { .. } => self.emit_dyn_family(inst),
            InstructionV2::ScopeEnter
            | InstructionV2::ScopeExit
            | InstructionV2::MakeTaggedEnum { .. }
            | InstructionV2::TaggedEnumTag { .. }
            | InstructionV2::TaggedEnumPayloadAt { .. } => self.emit_misc_family(inst),
            InstructionV2::AsmAt { .. } => Err(native_codegen_error(
                "E-NATIVE-ASM",
                "inline assembly is not representable in the llvm-ir backend",
                "inline assembly lowering to LLVM InlineAsm/CallBr is not yet implemented on llvm-ir (planned for Wave 2)",
            )),
        } // NOTE (M3-d complete): every `InstructionV2` variant is lowered above,
        // so this match is intentionally exhaustive with no catch-all — adding a
        // future variant without a lowering arm is a compile-time error (TDD net).
    }
}

// --- call ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_call_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::CallDirect { function } => {
                self.emit_call_direct(*function)?;
            }
            InstructionV2::CallIndirectAt { func_ty, source } => {
                self.emit_call_indirect(*func_ty, source)?;
            }
            InstructionV2::CallExtern { import_idx } => {
                // Standalone-module cross-module call: resolve the import to its
                // extern symbol (emitted as a `declare` at module top). Whole-program
                // emission never sees CallExtern (the linker rewrites it to CallDirect).
                let (symbol, params, results) = self
                    .em
                    .module_imports
                    .get(*import_idx)
                    .cloned()
                    .ok_or_else(|| {
                        native_codegen_error(
                            "E-NATIVE-UNSUPPORTED-INST",
                            format!("CallExtern import index {import_idx} out of range"),
                            "module imports must cover every CallExtern",
                        )
                    })?;
                let mut args = Vec::with_capacity(params.len());
                for _ in &params {
                    args.push(self.pop()?);
                }
                args.reverse();
                let sig = extern_sig(self.em.table, &self.em.triple, &params, &results)?;
                let mut hidden = Vec::with_capacity(args.len() + 1);
                let sret_slot = match sig.sret {
                    Some(_) => {
                        let slot = self.v();
                        self.line(format!(
                            "{slot} = alloca {}, align {}",
                            sig.sret_llvm, sig.sret_align
                        ));
                        hidden.push(format!(
                            "ptr sret({}) align {} {slot}",
                            sig.sret_llvm, sig.sret_align
                        ));
                        Some(slot)
                    }
                    None => None,
                };
                for ((t, v), arg) in args.iter().zip(&sig.args) {
                    let lt = self.ctx.ty(*t)?;
                    match arg {
                        ArgAbi::Plain => {
                            hidden.push(format!("{} {v}", typed(self.em.table, *t, &lt)));
                        }
                        ArgAbi::Pointer { byval, align } => {
                            let slot = self.v();
                            self.line(format!("{slot} = alloca {lt}, align {align}"));
                            self.line(format!("store {lt} {v}, ptr {slot}, align {align}"));
                            if *byval {
                                hidden.push(format!("ptr byval({lt}) align {align} {slot}"));
                            } else {
                                hidden.push(format!("ptr {slot}"));
                            }
                        }
                        ArgAbi::Split(chunks) => {
                            let slot = self.v();
                            self.line(format!("{slot} = alloca [2 x i64], align 8"));
                            self.line(format!("store {lt} {v}, ptr {slot}, align 8"));
                            for chunk in chunks {
                                let address = if chunk.offset == 0 {
                                    slot.clone()
                                } else {
                                    let address = self.v();
                                    self.line(format!(
                                        "{address} = getelementptr i8, ptr {slot}, i64 {}",
                                        chunk.offset
                                    ));
                                    address
                                };
                                let loaded = self.v();
                                self.line(format!(
                                    "{loaded} = load {}, ptr {address}, align 8",
                                    chunk.llvm
                                ));
                                hidden.push(format!("{} {loaded}", chunk.llvm));
                            }
                        }
                    }
                }
                let name = llvm_name(&symbol);
                let arg_text = hidden.join(", ");
                match (&sig.ret_abi, sig.sret, sret_slot) {
                    (RetAbi::Coerced { llvm }, _, _) => {
                        let value = self.v();
                        self.line(format!("{value} = call {llvm} {name}({arg_text})"));
                        let slot = self.v();
                        self.line(format!("{slot} = alloca [2 x i64], align 8"));
                        self.line(format!("store {llvm} {value}, ptr {slot}, align 8"));
                        let ty = results[0];
                        let aggregate = self.ctx.ty(ty)?;
                        let loaded = self.v();
                        self.line(format!("{loaded} = load {aggregate}, ptr {slot}, align 8"));
                        self.push(ty, loaded);
                    }
                    (_, Some(result_ty), Some(slot)) => {
                        self.line(format!("call void {name}({arg_text})"));
                        let llvm = self.ctx.ty(result_ty)?;
                        let value = self.v();
                        self.line(format!("{value} = load {llvm}, ptr {slot}"));
                        self.push(result_ty, value);
                    }
                    _ => self.push_call_result(&sig.ret, &results, |rcvr| {
                        if results.is_empty() {
                            format!("call void {name}({arg_text})")
                        } else {
                            format!("{rcvr} = call {} {name}({arg_text})", sig.ret)
                        }
                    })?,
                }
            }
            InstructionV2::MakeClosure {
                func_ty,
                function,
                env_ptr_ty,
            } => {
                let name = if env_ptr_ty.is_some() {
                    self.fn_ref_name(*function)
                } else if self.em.plan.trampoline.contains(function) {
                    self.fn_ref_clo_name(*function)
                } else {
                    self.fn_ref_name(*function)
                };
                let env = if env_ptr_ty.is_some() {
                    let (_, e) = self.pop()?;
                    e
                } else {
                    "null".to_owned()
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, ptr}} undef, ptr {name}, 0"
                ));
                let b = self.v();
                self.line(format!("{b} = insertvalue {{ptr, ptr}} {a}, ptr {env}, 1"));
                // Record the aggregate value -> fn index so a later `DynBox` on this
                // closure recovers the compile-time index (env stays runtime).
                self.fn_val_to_idx.insert(b.clone(), *function);
                self.push(*func_ty, b);
            }
            InstructionV2::BuiltinAt { op, aux_ty, source } => {
                self.emit_builtin(*op, *aux_ty, source)?;
            }
            InstructionV2::SpawnGoroutineDirect { function, .. } => {
                let callee = &self.ir.functions[*function];
                let argc = callee.params.len();
                let mut args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    args.push(self.pop()?);
                }
                args.reverse();
                // pack args into a heap-allocated struct
                let (argp, stub) = self.emit_spawn_stub_direct(*function, &args)?;
                if self.em.direct_spawn_emitted.insert(*function) {
                    self.em.spawn_stubs.push(stub);
                }
                self.rt_str_fn("utiny_sched_spawn", "void", &["ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_sched_spawn(ptr @\"{}\", ptr {argp})",
                    stub_name_direct(*function)
                ));
            }
            InstructionV2::SpawnGoroutineIndirect { func_ty, .. } => {
                let (params, is_closure) =
                    match self.em.table.get(self.em.table.unwrap_named(*func_ty)) {
                        Some(TypeKind::Func {
                            params, is_closure, ..
                        }) => (params.clone(), *is_closure),
                        _ => unreachable!(),
                    };
                let mut args = Vec::with_capacity(params.len());
                for _ in 0..params.len() {
                    args.push(self.pop()?);
                }
                args.reverse();
                let (_, fval) = self.pop()?;
                let (argp, stub) =
                    self.emit_spawn_stub_indirect(*func_ty, &params, is_closure, &args, &fval)?;
                self.em.spawn_stubs.push(stub);
                self.rt_str_fn("utiny_sched_spawn", "void", &["ptr", "ptr"]);
                let stub_id = self.em.spawn_stubs.len() - 1;
                self.line(format!(
                    "call void @utiny_sched_spawn(ptr @\"__gostart_{stub_id}\", ptr {argp})"
                ));
            }
            _ => unreachable!("instruction is not part of the call family"),
        }
        Ok(())
    }
}

// --- cast ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_cast_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::CastAt {
                from,
                to,
                mode,
                source,
            } => {
                self.emit_cast(*from, *to, *mode, source)?;
            }
            _ => unreachable!("instruction is not part of the cast family"),
        }
        Ok(())
    }
}

// --- chan ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_chan_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ChanMakeAt { chan_ty, .. } => {
                let (cty, cv) = self.pop()?;
                let elem = match self.ctx.kind(*chan_ty)? {
                    TypeKind::Chan { elem, .. } => *elem,
                    _ => unreachable!(),
                };
                let cap = self.widen_i64(cty, &cv)?;
                let esize = self.ctx.size_of(elem).max(1);
                self.rt_str_fn("utiny_chan_make", "ptr", &["i64", "i64"]);
                let ch = self.v();
                self.line(format!(
                    "{ch} = call ptr @utiny_chan_make(i64 {cap}, i64 {esize})"
                ));
                self.push(*chan_ty, ch);
            }
            InstructionV2::ChanSendAt { chan_ty, .. } => {
                let (vty, val) = self.pop()?;
                let (_, ch) = self.pop()?;
                let elem = match self.ctx.kind(*chan_ty)? {
                    TypeKind::Chan { elem, .. } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let vptr = self.spill(vty, &val)?;
                self.rt_str_fn("utiny_chan_send", "void", &["ptr", "ptr"]);
                self.line(format!("call void @utiny_chan_send(ptr {ch}, ptr {vptr})"));
            }
            InstructionV2::ChanRecvAt {
                chan_ty, checked, ..
            } => {
                let (_, ch) = self.pop()?;
                let elem = match self.ctx.kind(*chan_ty)? {
                    TypeKind::Chan { elem, .. } => *elem,
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(elem)?;
                let align = self.ctx.align_of(elem);
                let outp = self.v();
                self.line(format!("{outp} = alloca {elem_llvm}, align {align}"));
                let okp = self.v();
                self.line(format!("{okp} = alloca i8, align 1"));
                self.rt_str_fn("utiny_chan_recv", "void", &["ptr", "ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_chan_recv(ptr {ch}, ptr {outp}, ptr {okp})"
                ));
                let r = self.v();
                self.line(format!("{r} = load {elem_llvm}, ptr {outp}, align {align}"));
                self.push(elem, r);
                if *checked {
                    let ok8 = self.v();
                    self.line(format!("{ok8} = load i8, ptr {okp}, align 1"));
                    let ok1 = self.v();
                    self.line(format!("{ok1} = icmp ne i8 {ok8}, 0"));
                    self.push(TypeId(1), ok1);
                }
            }
            InstructionV2::ChanCloseAt { .. } => {
                let (_, ch) = self.pop()?;
                let c = self.v();
                self.line(format!("{c} = icmp ne ptr {ch}, null"));
                self.guard(c, "utiny_rt_trap_null");
                self.rt_str_fn("utiny_chan_close", "void", &["ptr"]);
                self.line(format!("call void @utiny_chan_close(ptr {ch})"));
            }
            InstructionV2::ChanLen(_) => {
                let (_, ch) = self.pop()?;
                self.rt_str_fn("utiny_chan_len", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_chan_len(ptr {ch})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            InstructionV2::ChanCap(_) => {
                let (_, ch) = self.pop()?;
                self.rt_str_fn("utiny_chan_cap", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_chan_cap(ptr {ch})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            _ => unreachable!("instruction is not part of the channel family"),
        }
        Ok(())
    }
}

// --- compare ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_compare_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::CompareAt { ty, op, .. } => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let resolved = self.ctx.resolved(*ty);
                let r = self.v();
                match self.ctx.kind(resolved)? {
                    TypeKind::Interface { .. } => {
                        // Interface equality (`vm_values_equal` parity, Phase 1 M3-d):
                        // both-nil → true; exactly-one-nil → false; both non-nil →
                        // structural deep equality of payloads via the per-type
                        // `__eq_<N>` family dispatched by `utiny_iface_deep_eq`.
                        match op {
                            CompareOpV2::Eq | CompareOpV2::Ne => {
                                let h1 = self.v();
                                self.line(format!("{h1} = extractvalue {{ptr, ptr}} {a}, 0"));
                                let p1 = self.v();
                                self.line(format!("{p1} = extractvalue {{ptr, ptr}} {a}, 1"));
                                let h2 = self.v();
                                self.line(format!("{h2} = extractvalue {{ptr, ptr}} {b}, 0"));
                                let p2 = self.v();
                                self.line(format!("{p2} = extractvalue {{ptr, ptr}} {b}, 1"));
                                let hn1 = self.v();
                                self.line(format!("{hn1} = icmp eq ptr {h1}, null"));
                                let hn2 = self.v();
                                self.line(format!("{hn2} = icmp eq ptr {h2}, null"));
                                let both_nil = self.v();
                                self.line(format!("{both_nil} = and i1 {hn1}, {hn2}"));
                                let one_nil = self.v();
                                self.line(format!("{one_nil} = xor i1 {hn1}, {hn2}"));
                                let not_one = self.v();
                                self.line(format!("{not_one} = xor i1 {one_nil}, 1"));
                                // `@utiny_iface_deep_eq` is defined module-locally in
                                // `emit_itables`; a bare forward `call` suffices (no
                                // `declare`, which would collide with the `define`).
                                let call = self.v();
                                self.line(format!(
                                    "{call} = call i1 @utiny_iface_deep_eq(ptr {h1}, ptr {p1}, ptr {h2}, ptr {p2})"
                                ));
                                let deep = self.v();
                                self.line(format!("{deep} = and i1 {not_one}, {call}"));
                                let eq = self.v();
                                self.line(format!("{eq} = or i1 {both_nil}, {deep}"));
                                if matches!(op, CompareOpV2::Ne) {
                                    self.line(format!("{r} = xor i1 {eq}, 1"));
                                } else {
                                    self.line(format!("{r} = and i1 {eq}, 1"));
                                }
                            }
                            _ => {
                                return Err(native_codegen_error(
                                    "E-NATIVE-UNSUPPORTED-INST",
                                    "ordered comparison on interface values is not supported",
                                    "Go forbids ordering on interface types",
                                ));
                            }
                        }
                    }
                    TypeKind::String => {
                        // deterministic byte-wise string comparison via rt_core
                        match op {
                            CompareOpV2::Eq | CompareOpV2::Ne => {
                                self.rt_str_fn("utiny_str_eq", "i8", &["{ptr, i64}", "{ptr, i64}"]);
                                let c = self.v();
                                self.line(format!(
                                    "{c} = call i8 @utiny_str_eq({{ptr, i64}} {a}, {{ptr, i64}} {b})"
                                ));
                                let e = self.v();
                                self.line(format!("{e} = icmp ne i8 {c}, 0"));
                                if matches!(op, CompareOpV2::Ne) {
                                    self.line(format!("{r} = xor i1 {e}, 1"));
                                } else {
                                    self.line(format!("{r} = and i1 {e}, 1"));
                                }
                            }
                            _ => {
                                self.rt_str_fn(
                                    "utiny_str_cmp",
                                    "i32",
                                    &["{ptr, i64}", "{ptr, i64}"],
                                );
                                let c = self.v();
                                self.line(format!(
                                    "{c} = call i32 @utiny_str_cmp({{ptr, i64}} {a}, {{ptr, i64}} {b})"
                                ));
                                let pred = match op {
                                    CompareOpV2::Lt => "slt",
                                    CompareOpV2::Le => "sle",
                                    CompareOpV2::Gt => "sgt",
                                    CompareOpV2::Ge => "sge",
                                    _ => unreachable!(),
                                };
                                self.line(format!("{r} = icmp {pred} i32 {c}, 0"));
                            }
                        }
                    }
                    TypeKind::Float { width } => {
                        let ft = match width {
                            FloatWidth::F32 => "float",
                            FloatWidth::F64 => "double",
                        };
                        let pred = match op {
                            CompareOpV2::Eq => "oeq",
                            CompareOpV2::Ne => "une",
                            CompareOpV2::Lt => "olt",
                            CompareOpV2::Le => "ole",
                            CompareOpV2::Gt => "ogt",
                            CompareOpV2::Ge => "oge",
                        };
                        self.line(format!("{r} = fcmp {pred} {ft} {a}, {b}"));
                    }
                    TypeKind::Complex { elem } => {
                        let ft = match elem {
                            FloatWidth::F32 => "float",
                            FloatWidth::F64 => "double",
                        };
                        let ct = format!("{{{ft}, {ft}}}");
                        let ar = self.v();
                        self.line(format!("{ar} = extractvalue {ct} {a}, 0"));
                        let ai = self.v();
                        self.line(format!("{ai} = extractvalue {ct} {a}, 1"));
                        let br = self.v();
                        self.line(format!("{br} = extractvalue {ct} {b}, 0"));
                        let bi = self.v();
                        self.line(format!("{bi} = extractvalue {ct} {b}, 1"));
                        match op {
                            CompareOpV2::Eq => {
                                let re = self.v();
                                self.line(format!("{re} = fcmp oeq {ft} {ar}, {br}"));
                                let im = self.v();
                                self.line(format!("{im} = fcmp oeq {ft} {ai}, {bi}"));
                                self.line(format!("{r} = and i1 {re}, {im}"));
                            }
                            CompareOpV2::Ne => {
                                let re = self.v();
                                self.line(format!("{re} = fcmp une {ft} {ar}, {br}"));
                                let im = self.v();
                                self.line(format!("{im} = fcmp une {ft} {ai}, {bi}"));
                                self.line(format!("{r} = or i1 {re}, {im}"));
                            }
                            _ => {
                                return Err(native_codegen_error(
                                    "E-NATIVE-UNSUPPORTED-INST",
                                    "ordered comparison on complex values is not supported",
                                    "",
                                ));
                            }
                        }
                    }
                    TypeKind::Func {
                        is_closure: true, ..
                    } => match op {
                        CompareOpV2::Eq | CompareOpV2::Ne => {
                            let fa = self.v();
                            self.line(format!("{fa} = extractvalue {{ptr, ptr}} {a}, 0"));
                            let fb = self.v();
                            self.line(format!("{fb} = extractvalue {{ptr, ptr}} {b}, 0"));
                            let pred = if matches!(op, CompareOpV2::Eq) {
                                "eq"
                            } else {
                                "ne"
                            };
                            self.line(format!("{r} = icmp {pred} ptr {fa}, {fb}"));
                        }
                        _ => {
                            return Err(native_codegen_error(
                                "E-NATIVE-UNSUPPORTED-INST",
                                "ordered comparison on function values is not supported",
                                "",
                            ));
                        }
                    },
                    TypeKind::Slice { .. } => match op {
                        CompareOpV2::Eq | CompareOpV2::Ne => {
                            let pa = self.v();
                            self.line(format!("{pa} = extractvalue {{ptr, i64, i64}} {a}, 0"));
                            let pb = self.v();
                            self.line(format!("{pb} = extractvalue {{ptr, i64, i64}} {b}, 0"));
                            let pred = if matches!(op, CompareOpV2::Eq) {
                                "eq"
                            } else {
                                "ne"
                            };
                            self.line(format!("{r} = icmp {pred} ptr {pa}, {pb}"));
                        }
                        _ => {
                            return Err(native_codegen_error(
                                "E-NATIVE-UNSUPPORTED-INST",
                                "ordered comparison on slice values is not supported",
                                "",
                            ));
                        }
                    },
                    TypeKind::Struct { .. } | TypeKind::Array { .. } => match op {
                        CompareOpV2::Eq | CompareOpV2::Ne => {
                            let ap = self.spill(resolved, &a)?;
                            let bp = self.spill(resolved, &b)?;
                            self.em.needed_eq_types.insert(resolved);
                            let id = resolved.0;
                            if matches!(op, CompareOpV2::Ne) {
                                let eq = self.v();
                                self.line(format!(
                                    "{eq} = call i1 @\"__eq_{id}\"(ptr {ap}, ptr {bp})"
                                ));
                                self.line(format!("{r} = xor i1 {eq}, 1"));
                            } else {
                                self.line(format!(
                                    "{r} = call i1 @\"__eq_{id}\"(ptr {ap}, ptr {bp})"
                                ));
                            }
                        }
                        _ => {
                            return Err(native_codegen_error(
                                "E-NATIVE-UNSUPPORTED-INST",
                                "ordered comparison on aggregate values is not supported",
                                "",
                            ));
                        }
                    },
                    TypeKind::Pointer { .. }
                    | TypeKind::Map { .. }
                    | TypeKind::Chan { .. }
                    | TypeKind::Rc { .. }
                    | TypeKind::RefCell { .. }
                    | TypeKind::Func {
                        is_closure: false, ..
                    } => {
                        // Byte-address ordering (`icmp ult/ule/ugt/uge`) matches the
                        // global pointer ordering for same-object comparisons.
                        let pred = match op {
                            CompareOpV2::Eq => "eq",
                            CompareOpV2::Ne => "ne",
                            CompareOpV2::Lt => "ult",
                            CompareOpV2::Le => "ule",
                            CompareOpV2::Gt => "ugt",
                            CompareOpV2::Ge => "uge",
                        };
                        let pt = self.llvm_ty(resolved)?;
                        // A literal `0` null-pointer constant must be `null`, not the
                        // integer `0`, or LLVM rejects `icmp ... ptr X, 0`.
                        let a_n = if a == "0" { "null" } else { &a };
                        let b_n = if b == "0" { "null" } else { &b };
                        self.line(format!("{r} = icmp {pred} {pt} {a_n}, {b_n}"));
                    }
                    _ => {
                        let (_, signed) = self.ctx.int_bits_signed(resolved)?;
                        let it = self.llvm_ty(resolved)?;
                        let pred = match (op, signed) {
                            (CompareOpV2::Eq, _) => "eq".to_owned(),
                            (CompareOpV2::Ne, _) => "ne".to_owned(),
                            (CompareOpV2::Lt, true) => "slt".to_owned(),
                            (CompareOpV2::Le, true) => "sle".to_owned(),
                            (CompareOpV2::Gt, true) => "sgt".to_owned(),
                            (CompareOpV2::Ge, true) => "sge".to_owned(),
                            (CompareOpV2::Lt, false) => "ult".to_owned(),
                            (CompareOpV2::Le, false) => "ule".to_owned(),
                            (CompareOpV2::Gt, false) => "ugt".to_owned(),
                            (CompareOpV2::Ge, false) => "uge".to_owned(),
                        };
                        self.line(format!("{r} = icmp {pred} {it} {a}, {b}"));
                    }
                }
                let bool_ty = TypeId(1);
                self.push(bool_ty, r);
            }
            InstructionV2::Not => {
                let (_, a) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = xor i1 {a}, 1"));
                self.push(TypeId(1), r);
            }
            _ => unreachable!("instruction is not part of the compare family"),
        }
        Ok(())
    }
}

// --- consts ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_const_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ConstUnit => {}
            InstructionV2::ConstBool(b) => {
                let ty = self.em.table.get(TypeId(1)).map(|_| TypeId(1)).unwrap();
                self.push(ty, if *b { "1".to_owned() } else { "0".to_owned() });
            }
            InstructionV2::ConstInt { ty, bits } => {
                let (w, _) = self.ctx.int_bits_signed(*ty)?;
                let masked = mask_bits(*bits, w);
                self.push(*ty, masked.to_string());
            }
            InstructionV2::ConstFloat { ty, bits } => {
                let _fty = self.llvm_ty(*ty)?;
                let width = match self.ctx.kind(*ty)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                self.push(*ty, float_hex_const(width, *bits));
            }
            InstructionV2::ConstComplex {
                ty,
                re_bits,
                im_bits,
            } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let width = match self.ctx.kind(*ty)? {
                    TypeKind::Complex { elem } => *elem,
                    _ => unreachable!(),
                };
                let re = float_hex_const(width, *re_bits);
                let im = float_hex_const(width, *im_bits);
                let ft = match width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let a = self.v();
                self.line(format!("{a} = insertvalue {llvm_ty} undef, {ft} {re}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {llvm_ty} {a}, {ft} {im}, 1"));
                self.push(*ty, b);
            }
            InstructionV2::ConstString(bytes) => {
                let id = self.em.intern_string(bytes);
                let n = bytes.len();
                let gep = self.v();
                self.line(format!(
                    "{gep} = getelementptr [{n} x i8], ptr @\"str{id}\", i64 0, i64 0"
                ));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64}} undef, ptr {gep}, 0"
                ));
                let b = self.v();
                self.line(format!("{b} = insertvalue {{ptr, i64}} {a}, i64 {n}, 1"));
                let str_ty = self.find_type_id(TypeKind::String)?;
                self.push(str_ty, b);
            }
            InstructionV2::ConstNull(ty) => {
                // LLVM `null` is only valid for pointer-typed values; aggregate
                // nulls (closures, strings, slices) lower to `zeroinitializer`.
                let is_ptr = matches!(
                    self.ctx.kind(*ty)?,
                    TypeKind::Pointer { .. }
                        | TypeKind::Func {
                            is_closure: false,
                            ..
                        }
                );
                self.push(
                    *ty,
                    if is_ptr {
                        "null".to_owned()
                    } else {
                        "zeroinitializer".to_owned()
                    },
                );
            }
            InstructionV2::ConstFunc { ty, function } => {
                // `ConstFunc` with a closure-capable Func TypeId is rejected by
                // `verify_ir_v2`; only plain function pointers reach codegen.
                let name = self.fn_ref_name(*function);
                debug_assert!(matches!(
                    self.em.table.get(self.em.table.unwrap_named(*ty)),
                    Some(TypeKind::Func {
                        is_closure: false,
                        ..
                    })
                ));
                self.fn_val_to_idx.insert(name.clone(), *function);
                self.push(*ty, name.clone());
            }
            InstructionV2::ZeroInit(ty) => {
                let llvm_ty = self.llvm_ty(*ty)?;
                self.push(*ty, "zeroinitializer".to_owned());
                let _ = llvm_ty;
            }
            InstructionV2::Local(..) => {}
            _ => unreachable!("instruction is not part of the const family"),
        }
        Ok(())
    }
}

// --- control ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_control_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::DeferPush { .. } => {
                let (fty, clo) = self.pop()?;
                let is_closure = matches!(
                    self.ctx.kind(self.ctx.resolved(fty))?,
                    TypeKind::Func {
                        is_closure: true,
                        ..
                    }
                );
                if is_closure {
                    let fnp = self.v();
                    self.line(format!("{fnp} = extractvalue {{ptr, ptr}} {clo}, 0"));
                    let env = self.v();
                    self.line(format!("{env} = extractvalue {{ptr, ptr}} {clo}, 1"));
                    self.rt_str_fn("utiny_defer_push", "void", &["ptr", "ptr"]);
                    self.line(format!("call void @utiny_defer_push(ptr {fnp}, ptr {env})"));
                } else {
                    self.rt_str_fn("utiny_defer_push_plain", "void", &["ptr"]);
                    self.line(format!("call void @utiny_defer_push_plain(ptr {clo})"));
                }
            }
            InstructionV2::DeferRun { .. } => {
                self.rt_str_fn("utiny_defer_run", "void", &[]);
                self.line("call void @utiny_defer_run()");
            }
            InstructionV2::PanicAt { any_ty, .. } => {
                let (vty, val) = self.pop()?;
                debug_assert_eq!(vty, *any_ty);
                let sp = self.spill(vty, &val)?;
                self.rt_str_fn("utiny_panic", "void", &["ptr"]);
                self.line(format!("call void @utiny_panic(ptr {sp})"));
                self.line("unreachable");
            }
            InstructionV2::Recover { any_ty } => {
                let buf = self.v();
                self.line(format!("{buf} = alloca {{ptr, ptr}}, align 8"));
                self.rt_str_fn("utiny_recover", "i8", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i8 @utiny_recover(ptr {buf})"));
                let iv = self.v();
                self.line(format!("{iv} = load {{ptr, ptr}}, ptr {buf}, align 8"));
                self.push(*any_ty, iv);
                let _ = r;
            }
            InstructionV2::TryPush {
                catch_block,
                exc_ty,
            } => {
                self.rt_str_fn("utiny_try_push", "ptr", &["ptr", "i32"]);
                self.em.decl("declare i32 @setjmp(ptr) returns_twice");
                let jb = self.v();
                self.line(format!("{jb} = alloca [1024 x i8], align 16"));
                let t = self.v();
                self.line(format!(
                    "{t} = call ptr @utiny_try_push(ptr {jb}, i32 {})",
                    exc_ty.0
                ));
                let c = self.v();
                self.line(format!("{c} = call i32 @setjmp(ptr {jb}) returns_twice"));
                let isc = self.v();
                self.line(format!("{isc} = icmp eq i32 {c}, 1"));
                self.line(format!(
                    "br i1 {isc}, label %bb{catch_block}, label %trycont{catch_block}"
                ));
                let _ = writeln!(self.out, "trycont{catch_block}:");
                let _ = t;
            }
            InstructionV2::TryPop => {
                self.rt_str_fn("utiny_try_pop", "void", &[]);
                self.line("call void @utiny_try_pop()");
            }
            InstructionV2::ThrowAt { exc_ty, .. } => {
                let (vty, val) = self.pop()?;
                debug_assert_eq!(vty, *exc_ty);
                let sp = self.spill(vty, &val)?;
                let size = self.ctx.size_of(vty).max(1);
                self.rt_str_fn("utiny_throw", "void", &["i32", "ptr", "i64"]);
                self.line(format!(
                    "call void @utiny_throw(i32 {}, ptr {sp}, i64 {size})",
                    exc_ty.0
                ));
                self.line("unreachable");
            }
            InstructionV2::CatchValue { exc_ty } => {
                let e_llvm = self.llvm_ty(*exc_ty)?;
                let align = self.ctx.align_of(*exc_ty);
                let outp = self.v();
                self.line(format!("{outp} = alloca {e_llvm}, align {align}"));
                self.rt_str_fn("utiny_catch_value", "void", &["ptr", "i32"]);
                self.line(format!(
                    "call void @utiny_catch_value(ptr {outp}, i32 {})",
                    exc_ty.0
                ));
                let r = self.v();
                self.line(format!("{r} = load {e_llvm}, ptr {outp}, align {align}"));
                self.push(*exc_ty, r);
            }
            InstructionV2::RethrowAt { .. } => {
                self.rt_str_fn("utiny_rethrow", "void", &[]);
                self.line("call void @utiny_rethrow()");
                self.line("unreachable");
            }
            InstructionV2::ClearException => {
                self.rt_str_fn("utiny_clear_exception", "void", &[]);
                self.line("call void @utiny_clear_exception()");
            }
            InstructionV2::CleanupPush { .. } => {
                let (fty, clo) = self.pop()?;
                let is_closure = matches!(
                    self.ctx.kind(self.ctx.resolved(fty))?,
                    TypeKind::Func {
                        is_closure: true,
                        ..
                    }
                );
                if is_closure {
                    let fnp = self.v();
                    self.line(format!("{fnp} = extractvalue {{ptr, ptr}} {clo}, 0"));
                    let env = self.v();
                    self.line(format!("{env} = extractvalue {{ptr, ptr}} {clo}, 1"));
                    self.rt_str_fn("utiny_cleanup_push", "void", &["ptr", "ptr"]);
                    self.line(format!(
                        "call void @utiny_cleanup_push(ptr {fnp}, ptr {env})"
                    ));
                } else {
                    self.rt_str_fn("utiny_cleanup_push_plain", "void", &["ptr"]);
                    self.line(format!("call void @utiny_cleanup_push_plain(ptr {clo})"));
                }
            }
            _ => unreachable!("instruction is not part of the control family"),
        }
        Ok(())
    }
}

// --- dyn_ops ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_dyn_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::DynUnaryAt { op, .. } => {
                use utiny_ir::v2::inst::DynUnaryOp as U;
                let (_, a) = self.pop()?;
                // Result type depends on op (VM `eval_unary` parity): Truthy/TypeTag/
                // Len/ToStr/Repr yield STATIC values; the rest yield DynValue.
                match op {
                    U::Truthy => {
                        self.rt_str_fn("utiny_dyn_truthy_rt", "i32", &["ptr"]);
                        let c = self.v();
                        self.line(format!("{c} = call i32 @utiny_dyn_truthy_rt(ptr {a})"));
                        let r = self.v();
                        self.line(format!("{r} = icmp ne i32 {c}, 0"));
                        self.push(TypeId(1), r);
                    }
                    U::TypeTag => {
                        self.rt_str_fn("utiny_dyn_type_tag", "i32", &["ptr"]);
                        let r = self.v();
                        self.line(format!("{r} = call i32 @utiny_dyn_type_tag(ptr {a})"));
                        let i32_ty = self.find_int_ty(IntWidth::I32, true)?;
                        self.push(i32_ty, r);
                    }
                    U::Len => {
                        self.rt_str_fn("utiny_dyn_len", "i64", &["ptr"]);
                        let r = self.v();
                        self.line(format!("{r} = call i64 @utiny_dyn_len(ptr {a})"));
                        let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                        self.push(i64_ty, r);
                    }
                    U::ToStr | U::Repr => {
                        let repr = if matches!(op, U::Repr) { 1 } else { 0 };
                        // out-param {ptr, i64} string
                        self.rt_str_fn("utiny_dyn_to_str_rt", "void", &["ptr", "i32", "ptr"]);
                        let out = self.v();
                        self.line(format!("{out} = alloca {{ptr, i64}}, align 8"));
                        self.line(format!(
                            "call void @utiny_dyn_to_str_rt(ptr {a}, i32 {repr}, ptr {out})"
                        ));
                        let r = self.v();
                        self.line(format!("{r} = load {{ptr, i64}}, ptr {out}, align 8"));
                        let str_ty = self.find_type_id(TypeKind::String)?;
                        self.push(str_ty, r);
                    }
                    _ => {
                        let dyn_ty = self.dyn_ty()?;
                        self.rt_str_fn("utiny_dyn_unary_dispatch", "ptr", &["i32", "ptr"]);
                        let r = self.v();
                        let code = dyn_unary_opcode(*op);
                        self.line(format!(
                            "{r} = call ptr @utiny_dyn_unary_dispatch(i32 {code}, ptr {a})"
                        ));
                        self.push(dyn_ty, r);
                    }
                }
            }
            InstructionV2::DynBinaryAt { op, .. } => {
                use utiny_ir::v2::inst::DynBinaryOp as B;
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                // Comparison / membership ops yield a STATIC bool (VM `eval_binary`);
                // arithmetic / getitem yield DynValue.
                let is_bool_op = matches!(
                    op,
                    B::Is | B::Eq | B::Ne | B::Lt | B::Le | B::Gt | B::Ge | B::Contains
                );
                if is_bool_op {
                    self.rt_str_fn("utiny_dyn_binary_bool", "i32", &["i32", "ptr", "ptr"]);
                    let code = dyn_binary_opcode(*op);
                    let c = self.v();
                    self.line(format!(
                        "{c} = call i32 @utiny_dyn_binary_bool(i32 {code}, ptr {a}, ptr {b})"
                    ));
                    let r = self.v();
                    self.line(format!("{r} = icmp ne i32 {c}, 0"));
                    self.push(TypeId(1), r);
                } else {
                    let dyn_ty = self.dyn_ty()?;
                    self.rt_str_fn("utiny_dyn_binary_dispatch", "ptr", &["i32", "ptr", "ptr"]);
                    let r = self.v();
                    let code = dyn_binary_opcode(*op);
                    self.line(format!(
                        "{r} = call ptr @utiny_dyn_binary_dispatch(i32 {code}, ptr {a}, ptr {b})"
                    ));
                    self.push(dyn_ty, r);
                }
            }
            InstructionV2::DynContainerAt { op, arity, .. } => {
                self.emit_dyn_container(*op, *arity)?;
            }
            _ => unreachable!("instruction is not part of the dyn family"),
        }
        Ok(())
    }
}

// --- float_ops ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_float_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::FloatOpAt { ty, op, .. } => {
                let width = match self.ctx.kind(*ty)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let ft = match width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                match op {
                    FloatOp::Neg => {
                        let (_, a) = self.pop()?;
                        let r = self.v();
                        self.line(format!("{r} = fneg {ft} {a}"));
                        self.push(*ty, r);
                    }
                    _ => {
                        let (_, b) = self.pop()?;
                        let (_, a) = self.pop()?;
                        let name = match op {
                            FloatOp::Add => "fadd",
                            FloatOp::Sub => "fsub",
                            FloatOp::Mul => "fmul",
                            FloatOp::Div => "fdiv",
                            FloatOp::Neg => unreachable!(),
                        };
                        let r = self.v();
                        self.line(format!("{r} = {name} {ft} {a}, {b}"));
                        let c = self.canon_nan(&r, width);
                        self.push(*ty, c);
                    }
                }
            }
            InstructionV2::ComplexOpAt { ty, op, .. } => {
                self.emit_complex_op(*ty, *op)?;
            }
            _ => unreachable!("instruction is not part of the float family"),
        }
        Ok(())
    }
}

// --- int_arith ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_int_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::IntOpAt {
                ty,
                op,
                overflow,
                source,
            } => {
                self.emit_int_op(*ty, *op, *overflow, source)?;
            }
            _ => unreachable!("instruction is not part of the int family"),
        }
        Ok(())
    }
}

// --- interface ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_interface_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::MakeInterface {
                iface_ty,
                concrete_ty,
                itable_idx,
            } => {
                let (vty, val) = self.pop()?;
                debug_assert_eq!(vty, *concrete_ty);
                // box the concrete value on the heap
                let size = self.ctx.size_of(*concrete_ty).max(1);
                let val_llvm = self.llvm_ty(*concrete_ty)?;
                self.em.decl_malloc();
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {size})"));
                let align = self.ctx.align_of(*concrete_ty);
                self.line(format!("store {val_llvm} {val}, ptr {p}, align {align}"));
                let hdr = match itable_idx {
                    Some(i) => format!("@\"__itab_{i}\""),
                    None => format!("@\"__idesc_{}\"", concrete_ty.0),
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, ptr}} undef, ptr {hdr}, 0"
                ));
                let b = self.v();
                self.line(format!("{b} = insertvalue {{ptr, ptr}} {a}, ptr {p}, 1"));
                self.push(*iface_ty, b);
            }
            InstructionV2::CallInterfaceAt {
                iface_ty,
                method_idx,
                source: _,
            } => {
                let methods = match self.em.table.get(self.em.table.unwrap_named(*iface_ty)) {
                    Some(TypeKind::Interface { methods, .. }) => methods.clone(),
                    _ => unreachable!(),
                };
                let sig = &methods[*method_idx];
                let argc = sig.params.len();
                let mut args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    args.push(self.pop()?);
                }
                args.reverse();
                let (_, iv) = self.pop()?;
                // nil interface check: hdr null OR payload null -> trap
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let payload = self.v();
                self.line(format!("{payload} = extractvalue {{ptr, ptr}} {iv}, 1"));
                let hnull = self.v();
                self.line(format!("{hnull} = icmp ne ptr {hdr}, null"));
                let pnull = self.v();
                self.line(format!("{pnull} = icmp ne ptr {payload}, null"));
                let both = self.v();
                self.line(format!("{both} = and i1 {hnull}, {pnull}"));
                self.guard(both, "utiny_rt_trap_nil_iface");
                // method thunk ptr at hdr offset 8 + method_idx * 8
                let off = 8 + (*method_idx as u64) * 8;
                let mp = self.gep_byte_offset(&hdr, off);
                let mfn = self.v();
                self.line(format!("{mfn} = load ptr, ptr {mp}, align 8"));
                // call thunk(payload_ptr, sig_args...) — receiver unwrap happens in the thunk
                let results = sig.results.clone();
                let ret = self.ctx.ret_ty(&results)?;
                let mut arg_text = vec![format!("ptr {payload}")];
                for (t, v) in &args {
                    let lt = self.ctx.ty(*t)?;
                    arg_text.push(format!("{lt} {v}"));
                }
                self.push_call_result(&ret, &results, |rcvr| {
                    if results.is_empty() {
                        format!("call void {mfn}({})", arg_text.join(", "))
                    } else {
                        format!("{rcvr} = call {ret} {mfn}({})", arg_text.join(", "))
                    }
                })?;
            }
            InstructionV2::TypeAssertAt {
                target_ty, checked, ..
            } => {
                let (_src_iface, iv) = self.pop()?;
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let payload = self.v();
                self.line(format!("{payload} = extractvalue {{ptr, ptr}} {iv}, 1"));
                let isnull = self.v();
                self.line(format!("{isnull} = icmp eq ptr {hdr}, null"));
                let n = self.trap_counter;
                self.trap_counter += 1;
                self.line(format!("br i1 {isnull}, label %ta_nil{n}, label %ta_nn{n}"));
                let _ = writeln!(self.out, "ta_nil{n}:");
                self.line(format!("br label %ta_m{n}"));
                let _ = writeln!(self.out, "ta_nn{n}:");
                let cp = self.v();
                self.line(format!("{cp} = getelementptr i8, ptr {hdr}, i64 0"));
                let ct_l = self.v();
                self.line(format!("{ct_l} = load i32, ptr {cp}, align 4"));
                self.line(format!("br label %ta_m{n}"));
                let _ = writeln!(self.out, "ta_m{n}:");
                let ct = self.v();
                self.line(format!(
                    "{ct} = phi i32 [ -1, %ta_nil{n} ], [ {ct_l}, %ta_nn{n} ]"
                ));
                let hdr_ok = self.v();
                self.line(format!("{hdr_ok} = icmp ne ptr {hdr}, null"));
                let target_resolved = self.ctx.resolved(*target_ty);
                let target_is_iface = matches!(
                    self.em.table.get(target_resolved),
                    Some(TypeKind::Interface { .. })
                );
                if target_is_iface {
                    // lookup (dst_iface, concrete) in registry; empty iface -> idesc
                    let dst_id = target_resolved.0;
                    let methods_empty = matches!(
                        self.em.table.get(target_resolved),
                        Some(TypeKind::Interface { methods, .. }) if methods.is_empty()
                    );
                    self.rt_str_fn("utiny_iface_lookup", "ptr", &["ptr", "i32", "i32"]);
                    let reg = if self.ir.itables.is_empty() {
                        "null".to_owned()
                    } else {
                        "@\"__itab_registry\"".to_owned()
                    };
                    let found = self.v();
                    self.line(format!(
                        "{found} = call ptr @utiny_iface_lookup(ptr {reg}, i32 {dst_id}, i32 {ct})"
                    ));
                    let new_hdr = if methods_empty {
                        self.rt_str_fn("utiny_iface_idesc", "ptr", &["ptr", "i32"]);
                        let idesc_tab = if self.em.idesc_types.is_empty() {
                            "null".to_owned()
                        } else {
                            "@\"__itab_idescs\"".to_owned()
                        };
                        let h = self.v();
                        self.line(format!(
                            "{h} = call ptr @utiny_iface_idesc(ptr {idesc_tab}, i32 {ct})"
                        ));
                        h
                    } else {
                        found
                    };
                    let hdr_nn = self.v();
                    self.line(format!("{hdr_nn} = icmp ne ptr {new_hdr}, null"));
                    let okc = self.v();
                    self.line(format!("{okc} = and i1 {hdr_ok}, {hdr_nn}"));
                    // checked=true -> comma-ok (value+bool, zero+false on miss);
                    // checked=false -> direct assertion (E-TRAP-TYPE-ASSERT on miss).
                    if *checked {
                        self.emit_iface_assert_comma_ok(target_resolved, &new_hdr, &payload, &okc)?;
                    } else {
                        self.guard(okc, "utiny_rt_trap_iface_conv");
                        let a = self.v();
                        self.line(format!(
                            "{a} = insertvalue {{ptr, ptr}} undef, ptr {new_hdr}, 0"
                        ));
                        let b = self.v();
                        self.line(format!(
                            "{b} = insertvalue {{ptr, ptr}} {a}, ptr {payload}, 1"
                        ));
                        self.push(target_resolved, b);
                    }
                } else {
                    // Use raw target_ty.0 to match MakeInterface / itables for named types.
                    let want = target_ty.0;
                    let okc = self.v();
                    self.line(format!("{okc} = icmp eq i32 {ct}, {want}"));
                    let ok2 = self.v();
                    self.line(format!("{ok2} = and i1 {okc}, {hdr_ok}"));
                    if *checked {
                        self.emit_concrete_assert_comma_ok(target_resolved, &payload, &ok2)?;
                    } else {
                        self.guard(ok2, "utiny_rt_trap_iface_conv");
                        let t_llvm = self.llvm_ty(target_resolved)?;
                        let align = self.ctx.align_of(target_resolved);
                        let loaded = self.v();
                        self.line(format!(
                            "{loaded} = load {t_llvm}, ptr {payload}, align {align}"
                        ));
                        self.push(target_resolved, loaded);
                    }
                }
            }
            InstructionV2::WidenInterface { dst_iface_ty, .. } => {
                let (_src_iface, iv) = self.pop()?;
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let payload = self.v();
                self.line(format!("{payload} = extractvalue {{ptr, ptr}} {iv}, 1"));
                let isnull = self.v();
                self.line(format!("{isnull} = icmp eq ptr {hdr}, null"));
                let n = self.trap_counter;
                self.trap_counter += 1;
                self.line(format!("br i1 {isnull}, label %wi_nil{n}, label %wi_nn{n}"));
                let _ = writeln!(self.out, "wi_nil{n}:");
                self.line(format!("br label %wi_m{n}"));
                let _ = writeln!(self.out, "wi_nn{n}:");
                let cp = self.v();
                self.line(format!("{cp} = getelementptr i8, ptr {hdr}, i64 0"));
                let ct = self.v();
                self.line(format!("{ct} = load i32, ptr {cp}, align 4"));
                let dst_resolved = self.ctx.resolved(*dst_iface_ty);
                let methods_empty = matches!(
                    self.em.table.get(dst_resolved),
                    Some(TypeKind::Interface { methods, .. }) if methods.is_empty()
                );
                let new_hdr = if methods_empty {
                    self.rt_str_fn("utiny_iface_idesc", "ptr", &["ptr", "i32"]);
                    let idesc_tab = if self.em.idesc_types.is_empty() {
                        "null".to_owned()
                    } else {
                        "@\"__itab_idescs\"".to_owned()
                    };
                    let h = self.v();
                    self.line(format!(
                        "{h} = call ptr @utiny_iface_idesc(ptr {idesc_tab}, i32 {ct})"
                    ));
                    h
                } else {
                    self.rt_str_fn("utiny_iface_lookup", "ptr", &["ptr", "i32", "i32"]);
                    let reg = if self.ir.itables.is_empty() {
                        "null".to_owned()
                    } else {
                        "@\"__itab_registry\"".to_owned()
                    };
                    let h = self.v();
                    self.line(format!(
                        "{h} = call ptr @utiny_iface_lookup(ptr {reg}, i32 {}, i32 {ct})",
                        dst_resolved.0
                    ));
                    h
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, ptr}} undef, ptr {new_hdr}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, ptr}} {a}, ptr {payload}, 1"
                ));
                self.line(format!("br label %wi_m{n}"));
                let _ = writeln!(self.out, "wi_m{n}:");
                let res = self.v();
                self.line(format!(
                    "{res} = phi {{ptr, ptr}} [ zeroinitializer, %wi_nil{n} ], [ {b}, %wi_nn{n} ]"
                ));
                self.push(dst_resolved, res);
            }
            InstructionV2::InterfaceTypeId(_) => {
                let (_, iv) = self.pop()?;
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let isnull = self.v();
                self.line(format!("{isnull} = icmp eq ptr {hdr}, null"));
                let n = self.trap_counter;
                self.trap_counter += 1;
                self.line(format!("br i1 {isnull}, label %it_nil{n}, label %it_nn{n}"));
                let _ = writeln!(self.out, "it_nil{n}:");
                self.line(format!("br label %it_m{n}"));
                let _ = writeln!(self.out, "it_nn{n}:");
                let cp = self.v();
                self.line(format!("{cp} = getelementptr i8, ptr {hdr}, i64 0"));
                let ct = self.v();
                self.line(format!("{ct} = load i32, ptr {cp}, align 4"));
                let z = self.v();
                self.line(format!("{z} = zext i32 {ct} to i64"));
                self.line(format!("br label %it_m{n}"));
                let _ = writeln!(self.out, "it_m{n}:");
                let r = self.v();
                self.line(format!(
                    "{r} = phi i64 [ 0, %it_nil{n} ], [ {z}, %it_nn{n} ]"
                ));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            _ => unreachable!("instruction is not part of the interface family"),
        }
        Ok(())
    }
}

// --- map ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_map_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::MapMake { map_ty } => {
                let (kind, ksize, vsize) = self.map_kind_info(*map_ty)?;
                let m = self.v();
                if kind == 6 {
                    let (key_ty, _) = self.map_kv_tys(*map_ty)?;
                    let key_resolved = self.ctx.resolved(key_ty);
                    self.em.needed_eq_c_types.insert(key_resolved);
                    let id = key_resolved.0;
                    self.rt_str_fn("utiny_map_make_eq", "ptr", &["i32", "i32", "ptr"]);
                    self.line(format!(
                        "{m} = call ptr @utiny_map_make_eq(i32 {ksize}, i32 {vsize}, ptr @\"__eq_c_{id}\")"
                    ));
                } else {
                    self.rt_str_fn("utiny_map_make", "ptr", &["i32", "i32", "i32"]);
                    self.line(format!(
                        "{m} = call ptr @utiny_map_make(i32 {kind}, i32 {ksize}, i32 {vsize})"
                    ));
                }
                self.push(*map_ty, m);
            }
            InstructionV2::MapGetAt { map_ty, source: _ } => {
                let (key_ty, key) = self.pop()?;
                let (_, m) = self.pop()?;
                let (kind, _, _) = self.map_kind_info(*map_ty)?;
                let (kty, vty) = self.map_kv_tys(*map_ty)?;
                debug_assert_eq!(key_ty, kty);
                let kptr = self.spill(key_ty, &key)?;
                self.rt_str_fn("utiny_map_get", "{ptr, i1}", &["ptr", "i32", "ptr"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i1}} @utiny_map_get(ptr {m}, i32 {kind}, ptr {kptr})"
                ));
                let vp = self.v();
                self.line(format!("{vp} = extractvalue {{ptr, i1}} {r}, 0"));
                let ok = self.v();
                self.line(format!("{ok} = extractvalue {{ptr, i1}} {r}, 1"));
                let val_llvm = self.llvm_ty(vty)?;
                let val_align = self.ctx.align_of(vty);
                // a missing key yields a null value pointer: route through a zero page
                // so the comma-ok path never dereferences null
                self.em.decl("@\"__zero_page\" = private unnamed_addr constant [65536 x i8] zeroinitializer, align 16");
                let sp = self.v();
                self.line(format!(
                    "{sp} = select i1 {ok}, ptr {vp}, ptr @\"__zero_page\""
                ));
                let loaded = self.v();
                self.line(format!(
                    "{loaded} = load {val_llvm}, ptr {sp}, align {val_align}"
                ));
                let sel = self.v();
                self.line(format!(
                    "{sel} = select i1 {ok}, {val_llvm} {loaded}, {val_llvm} zeroinitializer"
                ));
                self.push(vty, sel);
                self.push(TypeId(1), ok);
            }
            InstructionV2::MapSetAt { map_ty, source: _ } => {
                let (vty, val) = self.pop()?;
                let (key_ty, key) = self.pop()?;
                let (_, m) = self.pop()?;
                let (kind, _, _) = self.map_kind_info(*map_ty)?;
                let (kty, vty2) = self.map_kv_tys(*map_ty)?;
                debug_assert_eq!((key_ty, vty), (kty, vty2));
                let kptr = self.spill(key_ty, &key)?;
                let vptr = self.spill(vty, &val)?;
                self.rt_str_fn("utiny_map_set", "void", &["ptr", "i32", "ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_map_set(ptr {m}, i32 {kind}, ptr {kptr}, ptr {vptr})"
                ));
            }
            InstructionV2::MapDeleteAt { .. } => {
                let (key_ty, key) = self.pop()?;
                let (mty, m) = self.pop()?;
                let (kind, _, _) = self.map_kind_info(mty)?;
                let kptr = self.spill(key_ty, &key)?;
                self.rt_str_fn("utiny_map_delete", "void", &["ptr", "i32", "ptr"]);
                self.line(format!(
                    "call void @utiny_map_delete(ptr {m}, i32 {kind}, ptr {kptr})"
                ));
            }
            InstructionV2::MapLen(map_ty) => {
                let (_, m) = self.pop()?;
                self.rt_str_fn("utiny_map_len", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_map_len(ptr {m})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
                let _ = map_ty;
            }
            InstructionV2::MapEntriesAt {
                map_ty,
                keys_slice_ty,
                vals_slice_ty,
                source: _,
            } => {
                let (_, m) = self.pop()?;
                let (kty, vty) = self.map_kv_tys(*map_ty)?;
                let (kind, ksize, vsize) = self.map_kind_info(*map_ty)?;
                let _ = kind;
                self.rt_str_fn("utiny_map_len", "i64", &["ptr"]);
                let n = self.v();
                self.line(format!("{n} = call i64 @utiny_map_len(ptr {m})"));
                // allocate key/val backing arrays (max(count,1) * size)
                self.em.decl_malloc();
                let kbytes = self.v();
                self.line(format!("{kbytes} = mul i64 {n}, {ksize}"));
                let ksmax = self.v();
                self.line(format!(
                    "{ksmax} = call i64 @llvm.umax.i64(i64 {kbytes}, i64 1)"
                ));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let kp = self.v();
                self.line(format!("{kp} = call ptr @malloc(i64 {ksmax})"));
                let vbytes = self.v();
                self.line(format!("{vbytes} = mul i64 {n}, {vsize}"));
                let vsmax = self.v();
                self.line(format!(
                    "{vsmax} = call i64 @llvm.umax.i64(i64 {vbytes}, i64 1)"
                ));
                let vp = self.v();
                self.line(format!("{vp} = call ptr @malloc(i64 {vsmax})"));
                self.rt_str_fn("utiny_map_entries", "i64", &["ptr", "ptr", "ptr"]);
                self.line(format!(
                    "call i64 @utiny_map_entries(ptr {m}, ptr {kp}, ptr {vp})"
                ));
                // build two slice values
                let ks = self.build_slice_value(*keys_slice_ty, &kp, &n, &n)?;
                let vs = self.build_slice_value(*vals_slice_ty, &vp, &n, &n)?;
                self.push(*keys_slice_ty, ks);
                self.push(*vals_slice_ty, vs);
                let _ = (kty, vty);
            }
            _ => unreachable!("instruction is not part of the map family"),
        }
        Ok(())
    }
}

// --- memory ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_memory_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::LoadLocal(slot) => {
                let (ty, ptr) =
                    self.locals
                        .get(*slot)
                        .and_then(|l| l.clone())
                        .ok_or_else(|| {
                            native_codegen_error("E-IR-LOCAL", "local slot not declared", "")
                        })?;
                let llvm_ty = self.llvm_ty(ty)?;
                let align = self.ctx.align_of(ty);
                let v = self.v();
                self.line(format!("{v} = load {llvm_ty}, ptr {ptr}, align {align}"));
                // Propagate any recorded fn index from the local slot to the new SSA value.
                if let Some(&fidx) = self.fn_slot_to_idx.get(slot) {
                    self.fn_val_to_idx.insert(v.clone(), fidx);
                }
                self.push(ty, v);
            }
            InstructionV2::StoreLocal(slot) => {
                let (ty, val) = self.pop()?;
                let (lty, ptr) =
                    self.locals
                        .get(*slot)
                        .and_then(|l| l.clone())
                        .ok_or_else(|| {
                            native_codegen_error("E-IR-LOCAL", "local slot not declared", "")
                        })?;
                debug_assert_eq!(
                    ty, lty,
                    "StoreLocal slot {slot} type mismatch in fn `{}`",
                    self.ir.functions[self.fn_idx].name
                );
                // Record any fn index carried by the stored value onto the slot.
                if let Some(&fidx) = self.fn_val_to_idx.get(&val) {
                    self.fn_slot_to_idx.insert(*slot, fidx);
                } else {
                    self.fn_slot_to_idx.remove(slot);
                }
                let llvm_ty = self.llvm_ty(lty)?;
                let align = self.ctx.align_of(lty);
                self.line(format!("store {llvm_ty} {val}, ptr {ptr}, align {align}"));
            }
            InstructionV2::Drop => {
                let _ = self.pop()?;
            }
            InstructionV2::MakeArray { ty, len } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let mut elems = Vec::with_capacity(*len as usize);
                for _ in 0..*len {
                    elems.push(self.pop()?);
                }
                elems.reverse();
                let mut cur = "undef".to_owned();
                for (i, (ety, ev)) in elems.iter().enumerate() {
                    let elt = self.llvm_ty(*ety)?;
                    let n = self.v();
                    self.line(format!(
                        "{n} = insertvalue {llvm_ty} {cur}, {elt} {ev}, {i}"
                    ));
                    cur = n;
                }
                self.push(*ty, cur);
            }
            InstructionV2::MakeStruct { ty } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Struct { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let has_bf = fields.iter().any(|f| f.bitfield.is_some());
                if has_bf {
                    // Byte-array representation: spill field values at byte offsets.
                    let size = self.ctx.size_of(*ty);
                    let slot = self.v();
                    self.line(format!("{slot} = alloca [{size} x i8], align 8"));
                    self.line(format!(
                        "store [{size} x i8] zeroinitializer, ptr {slot}, align 8"
                    ));
                    let mut vals = Vec::with_capacity(fields.len());
                    for _ in &fields {
                        vals.push(self.pop()?);
                    }
                    vals.reverse();
                    for (f, (vty, vv)) in fields.iter().zip(vals) {
                        self.store_struct_field_bytes(*ty, &slot, f, vty, &vv)?;
                    }
                    let r = self.v();
                    self.line(format!("{r} = load [{size} x i8], ptr {slot}, align 8"));
                    self.push(*ty, r);
                } else {
                    let mut vals = Vec::with_capacity(fields.len());
                    for _ in &fields {
                        vals.push(self.pop()?);
                    }
                    vals.reverse();
                    let mut cur = "undef".to_owned();
                    for (i, (vty, vv)) in vals.iter().enumerate() {
                        let vt = self.llvm_ty(*vty)?;
                        let n = self.v();
                        self.line(format!("{n} = insertvalue {llvm_ty} {cur}, {vt} {vv}, {i}"));
                        cur = n;
                    }
                    self.push(*ty, cur);
                }
            }
            InstructionV2::MakeUnion { ty, field_idx } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let (vty, vv) = self.pop()?;
                let _size = self.ctx.size_of(*ty);
                let slot = self.v();
                self.line(format!("{slot} = alloca {llvm_ty}, align 8"));
                self.line(format!(
                    "store {llvm_ty} zeroinitializer, ptr {slot}, align 8"
                ));
                let vt = self.llvm_ty(vty)?;
                let align = self.ctx.align_of(vty);
                self.line(format!("store {vt} {vv}, ptr {slot}, align {align}"));
                let _ = field_idx;
                let r = self.v();
                self.line(format!("{r} = load {llvm_ty}, ptr {slot}, align 8"));
                self.push(*ty, r);
            }
            InstructionV2::IndexArrayAt { ty, source: _ } => {
                let (idx_ty, idx) = self.pop()?;
                let (_, arr) = self.pop()?;
                let (elem, len) = match self.ctx.kind(*ty)? {
                    TypeKind::Array { elem, len } => (*elem, *len),
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(elem)?;
                let idx64 = self.widen_i64(idx_ty, &idx)?;
                if self.em.opts.safety_checks {
                    let c = self.v();
                    self.line(format!("{c} = icmp ult i64 {idx64}, {len}"));
                    self.guard(c, "utiny_rt_trap_bounds");
                }
                let arr_llvm = self.llvm_ty(*ty)?;
                let slot = self.spill(*ty, &arr)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {arr_llvm}, ptr {slot}, i64 0, i64 {idx64}"
                ));
                let r = self.v();
                let align = self.ctx.align_of(elem);
                self.line(format!("{r} = load {elem_llvm}, ptr {g}, align {align}"));
                self.push(elem, r);
            }
            InstructionV2::SetArrayElemAt { ty, source: _ } => {
                let (vty, val) = self.pop()?;
                let (idx_ty, idx) = self.pop()?;
                let (_, arr) = self.pop()?;
                let (elem, len) = match self.ctx.kind(*ty)? {
                    TypeKind::Array { elem, len } => (*elem, *len),
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let idx64 = self.widen_i64(idx_ty, &idx)?;
                if self.em.opts.safety_checks {
                    let c = self.v();
                    self.line(format!("{c} = icmp ult i64 {idx64}, {len}"));
                    self.guard(c, "utiny_rt_trap_bounds");
                }
                let arr_llvm = self.llvm_ty(*ty)?;
                let slot = self.spill(*ty, &arr)?;
                let elem_llvm = self.llvm_ty(elem)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {arr_llvm}, ptr {slot}, i64 0, i64 {idx64}"
                ));
                let align = self.ctx.align_of(elem);
                self.line(format!("store {elem_llvm} {val}, ptr {g}, align {align}"));
                let r = self.v();
                self.line(format!("{r} = load {arr_llvm}, ptr {slot}, align 8"));
                self.push(*ty, r);
            }
            InstructionV2::ProjectField { ty, field_idx } => {
                let (_, st) = self.pop()?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Struct { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let f = &fields[*field_idx];
                if fields.iter().any(|x| x.bitfield.is_some()) {
                    let slot = self.spill(*ty, &st)?;
                    let v = self.load_struct_field_bytes(*ty, &slot, f)?;
                    self.push(f.ty, v);
                } else {
                    let st_llvm = self.llvm_ty(*ty)?;
                    let r = self.v();
                    self.line(format!("{r} = extractvalue {st_llvm} {st}, {field_idx}"));
                    self.push(f.ty, r);
                }
            }
            InstructionV2::SetField { ty, field_idx } => {
                let (vty, val) = self.pop()?;
                let (_, st) = self.pop()?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Struct { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let f = &fields[*field_idx];
                debug_assert_eq!(vty, f.ty);
                if fields.iter().any(|x| x.bitfield.is_some()) {
                    let slot = self.spill(*ty, &st)?;
                    self.store_struct_field_bytes(*ty, &slot, f, vty, &val)?;
                    let size = self.ctx.size_of(*ty);
                    let r = self.v();
                    self.line(format!("{r} = load [{size} x i8], ptr {slot}, align 8"));
                    self.push(*ty, r);
                } else {
                    let st_llvm = self.llvm_ty(*ty)?;
                    let vt = self.llvm_ty(vty)?;
                    let r = self.v();
                    self.line(format!(
                        "{r} = insertvalue {st_llvm} {st}, {vt} {val}, {field_idx}"
                    ));
                    self.push(*ty, r);
                }
            }
            InstructionV2::ReadUnionFieldAt { ty, field_idx, .. } => {
                let (_, u) = self.pop()?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Union { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let f = &fields[*field_idx];
                let slot = self.spill(*ty, &u)?;
                let ft = self.llvm_ty(f.ty)?;
                let align = self.ctx.align_of(f.ty);
                let r = self.v();
                self.line(format!("{r} = load {ft}, ptr {slot}, align {align}"));
                self.push(f.ty, r);
            }
            InstructionV2::WriteUnionFieldAt { ty, field_idx, .. } => {
                let (vty, val) = self.pop()?;
                let (_, u) = self.pop()?;
                let slot = self.spill(*ty, &u)?;
                let vt = self.llvm_ty(vty)?;
                let align = self.ctx.align_of(vty);
                self.line(format!("store {vt} {val}, ptr {slot}, align {align}"));
                let u_llvm = self.llvm_ty(*ty)?;
                let r = self.v();
                self.line(format!("{r} = load {u_llvm}, ptr {slot}, align 8"));
                let _ = field_idx;
                self.push(*ty, r);
            }
            InstructionV2::WrapNamed { to, .. } => {
                let (vty, v) = self.pop()?;
                self.push(*to, v);
                let _ = vty;
            }
            InstructionV2::UnwrapNamed { to, .. } => {
                let (vty, v) = self.pop()?;
                self.push(*to, v);
                let _ = vty;
            }
            _ => unreachable!("instruction is not part of the memory family"),
        }
        Ok(())
    }
}

// --- misc ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_misc_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            // Scope bookkeeping matters only when the function registers
            // cleanups (cpp RAII / rust drop): CleanupPush scopes pair with
            // ScopeExit's LIFO run in the rt. A cleanup-free function's
            // scope pair is a pure depth counter in the VM and a no-op
            // here — without this guard every braced-block C program
            // dragged rt_go (whose ctx_switch has no wasm32 port) into
            // its wasm32 build (platform-cross-matrix evidence 2026-12-11).
            InstructionV2::ScopeEnter if self.needs_cleanup_frame => {
                self.rt_str_fn("utiny_scope_enter", "void", &[]);
                self.line("call void @utiny_scope_enter()");
            }
            InstructionV2::ScopeExit if self.needs_cleanup_frame => {
                self.rt_str_fn("utiny_scope_exit", "void", &[]);
                self.line("call void @utiny_scope_exit()");
            }
            InstructionV2::ScopeEnter | InstructionV2::ScopeExit => {}
            InstructionV2::MakeTaggedEnum { ty, variant_idx } => {
                let (variants, size) = match self.ctx.kind(*ty)? {
                    TypeKind::TaggedEnum { variants, .. } => {
                        (variants.clone(), self.ctx.size_of(*ty))
                    }
                    _ => unreachable!(),
                };
                let variant = &variants[*variant_idx];
                let llvm_ty = self.llvm_ty(*ty)?;
                // build: alloca + zero + tag + payload fields packed from offset 4
                let slot = self.v();
                self.line(format!("{slot} = alloca {llvm_ty}, align 8"));
                self.line(format!(
                    "store {llvm_ty} zeroinitializer, ptr {slot}, align 8"
                ));
                let tagp = self.v();
                self.line(format!("{tagp} = getelementptr i8, ptr {slot}, i64 0"));
                self.line(format!("store i32 {}, ptr {tagp}, align 4", variant.tag));
                let mut vals = Vec::with_capacity(variant.payload.len());
                for _ in &variant.payload {
                    vals.push(self.pop()?);
                }
                vals.reverse();
                let mut off = 4_u64;
                for ((pty, pv), fty) in vals.iter().zip(&variant.payload) {
                    debug_assert_eq!(pty, fty);
                    let f_llvm = self.llvm_ty(*fty)?;
                    let gp = self.v();
                    self.line(format!("{gp} = getelementptr i8, ptr {slot}, i64 {off}"));
                    let align = self.ctx.align_of(*fty);
                    self.line(format!("store {f_llvm} {pv}, ptr {gp}, align {align}"));
                    off += self.ctx.size_of(*fty).max(1);
                }
                let r = self.v();
                self.line(format!("{r} = load {llvm_ty}, ptr {slot}, align 8"));
                self.push(*ty, r);
                let _ = size;
            }
            InstructionV2::TaggedEnumTag { ty } => {
                let (_, e) = self.pop()?;
                let slot = self.spill(*ty, &e)?;
                let tagp = self.v();
                self.line(format!("{tagp} = getelementptr i8, ptr {slot}, i64 0"));
                let r = self.v();
                self.line(format!("{r} = load i32, ptr {tagp}, align 4"));
                let u32_ty = self.find_int_ty(IntWidth::I32, false)?;
                self.push(u32_ty, r);
            }
            InstructionV2::TaggedEnumPayloadAt {
                ty,
                variant_idx,
                field_idx,
                ..
            } => {
                let (_, e) = self.pop()?;
                let variants = match self.ctx.kind(*ty)? {
                    TypeKind::TaggedEnum { variants, .. } => variants.clone(),
                    _ => unreachable!(),
                };
                let variant = &variants[*variant_idx];
                let fty = variant.payload[*field_idx];
                let slot = self.spill(*ty, &e)?;
                // runtime tag check (E-VM-ENUM-TAG on mismatch)
                let tagp = self.v();
                self.line(format!("{tagp} = getelementptr i8, ptr {slot}, i64 0"));
                let tag = self.v();
                self.line(format!("{tag} = load i32, ptr {tagp}, align 4"));
                let okc = self.v();
                self.line(format!("{okc} = icmp eq i32 {tag}, {}", variant.tag));
                self.guard(okc, "utiny_rt_trap_enum_tag");
                let off = 4_u64
                    + variant
                        .payload
                        .iter()
                        .take(*field_idx)
                        .map(|&p| self.ctx.size_of(p).max(1))
                        .sum::<u64>();
                let gp = self.v();
                self.line(format!("{gp} = getelementptr i8, ptr {slot}, i64 {off}"));
                let f_llvm = self.llvm_ty(fty)?;
                let align = self.ctx.align_of(fty);
                let r = self.v();
                self.line(format!("{r} = load {f_llvm}, ptr {gp}, align {align}"));
                self.push(fty, r);
            }
            _ => unreachable!("instruction is not part of the misc family"),
        }
        Ok(())
    }
}

// --- ptr ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_ptr_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::StackAllocAt {
                ptr_ty,
                count_on_stack,
                ..
            } => {
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(target)?;
                let align = self.ctx.align_of(target);
                let esize = self.ctx.size_of(target);
                let slot = self.v();
                let total_bytes = if *count_on_stack {
                    let (cty, cv) = self.pop()?;
                    let c64 = self.widen_i64(cty, &cv)?;
                    if self.em.opts.safety_checks {
                        let ok = self.v();
                        self.line(format!("{ok} = icmp sgt i64 {c64}, 0"));
                        self.guard(ok, "utiny_rt_trap_bounds");
                    }
                    self.line(format!(
                        "{slot} = alloca {elem_llvm}, i64 {c64}, align {align}"
                    ));
                    let m = self.v();
                    self.line(format!("{m} = mul i64 {c64}, {esize}"));
                    m
                } else {
                    self.line(format!("{slot} = alloca {elem_llvm}, align {align}"));
                    format!("{esize}")
                };
                // VM contract: all allocations are zero-initialized
                self.em.decl("declare ptr @memset(ptr, i32, i64)");
                self.line(format!(
                    "call ptr @memset(ptr {slot}, i32 0, i64 {total_bytes})"
                ));
                self.push(*ptr_ty, slot);
            }
            InstructionV2::GlobalCell { name, ptr_ty, .. } => {
                // R2-01 rework: a file-scope mutable global lowers to one
                // module-level zero-initialized cell per name. Every function
                // references the same symbol, so cross-function writes are
                // observable (matching the VM's shared globals map).
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(target)?;
                let align = self.ctx.align_of(target);
                let symbol = self.em.intern_global_cell(name, &elem_llvm, align);
                self.push(*ptr_ty, symbol);
            }
            InstructionV2::HeapAllocAt {
                ptr_ty,
                count_on_stack,
                ..
            } => {
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let esize = self.ctx.size_of(target);
                let total = if *count_on_stack {
                    let (cty, cv) = self.pop()?;
                    let c64 = self.widen_i64(cty, &cv)?;
                    let m = self.v();
                    self.line(format!("{m} = mul i64 {c64}, {esize}"));
                    m
                } else {
                    format!("{esize}")
                };
                self.em.decl_malloc();
                let sz = self.v();
                self.line(format!(
                    "{sz} = call i64 @llvm.umax.i64(i64 {total}, i64 1)"
                ));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {sz})"));
                // VM contract: all allocations are zero-initialized
                self.em.decl("declare ptr @memset(ptr, i32, i64)");
                self.line(format!("call ptr @memset(ptr {p}, i32 0, i64 {sz})"));
                self.push(*ptr_ty, p);
            }
            InstructionV2::HeapFreeAt { .. } => {
                let (_, p) = self.pop()?;
                self.em.decl("declare void @free(ptr)");
                self.line(format!("call void @free(ptr {p})"));
            }
            InstructionV2::MarkReadonly { .. } => {
                // Pops the pointer from the operand stack (matches VM semantics);
                // read-only tracking is a VM-memory-model concern, a native no-op.
                let _ = self.pop()?;
            }
            InstructionV2::LoadPtrAt {
                ptr_ty,
                volatile,
                atomic,
                source: _,
            } => {
                let (_, p) = self.pop()?;
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                if self.em.opts.safety_checks {
                    self.null_guard(&p);
                }
                let t_llvm = self.llvm_ty(target)?;
                let align = self.ctx.align_of(target);
                let r = self.v();
                if *atomic {
                    self.line(format!(
                        "{r} = load atomic {t_llvm}, ptr {p} monotonic, align {align}"
                    ));
                } else if *volatile {
                    self.line(format!(
                        "{r} = load volatile {t_llvm}, ptr {p}, align {align}"
                    ));
                } else {
                    self.line(format!("{r} = load {t_llvm}, ptr {p}, align {align}"));
                }
                self.push(target, r);
            }
            InstructionV2::StorePtrAt {
                ptr_ty,
                volatile,
                atomic,
                source: _,
            } => {
                let (vty, val) = self.pop()?;
                let (_, p) = self.pop()?;
                if self.em.opts.safety_checks {
                    self.null_guard(&p);
                }
                let vt = self.llvm_ty(vty)?;
                let align = self.ctx.align_of(vty);
                if *atomic {
                    self.line(format!(
                        "store atomic {vt} {val}, ptr {p} monotonic, align {align}"
                    ));
                } else if *volatile {
                    self.line(format!("store volatile {vt} {val}, ptr {p}, align {align}"));
                } else {
                    self.line(format!("store {vt} {val}, ptr {p}, align {align}"));
                }
                let _ = ptr_ty;
            }
            InstructionV2::PtrAddAt { ptr_ty, .. } => {
                let (ity, iv) = self.pop()?;
                let (_, p) = self.pop()?;
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let t_llvm = self.llvm_ty(target)?;
                let i64v = self.widen_i64(ity, &iv)?;
                let r = self.v();
                self.line(format!("{r} = getelementptr {t_llvm}, ptr {p}, i64 {i64v}"));
                self.push(*ptr_ty, r);
            }
            InstructionV2::PtrDiffAt { ptr_ty, .. } => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let esize = self.ctx.size_of(target).max(1);
                let ia = self.v();
                self.line(format!("{ia} = ptrtoint ptr {a} to i64"));
                let ib = self.v();
                self.line(format!("{ib} = ptrtoint ptr {b} to i64"));
                let d = self.v();
                self.line(format!("{d} = sub i64 {ia}, {ib}"));
                let q = self.v();
                self.line(format!("{q} = sdiv exact i64 {d}, {esize}"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, q);
            }
            InstructionV2::FieldPtr {
                ptr_ty,
                field_idx,
                out_ptr_ty,
            } => {
                let (_, p) = self.pop()?;
                let pointee = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let byte_offset = match self.ctx.kind(pointee)? {
                    TypeKind::Struct { fields, .. } => fields[*field_idx].byte_offset,
                    TypeKind::Union { .. } => 0,
                    _ => unreachable!(),
                };
                let g = self.gep_byte_offset(&p, byte_offset);
                self.push(*out_ptr_ty, g);
            }
            _ => unreachable!("instruction is not part of the pointer family"),
        }
        Ok(())
    }
}

// --- rc ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_rc_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::RcNewAt { rc_ty, mutable, .. } => {
                let (vty, val) = self.pop()?;
                let elem = match self.ctx.kind(*rc_ty)? {
                    TypeKind::Rc { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let sp = self.spill(vty, &val)?;
                let size = self.ctx.size_of(elem).max(1);
                let mf = if *mutable { 1 } else { 0 };
                self.rt_str_fn("utiny_rc_new", "ptr", &["ptr", "i64", "i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call ptr @utiny_rc_new(ptr {sp}, i64 {size}, i32 {mf})"
                ));
                self.push(*rc_ty, r);
            }
            InstructionV2::RcClone { rc_ty } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_clone", "ptr", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call ptr @utiny_rc_clone(ptr {rc})"));
                self.push(*rc_ty, r);
            }
            InstructionV2::RcDropAt { .. } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_drop", "void", &["ptr"]);
                self.line(format!("call void @utiny_rc_drop(ptr {rc})"));
            }
            InstructionV2::RcDerefAt { rc_ty, .. } => {
                let (_, rc) = self.pop()?;
                let elem = match self.ctx.kind(*rc_ty)? {
                    TypeKind::Rc { elem } => *elem,
                    _ => unreachable!(),
                };
                let e_llvm = self.llvm_ty(elem)?;
                let align = self.ctx.align_of(elem);
                let outp = self.v();
                self.line(format!("{outp} = alloca {e_llvm}, align {align}"));
                self.rt_str_fn("utiny_rc_deref", "void", &["ptr", "ptr"]);
                self.line(format!("call void @utiny_rc_deref(ptr {rc}, ptr {outp})"));
                let r = self.v();
                self.line(format!("{r} = load {e_llvm}, ptr {outp}, align {align}"));
                self.push(elem, r);
            }
            InstructionV2::RcAsPtrAt { out_ptr_ty, .. } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_as_ptr", "ptr", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call ptr @utiny_rc_as_ptr(ptr {rc})"));
                self.push(*out_ptr_ty, r);
            }
            InstructionV2::RcStrongCount { .. } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_strong_count", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_rc_strong_count(ptr {rc})"));
                let u64_ty = self.find_int_ty(IntWidth::I64, false)?;
                self.push(u64_ty, r);
            }
            InstructionV2::RefCellNewAt { cell_ty, .. } => {
                let (vty, val) = self.pop()?;
                let elem = match self.ctx.kind(*cell_ty)? {
                    TypeKind::RefCell { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let sp = self.spill(vty, &val)?;
                let size = self.ctx.size_of(elem).max(1);
                self.rt_str_fn("utiny_refcell_new", "ptr", &["ptr", "i64"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call ptr @utiny_refcell_new(ptr {sp}, i64 {size})"
                ));
                self.push(*cell_ty, r);
            }
            InstructionV2::RefCellBorrowAt {
                cell_ty,
                ptr_ty,
                mutable,
                ..
            } => {
                let (_, c) = self.pop()?;
                let mf = if *mutable { 1 } else { 0 };
                self.rt_str_fn("utiny_refcell_borrow", "ptr", &["ptr", "i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call ptr @utiny_refcell_borrow(ptr {c}, i32 {mf})"
                ));
                self.push(*ptr_ty, r);
                let _ = cell_ty;
            }
            InstructionV2::RefCellReleaseAt { mutable, .. } => {
                let (_, c) = self.pop()?;
                let mf = if *mutable { 1 } else { 0 };
                self.rt_str_fn("utiny_refcell_release", "void", &["ptr", "i32"]);
                self.line(format!(
                    "call void @utiny_refcell_release(ptr {c}, i32 {mf})"
                ));
            }
            _ => unreachable!("instruction is not part of the rc family"),
        }
        Ok(())
    }
}

// --- runtime ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_runtime_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::StringLen => {
                let (_, s) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {{ptr, i64}} {s}, 1"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            InstructionV2::StringIndexAt { source: _ } => {
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let idx = self.widen_i64(ity, &iv)?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64}} {s}, 1"));
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {idx}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp slt i64 {idx}, {sl}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_bounds");
                }
                let g = self.v();
                self.line(format!("{g} = getelementptr i8, ptr {sp}, i64 {idx}"));
                let r = self.v();
                self.line(format!("{r} = load i8, ptr {g}, align 1"));
                let u8_ty = self.find_int_ty(IntWidth::I8, false)?;
                self.push(u8_ty, r);
            }
            InstructionV2::StringSliceAt { source: _ } => {
                let (hty, hv) = self.pop()?;
                let high = self.widen_i64(hty, &hv)?;
                let (lty, lv) = self.pop()?;
                let low = self.widen_i64(lty, &lv)?;
                let (sty, s) = self.pop()?;
                self.rt_str_fn(
                    "utiny_str_slice",
                    "{ptr, i64}",
                    &["{ptr, i64}", "i64", "i64"],
                );
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_str_slice({{ptr, i64}} {s}, i64 {low}, i64 {high})"
                ));
                self.push(sty, r);
            }
            InstructionV2::StringConcatAt { source: _ } => {
                let (_, b) = self.pop()?;
                let (sty, a) = self.pop()?;
                self.rt_str_fn(
                    "utiny_str_concat",
                    "{ptr, i64}",
                    &["{ptr, i64}", "{ptr, i64}"],
                );
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_str_concat({{ptr, i64}} {a}, {{ptr, i64}} {b})"
                ));
                self.push(sty, r);
            }
            InstructionV2::SelectAt {
                cases,
                has_default,
                site_id,
                ..
            } => {
                self.emit_select(cases, *has_default, *site_id)?;
            }
            InstructionV2::DynBox { from_ty } => {
                self.emit_dyn_box(*from_ty)?;
            }
            InstructionV2::DynUnboxAt { to_ty, source } => {
                self.emit_dyn_unbox(*to_ty, source)?;
            }
            InstructionV2::DynConst { lit } => {
                self.emit_dyn_const(lit)?;
            }
            _ => unreachable!("instruction is not part of the runtime family"),
        }
        Ok(())
    }
}

// --- slice ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_slice_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::SliceMakeAt {
                slice_ty,
                has_cap,
                source: _,
            } => {
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let cap_v = if *has_cap {
                    let (cty, cv) = self.pop()?;
                    Some(self.widen_i64(cty, &cv)?)
                } else {
                    None
                };
                let (lty, lv) = self.pop()?;
                let len64 = self.widen_i64(lty, &lv)?;
                let cap64 = cap_v.unwrap_or_else(|| len64.clone());
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {len64}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp sge i64 {cap64}, {len64}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_slice");
                }
                let esize = self.ctx.size_of(elem).max(1);
                self.em.decl_malloc();
                let bytes = self.v();
                self.line(format!("{bytes} = mul i64 {cap64}, {esize}"));
                let sz = self.v();
                self.line(format!(
                    "{sz} = call i64 @llvm.umax.i64(i64 {bytes}, i64 1)"
                ));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {sz})"));
                self.em.decl("declare ptr @memset(ptr, i32, i64)");
                self.line(format!("call ptr @memset(ptr {p}, i32 0, i64 {sz})"));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {p}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {len64}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {cap64}, 2"
                ));
                self.push(*slice_ty, c);
            }
            InstructionV2::SliceSubAt {
                slice_ty,
                has_max,
                source: _,
            } => {
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let max_v = if *has_max {
                    let (mty, mv) = self.pop()?;
                    Some(self.widen_i64(mty, &mv)?)
                } else {
                    None
                };
                let (hty, hv) = self.pop()?;
                let high = self.widen_i64(hty, &hv)?;
                let (lty, lv) = self.pop()?;
                let low = self.widen_i64(lty, &lv)?;
                let (_, s) = self.pop()?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let scap = self.v();
                self.line(format!("{scap} = extractvalue {{ptr, i64, i64}} {s}, 2"));
                let max = max_v.unwrap_or_else(|| scap.clone());
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {low}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp sge i64 {high}, {low}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = icmp sge i64 {max}, {high}"));
                    let c4 = self.v();
                    self.line(format!("{c4} = icmp sge i64 {scap}, {max}"));
                    let a1 = self.v();
                    self.line(format!("{a1} = and i1 {c1}, {c2}"));
                    let a2 = self.v();
                    self.line(format!("{a2} = and i1 {c3}, {c4}"));
                    let a3 = self.v();
                    self.line(format!("{a3} = and i1 {a1}, {a2}"));
                    self.guard(a3, "utiny_rt_trap_slice");
                }
                let esize = self.ctx.size_of(elem).max(1);
                let off = self.v();
                self.line(format!("{off} = mul i64 {low}, {esize}"));
                let np = self.v();
                self.line(format!("{np} = getelementptr i8, ptr {sp}, i64 {off}"));
                let nl = self.v();
                self.line(format!("{nl} = sub i64 {high}, {low}"));
                let nc = self.v();
                self.line(format!("{nc} = sub i64 {max}, {low}"));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {np}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {nl}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {nc}, 2"
                ));
                self.push(*slice_ty, c);
            }
            InstructionV2::SliceLen(ty) => {
                let (_, s) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
                let _ = ty;
            }
            InstructionV2::SliceCap(ty) => {
                let (_, s) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {{ptr, i64, i64}} {s}, 2"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
                let _ = ty;
            }
            InstructionV2::SliceGetAt {
                slice_ty,
                source: _,
            } => {
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let idx = self.widen_i64(ity, &iv)?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {idx}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp slt i64 {idx}, {sl}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_slice");
                }
                let elem_llvm = self.llvm_ty(elem)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {elem_llvm}, ptr {sp}, i64 {idx}"
                ));
                let align = self.ctx.align_of(elem);
                let r = self.v();
                self.line(format!("{r} = load {elem_llvm}, ptr {g}, align {align}"));
                self.push(elem, r);
            }
            _ => unreachable!("instruction is not part of the slice family"),
        }
        Ok(())
    }
}

// --- slice_ops ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn emit_slice_ops_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::SliceSetAt {
                slice_ty,
                source: _,
            } => {
                let (vty, val) = self.pop()?;
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let idx = self.widen_i64(ity, &iv)?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {idx}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp slt i64 {idx}, {sl}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_slice");
                }
                let elem_llvm = self.llvm_ty(elem)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {elem_llvm}, ptr {sp}, i64 {idx}"
                ));
                let align = self.ctx.align_of(elem);
                self.line(format!("store {elem_llvm} {val}, ptr {g}, align {align}"));
            }
            InstructionV2::SliceAppendAt {
                slice_ty,
                source: _,
            } => {
                let (vty, val) = self.pop()?;
                let (_, s) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let esize = self.ctx.size_of(elem).max(1);
                let elem_llvm = self.llvm_ty(elem)?;
                let align = self.ctx.align_of(elem);
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                let sc = self.v();
                self.line(format!("{sc} = extractvalue {{ptr, i64, i64}} {s}, 2"));
                let need = self.v();
                // Grow only when the length reached the capacity (or the slice
                // is nil), mirroring the VM oracle: len >= cap || data == null.
                self.line(format!("{need} = icmp sge i64 {sl}, {sc}"));
                let isnull = self.v();
                self.line(format!("{isnull} = icmp eq ptr {sp}, null"));
                let grow = self.v();
                self.line(format!("{grow} = or i1 {isnull}, {need}"));
                let n = self.trap_counter;
                self.trap_counter += 1;
                self.line(format!("br i1 {grow}, label %grow{n}, label %keep{n}"));
                let _ = writeln!(self.out, "grow{n}:");
                let nc = self.v();
                self.line(format!("{nc} = mul i64 {sc}, 2"));
                let nc2 = self.v();
                self.line(format!("{nc2} = call i64 @llvm.umax.i64(i64 {nc}, i64 1)"));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let nbytes = self.v();
                self.line(format!("{nbytes} = mul i64 {nc2}, {esize}"));
                // Go copy-on-grow: allocate a FRESH backing array. realloc
                // would move (and free) the shared backing while other slice
                // headers still reference it (stale-pointer SIGABRT or silent
                // clobber), so copy the live elements over instead.
                let npp = self.v();
                self.em.decl("declare ptr @malloc(i64)");
                self.line(format!("{npp} = call ptr @malloc(i64 {nbytes})"));
                let ncopy = self.v();
                self.line(format!("{ncopy} = mul i64 {sl}, {esize}"));
                self.em.decl("declare ptr @memcpy(ptr, ptr, i64)");
                // Guard against memcpy(npp, NULL, 0) on nil-slice append (C11 7.24.1p2 / UBSan).
                let has_copy = self.v();
                self.line(format!("{has_copy} = icmp sgt i64 {ncopy}, 0"));
                self.line(format!(
                    "br i1 {has_copy}, label %gcopy{n}, label %gdone{n}"
                ));
                let _ = writeln!(self.out, "gcopy{n}:");
                self.line(format!(
                    "call ptr @memcpy(ptr {npp}, ptr {sp}, i64 {ncopy})"
                ));
                self.line(format!("br label %gdone{n}"));
                let _ = writeln!(self.out, "gdone{n}:");
                self.line(format!("br label %merge{n}"));
                let _ = writeln!(self.out, "keep{n}:");
                self.line(format!("br label %merge{n}"));
                let _ = writeln!(self.out, "merge{n}:");
                let fp = self.v();
                self.line(format!(
                    "{fp} = phi ptr [ {npp}, %gdone{n} ], [ {sp}, %keep{n} ]"
                ));
                let fc = self.v();
                self.line(format!(
                    "{fc} = phi i64 [ {nc2}, %gdone{n} ], [ {sc}, %keep{n} ]"
                ));
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {elem_llvm}, ptr {fp}, i64 {sl}"
                ));
                self.line(format!("store {elem_llvm} {val}, ptr {g}, align {align}"));
                let nl = self.v();
                self.line(format!("{nl} = add i64 {sl}, 1"));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {fp}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {nl}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {fc}, 2"
                ));
                self.push(*slice_ty, c);
            }
            InstructionV2::SliceCopyAt {
                slice_ty,
                source: _,
            } => {
                let (_, src) = self.pop()?;
                let (_, dst) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let esize = self.ctx.size_of(elem).max(1);
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {src}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {src}, 1"));
                let dp = self.v();
                self.line(format!("{dp} = extractvalue {{ptr, i64, i64}} {dst}, 0"));
                let dl = self.v();
                self.line(format!("{dl} = extractvalue {{ptr, i64, i64}} {dst}, 1"));
                let mn = self.v();
                self.line(format!(
                    "{mn} = call i64 @llvm.umin.i64(i64 {dl}, i64 {sl})"
                ));
                self.em.decl("declare i64 @llvm.umin.i64(i64, i64)");
                let nb = self.v();
                self.line(format!("{nb} = mul i64 {mn}, {esize}"));
                self.em.decl("declare ptr @memcpy(ptr, ptr, i64)");
                self.line(format!("call ptr @memcpy(ptr {dp}, ptr {sp}, i64 {nb})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, mn);
            }
            InstructionV2::SliceFromArrayPtr {
                slice_ty,
                array_ptr_ty,
            } => {
                let (_, p) = self.pop()?;
                let target = self.ctx.resolved(*array_ptr_ty);
                let len = match self.ctx.kind(target)? {
                    TypeKind::Pointer { target, .. } => {
                        let t = self.ctx.resolved(*target);
                        match self.ctx.kind(t)? {
                            TypeKind::Array { len, .. } => *len,
                            _ => unreachable!(),
                        }
                    }
                    _ => unreachable!(),
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {p}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {len}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {len}, 2"
                ));
                self.push(*slice_ty, c);
            }
            _ => unreachable!("instruction is not part of the slice-ops family"),
        }
        Ok(())
    }
}

// --- emit_itables ---
// Method tables, identity descriptors and their lookup registries.
//
// Every table is module-scope constant data; its storage visibility follows
// `Emitter::table_visibility` (private in a standalone module object, default
// in whole-program IR).

impl<'a> Emitter<'a> {
    // ------------------------------------------------------------ itables

    fn emit_itables(&mut self, out: &mut String, ir: &ProgramIrV2) -> DiagnosticResult<()> {
        if ir.itables.is_empty() && self.idesc_types.is_empty() {
            return Ok(());
        }
        // 1. Method receiver thunks + method tables.
        // Each thunk unwraps the boxed concrete receiver (pointer) and tail-calls the
        // real method with the receiver passed by value — making the itable call
        // convention uniform (`fn(ptr recv, sig...) -> sig_results`) regardless of
        // the concrete receiver type known only at runtime at the call site.
        for (i, it) in ir.itables.iter().enumerate() {
            for (j, &midx) in it.methods.iter().enumerate() {
                let callee = &ir.functions[midx];
                let mut ctx = TyLower::new(self.table);
                let ret = ctx.ret_ty(&callee.results)?;
                let recv_ty = callee.params[0];
                let recv_llvm = ctx.ty(recv_ty)?;
                let recv_align = self.table.align_of(recv_ty).unwrap_or(8);
                let sig_params: DiagnosticResult<Vec<String>> =
                    callee.params[1..].iter().map(|&p| ctx.ty(p)).collect();
                let sig_params = sig_params?;
                let mut param_list = vec!["ptr %recv_ptr".to_owned()];
                param_list.extend(
                    sig_params
                        .iter()
                        .enumerate()
                        .map(|(k, t)| format!("{t} %a{k}")),
                );
                let call_args: Vec<String> = std::iter::once(format!("{recv_llvm} %recv"))
                    .chain(
                        sig_params
                            .iter()
                            .enumerate()
                            .map(|(k, t)| format!("{t} %a{k}")),
                    )
                    .collect();
                let mname = self.llvm_fn_name(ir, midx);
                let vis = self.fn_visibility("");
                let _ = writeln!(
                    out,
                    "define {vis}{ret} @\"__imthunk_{i}_{j}\"({}) {{",
                    param_list.join(", ")
                );
                let _ = writeln!(out, "entry:");
                let _ = writeln!(
                    out,
                    "  %recv = load {recv_llvm}, ptr %recv_ptr, align {recv_align}"
                );
                if callee.results.is_empty() {
                    let _ = writeln!(
                        out,
                        "  call void {}({})",
                        llvm_name(&mname),
                        call_args.join(", ")
                    );
                    let _ = writeln!(out, "  ret void");
                } else {
                    let _ = writeln!(
                        out,
                        "  %r = call {ret} {}({})",
                        llvm_name(&mname),
                        call_args.join(", ")
                    );
                    let _ = writeln!(out, "  ret {ret} %r");
                }
                let _ = writeln!(out, "}}");
                let _ = writeln!(out);
            }
        }
        // 2. Method tables: {i32 concrete_ty, i32 method_count, [N x ptr]} (of thunks)
        let gvis = self.table_visibility();
        for (i, it) in ir.itables.iter().enumerate() {
            let n = it.methods.len();
            let mut methods = String::new();
            for (j, _) in it.methods.iter().enumerate() {
                if j > 0 {
                    methods.push_str(", ");
                }
                methods.push_str(&format!("ptr @\"__imthunk_{i}_{j}\""));
            }
            let _ = writeln!(
                out,
                "@\"__itab_{i}\" = {gvis}constant {{i32, i32, [{n} x ptr]}} {{i32 {}, i32 {n}, [{n} x ptr] [{}]}}",
                it.concrete_ty.0, methods
            );
        }
        // 2. Identity descriptors for empty-interface targets: {i32 concrete_ty, i32 0, [0 x ptr]}
        for c in std::mem::take(&mut self.idesc_types.clone()) {
            let _ = writeln!(
                out,
                "@\"__idesc_{c}\" = {gvis}constant {{i32, i32, [0 x ptr]}} {{i32 {c}, i32 0, [0 x ptr] []}}"
            );
        }
        // 3. Lookup registry: {i32 count, [K x {i32 iface, i32 concrete, ptr desc}]}
        if !ir.itables.is_empty() {
            let k = ir.itables.len();
            let mut rows = String::new();
            for (i, it) in ir.itables.iter().enumerate() {
                if i > 0 {
                    rows.push_str(", ");
                }
                let iface = self.table.unwrap_named(it.interface_ty);
                rows.push_str(&format!(
                    "{{i32, i32, ptr}} {{i32 {}, i32 {}, ptr @\"__itab_{i}\"}}",
                    iface.0, it.concrete_ty.0
                ));
            }
            let _ = writeln!(
                out,
                "@\"__itab_registry\" = {gvis}constant {{i32, [{k} x {{i32, i32, ptr}}]}} {{i32 {k}, [{k} x {{i32, i32, ptr}}] [{rows}]}}"
            );
        }
        // 4. Identity descriptor table: {i32 count, [M x {i32 concrete, ptr desc}]}
        let idescs: Vec<u32> = self.idesc_types.iter().copied().collect();
        if !idescs.is_empty() {
            let m = idescs.len();
            let mut rows = String::new();
            for (i, c) in idescs.iter().enumerate() {
                if i > 0 {
                    rows.push_str(", ");
                }
                rows.push_str(&format!("{{i32, ptr}} {{i32 {c}, ptr @\"__idesc_{c}\"}}"));
            }
            let _ = writeln!(
                out,
                "@\"__itab_idescs\" = {gvis}constant {{i32, [{m} x {{i32, ptr}}]}} {{i32 {m}, [{m} x {{i32, ptr}}] [{rows}]}}"
            );
        }
        let _ = writeln!(out);
        Ok(())
    }
}

// --- emit_result ---
// ============================================================================
// Public entry points
// ============================================================================

pub struct EmitResult {
    pub text: String,
}

pub fn emit_program(program: &VerifiedIrV2, opts: &CodegenOptions) -> DiagnosticResult<String> {
    let ir = program.program();
    let profile = program.language_profile();
    let entry_policy = utiny_ir::v2::default_entry_policy(profile);
    let mut em = Emitter::new(&ir.type_table, opts, entry_policy);
    // Whole-program native-external imports (AC-NATIVE-07): populate the import
    // table so `CallExtern` sites (native library symbols) resolve to extern
    // `declare`s for the downstream native linker.
    em.module_imports = ir
        .extern_imports
        .iter()
        .map(|i| (i.symbol.clone(), i.params.clone(), i.results.clone()))
        .collect();
    em.scan_closures(ir)?;
    // A whole-program build that promises C ABI exports emits the same wrappers
    // and visibility discipline as a standalone module object (ABI-CC-05).
    if !ir.exports.is_empty() {
        em.plan_program_export_wrappers(ir);
        em.abi_module = true;
    }
    let mut out = String::new();
    em.emit_header(&mut out, &ir.snapshot_id);
    // Emit extern `declare`s for native-external imports so the native linker can
    // resolve them via `-L DIR -l LIB`.
    if !ir.extern_imports.is_empty() {
        for imp in &ir.extern_imports {
            let sig = extern_sig(&ir.type_table, &em.triple, &imp.params, &imp.results)?;
            let _ = writeln!(
                out,
                "declare {} {}({})",
                sig.ret,
                llvm_name(&imp.symbol),
                sig.params.join(", ")
            );
        }
        let _ = writeln!(out);
    }
    em.emit_runtime_decls(&mut out);
    for (idx, f) in ir.functions.iter().enumerate() {
        em.emit_function(&mut out, ir, idx, f)?;
    }
    if !ir.exports.is_empty() {
        em.emit_program_export_wrappers(&mut out, ir)?;
    }
    em.emit_entry_wrapper(&mut out, ir)?;
    em.emit_spawn_stubs(&mut out);
    em.emit_itables(&mut out, ir)?;
    // Interface deep-eq + dynamic-call dispatchers are emitted unconditionally
    // (emit_itables early-returns when there are no interfaces, so these must run
    // at the top level to avoid missing `@utiny_dyn_call_dispatch` / `__eq_<N>`).
    em.emit_iface_deep_eq(&mut out, ir)?;
    em.emit_dyn_call_dispatch(&mut out, ir)?;
    em.emit_string_globals(&mut out);
    em.emit_global_cells(&mut out);
    em.emit_dwarf_footer(&mut out);
    Ok(out)
}

pub fn emit_module(module: &VerifiedModuleIrV2, opts: &CodegenOptions) -> DiagnosticResult<String> {
    let m = module.module();
    let entry_policy = utiny_ir::v2::default_entry_policy(&m.language_profile);
    let mut em = Emitter::new(&m.local_type_table, opts, entry_policy);
    let program_view = ProgramIrV2 {
        target: m.target.clone(),
        snapshot_id: m.snapshot_id.clone(),
        data_model_version: m.data_model_version.clone(),
        type_rules_version: m.type_rules_version.clone(),
        numeric_semantics_version: m.numeric_semantics_version.clone(),
        type_table_digest: String::new(),
        aggregate_layout_digest: String::new(),
        type_table: m.local_type_table.clone(),
        functions: m.functions.clone(),
        itables: m.itables.clone(),
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    // Record module imports so `CallExtern { import_idx }` resolves to the extern symbol.
    em.module_imports = m
        .imports
        .iter()
        .map(|i| (i.symbol.clone(), i.params.clone(), i.results.clone()))
        .collect();
    em.scan_closures(&program_view)?;
    // ABI-SYM-06: the module export surface must not declare one public C
    // symbol twice, or plan_export_wrappers emits duplicate wrapper and
    // .utiny_internal definitions (SPEC-ABI-001 6.4).
    crate::abi_symbol_collision::ensure_unique_public_exports(std::slice::from_ref(module))?;
    em.plan_export_wrappers(module);
    em.abi_module = true;
    let mut out = String::new();
    em.emit_header(&mut out, &m.module_id);
    for imp in &m.imports {
        let sig = extern_sig(&m.local_type_table, &em.triple, &imp.params, &imp.results)?;
        let _ = writeln!(
            out,
            "declare {} {}({})",
            sig.ret,
            llvm_name(&imp.symbol),
            sig.params.join(", ")
        );
    }
    let _ = writeln!(out);
    em.emit_runtime_decls(&mut out);
    for (idx, f) in m.functions.iter().enumerate() {
        em.emit_function(&mut out, &program_view, idx, f)?;
    }
    em.emit_export_wrappers(&mut out, module, &program_view)?;
    em.emit_iface_deep_eq(&mut out, &program_view)?;
    em.emit_dyn_call_dispatch(&mut out, &program_view)?;
    em.emit_string_globals(&mut out);
    em.emit_global_cells(&mut out);
    em.emit_dwarf_footer(&mut out);
    Ok(out)
}

// ============================================================================
// Type lowering
// ============================================================================

struct TyLower<'a> {
    table: &'a TypeTable,
    cache: BTreeMap<TypeId, String>,
}

impl<'a> TyLower<'a> {
    fn new(table: &'a TypeTable) -> Self {
        Self {
            table,
            cache: BTreeMap::new(),
        }
    }

    fn kind(&self, ty: TypeId) -> DiagnosticResult<&'a TypeKind> {
        self.table
            .get(self.table.unwrap_named(ty))
            .ok_or_else(|| native_codegen_error("E-IR-TYPE-ID", "type id out of bounds", ""))
    }

    fn resolved(&self, ty: TypeId) -> TypeId {
        self.table.unwrap_named(ty)
    }

    fn ty(&mut self, ty: TypeId) -> DiagnosticResult<String> {
        if let Some(c) = self.cache.get(&ty) {
            return Ok(c.clone());
        }
        let resolved = self.resolved(ty);
        if resolved != ty {
            let inner = self.ty(resolved)?;
            self.cache.insert(ty, inner.clone());
            return Ok(inner);
        }
        let text = match self.kind(ty)? {
            TypeKind::Unit => "void".to_owned(),
            TypeKind::Bool => "i1".to_owned(),
            TypeKind::Int { width, .. } => match width {
                IntWidth::I8 => "i8".to_owned(),
                IntWidth::I16 => "i16".to_owned(),
                IntWidth::I32 => "i32".to_owned(),
                IntWidth::I64 => "i64".to_owned(),
            },
            TypeKind::Float { width } => match width {
                FloatWidth::F32 => "float".to_owned(),
                FloatWidth::F64 => "double".to_owned(),
            },
            TypeKind::Complex { elem } => match elem {
                FloatWidth::F32 => "{float, float}".to_owned(),
                FloatWidth::F64 => "{double, double}".to_owned(),
            },
            TypeKind::String => "{ptr, i64}".to_owned(),
            TypeKind::Slice { .. } => "{ptr, i64, i64}".to_owned(),
            TypeKind::Array { elem, len } => {
                let e = self.ty(*elem)?;
                format!("[{len} x {e}]")
            }
            TypeKind::Struct { fields, size, .. } => {
                if fields.iter().any(|f| f.bitfield.is_some()) {
                    format!("[{size} x i8]")
                } else {
                    let mut parts = Vec::with_capacity(fields.len());
                    for f in fields {
                        parts.push(self.ty(f.ty)?);
                    }
                    format!("{{{}}}", parts.join(", "))
                }
            }
            TypeKind::Union { size, .. } => format!("[{size} x i8]"),
            TypeKind::Enum { underlying, .. } => self.ty(*underlying)?,
            TypeKind::Pointer { .. } => "ptr".to_owned(),
            TypeKind::Func { is_closure, .. } => {
                if *is_closure {
                    "{ptr, ptr}".to_owned()
                } else {
                    "ptr".to_owned()
                }
            }
            TypeKind::Named { .. } => unreachable!("named resolved above"),
            TypeKind::Map { .. } => "ptr".to_owned(),
            TypeKind::Interface { .. } => "{ptr, ptr}".to_owned(),
            TypeKind::Chan { .. } => "ptr".to_owned(),
            TypeKind::Rc { .. } | TypeKind::RefCell { .. } => "ptr".to_owned(),
            TypeKind::TaggedEnum { .. } => {
                let size = self.size_of(ty);
                format!("[{size} x i8]")
            }
            // ADR-017 §2.2: boxed dynamic value = opaque pointer to a heap
            // `utiny_dyn_t` tagged union managed by `libutiny_rt_poly`.
            TypeKind::DynValue => "ptr".to_owned(),
        };
        self.cache.insert(ty, text.clone());
        Ok(text)
    }

    fn ret_ty(&mut self, results: &[TypeId]) -> DiagnosticResult<String> {
        match results.len() {
            0 => Ok("void".to_owned()),
            1 => self.ty(results[0]),
            _ => {
                let mut parts = Vec::with_capacity(results.len());
                for &r in results {
                    parts.push(self.ty(r)?);
                }
                Ok(format!("{{{}}}", parts.join(", ")))
            }
        }
    }

    fn int_bits_signed(&self, ty: TypeId) -> DiagnosticResult<(u8, bool)> {
        match self.kind(ty)? {
            TypeKind::Int { width, signed } => Ok((width.bits(), *signed)),
            TypeKind::Bool => Ok((1, false)),
            TypeKind::Enum { underlying, .. } => self.int_bits_signed(*underlying),
            _ => Err(native_codegen_error(
                "E-IR-TYPE",
                "expected integer type",
                "",
            )),
        }
    }

    fn size_of(&self, ty: TypeId) -> u64 {
        self.table.size_of(ty).unwrap_or(1)
    }

    fn align_of(&self, ty: TypeId) -> u64 {
        self.table.align_of(ty).unwrap_or(1)
    }
}

// ============================================================================
// Closure analysis
// ============================================================================

#[derive(Default)]
struct ClosurePlan {
    /// Functions whose declared `params[0]` IS the captured env pointer (Go closure literals).
    expects_env: BTreeSet<usize>,
    /// Functions needing a `$clo` env-compatible trampoline (Go plain func values).
    trampoline: BTreeSet<usize>,
}

// --- emit_select ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- select lowering

    fn emit_select(
        &mut self,
        cases: &[utiny_ir::v2::inst::SelectCaseOp],
        has_default: bool,
        site_id: u32,
    ) -> DiagnosticResult<()> {
        use utiny_ir::v2::inst::SelectCaseOp;
        // 1. pop operands per case (VM reverse order) and park them in allocas
        struct CaseCtx {
            chan: String,
            val_ptr: Option<String>,
            esize: u64,
            is_send: bool,
            dst_slot: Option<usize>,
            ok_slot: Option<usize>,
            elem_ty: TypeId,
        }
        let mut ctxs: Vec<CaseCtx> = Vec::with_capacity(cases.len());
        for c in cases.iter().rev() {
            match c {
                SelectCaseOp::Send { chan_ty } => {
                    let (vty, val) = self.pop()?;
                    let (_, ch) = self.pop()?;
                    let elem = match self.ctx.kind(*chan_ty)? {
                        TypeKind::Chan { elem, .. } => *elem,
                        _ => unreachable!(),
                    };
                    debug_assert_eq!(vty, elem);
                    let vptr = self.spill(vty, &val)?;
                    ctxs.push(CaseCtx {
                        chan: ch,
                        val_ptr: Some(vptr),
                        esize: self.ctx.size_of(elem).max(1),
                        is_send: true,
                        dst_slot: None,
                        ok_slot: None,
                        elem_ty: elem,
                    });
                }
                SelectCaseOp::Recv {
                    chan_ty,
                    dst_slot,
                    ok_slot,
                } => {
                    let (_, ch) = self.pop()?;
                    let elem = match self.ctx.kind(*chan_ty)? {
                        TypeKind::Chan { elem, .. } => *elem,
                        _ => unreachable!(),
                    };
                    ctxs.push(CaseCtx {
                        chan: ch,
                        val_ptr: None,
                        esize: self.ctx.size_of(elem).max(1),
                        is_send: false,
                        dst_slot: *dst_slot,
                        ok_slot: *ok_slot,
                        elem_ty: elem,
                    });
                }
            }
        }
        ctxs.reverse();
        let sid = site_id as usize;
        // VM contract: SelectAt pushes the selected case index (i64), or cases.len()
        // when the default case is taken. Route it through a temp alloca across branches.
        let sel_idx_slot = self.v();
        self.line(format!("{sel_idx_slot} = alloca i64, align 8"));
        // 2. evaluation loop: first ready case wins; else default or park+retry
        self.line(format!("br label %select_{sid}_check0"));
        for (i, cc) in ctxs.iter().enumerate() {
            let _ = writeln!(self.out, "select_{sid}_check{i}:");
            let probe = if cc.is_send {
                "utiny_chan_send_ready"
            } else {
                "utiny_chan_recv_ready"
            };
            self.rt_str_fn(probe, "i1", &["ptr"]);
            let r = self.v();
            self.line(format!(
                "{r} = call i1 @{probe}(ptr {chan})",
                chan = cc.chan
            ));
            let next = if i + 1 < ctxs.len() {
                format!("select_{sid}_check{}", i + 1)
            } else if has_default {
                format!("select_{sid}_default")
            } else {
                format!("select_{sid}_park")
            };
            self.line(format!(
                "br i1 {r}, label %select_{sid}_case{i}, label %{next}"
            ));
        }
        if has_default {
            let _ = writeln!(self.out, "select_{sid}_default:");
            self.line(format!(
                "store i64 {}, ptr {sel_idx_slot}, align 8",
                ctxs.len()
            ));
            self.line(format!("br label %select_{sid}_done"));
        } else {
            let _ = writeln!(self.out, "select_{sid}_park:");
            for cc in &ctxs {
                self.rt_str_fn(
                    "utiny_select_wait_register",
                    "void",
                    &["ptr", "i32", "ptr", "i64"],
                );
                let vp = cc.val_ptr.clone().unwrap_or_else(|| "null".to_owned());
                let is_send = if cc.is_send { 1 } else { 0 };
                self.line(format!(
                    "call void @utiny_select_wait_register(ptr {chan}, i32 {is_send}, ptr {vp}, i64 {esize})",
                    chan = cc.chan,
                    esize = cc.esize
                ));
            }
            self.rt_str_fn("utiny_select_wait_park", "void", &[]);
            self.line("call void @utiny_select_wait_park()");
            self.rt_str_fn("utiny_select_wait_cleanup", "void", &[]);
            self.line("call void @utiny_select_wait_cleanup()");
            self.line(format!("br label %select_{sid}_check0"));
        }
        // 3. case bodies
        for (i, cc) in ctxs.iter().enumerate() {
            let _ = writeln!(self.out, "select_{sid}_case{i}:");
            if cc.is_send {
                self.rt_str_fn("utiny_chan_send", "void", &["ptr", "ptr"]);
                let vp = cc.val_ptr.clone().expect("send case has val");
                self.line(format!(
                    "call void @utiny_chan_send(ptr {chan}, ptr {vp})",
                    chan = cc.chan
                ));
            } else {
                let elem_llvm = self.llvm_ty(cc.elem_ty)?;
                let align = self.ctx.align_of(cc.elem_ty);
                let outp = self.v();
                self.line(format!("{outp} = alloca {elem_llvm}, align {align}"));
                let okp = self.v();
                self.line(format!("{okp} = alloca i8, align 1"));
                self.rt_str_fn("utiny_chan_recv", "void", &["ptr", "ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_chan_recv(ptr {chan}, ptr {outp}, ptr {okp})",
                    chan = cc.chan
                ));
                if let Some(dst) = cc.dst_slot {
                    let r = self.v();
                    self.line(format!("{r} = load {elem_llvm}, ptr {outp}, align {align}"));
                    let (_, ptr) = self.locals[dst].clone().ok_or_else(|| {
                        native_codegen_error("E-IR-LOCAL", "select dst slot missing", "")
                    })?;
                    self.line(format!("store {elem_llvm} {r}, ptr {ptr}, align {align}"));
                }
                if let Some(ok_slot) = cc.ok_slot {
                    let ok8 = self.v();
                    self.line(format!("{ok8} = load i8, ptr {okp}, align 1"));
                    let ok1 = self.v();
                    self.line(format!("{ok1} = icmp ne i8 {ok8}, 0"));
                    let (_, ptr) = self.locals[ok_slot].clone().ok_or_else(|| {
                        native_codegen_error("E-IR-LOCAL", "select ok slot missing", "")
                    })?;
                    self.line(format!("store i1 {ok1}, ptr {ptr}, align 1"));
                }
            }
            self.line(format!("store i64 {i}, ptr {sel_idx_slot}, align 8"));
            self.line(format!("br label %select_{sid}_done"));
        }
        let _ = writeln!(self.out, "select_{sid}_done:");
        let idx = self.v();
        self.line(format!("{idx} = load i64, ptr {sel_idx_slot}, align 8"));
        let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
        self.push(i64_ty, idx);
        Ok(())
    }

    // ------------------------------------------------------------- assert helpers

    fn emit_iface_assert_comma_ok(
        &mut self,
        target_iface: TypeId,
        new_hdr: &str,
        payload: &str,
        okc: &str,
    ) -> DiagnosticResult<()> {
        let a = self.v();
        self.line(format!(
            "{a} = insertvalue {{ptr, ptr}} undef, ptr {new_hdr}, 0"
        ));
        let b = self.v();
        self.line(format!(
            "{b} = insertvalue {{ptr, ptr}} {a}, ptr {payload}, 1"
        ));
        let sel = self.v();
        self.line(format!(
            "{sel} = select i1 {okc}, {{ptr, ptr}} {b}, {{ptr, ptr}} zeroinitializer"
        ));
        self.push(target_iface, sel);
        self.push(TypeId(1), okc.to_owned());
        Ok(())
    }

    fn emit_concrete_assert_comma_ok(
        &mut self,
        target_ty: TypeId,
        payload: &str,
        okc: &str,
    ) -> DiagnosticResult<()> {
        let t_llvm = self.llvm_ty(target_ty)?;
        let align = self.ctx.align_of(target_ty);
        // nil-interface payloads are null: route the load through a zero page so the
        // comma-ok path never dereferences null (loaded bytes are discarded by select).
        self.em.decl("@\"__zero_page\" = private unnamed_addr constant [65536 x i8] zeroinitializer, align 16");
        let sp = self.v();
        self.line(format!(
            "{sp} = select i1 {okc}, ptr {payload}, ptr @\"__zero_page\""
        ));
        let loaded = self.v();
        self.line(format!("{loaded} = load {t_llvm}, ptr {sp}, align {align}"));
        let sel = self.v();
        self.line(format!(
            "{sel} = select i1 {okc}, {t_llvm} {loaded}, {t_llvm} zeroinitializer"
        ));
        self.push(target_ty, sel);
        self.push(TypeId(1), okc.to_owned());
        Ok(())
    }

    fn find_type_id(&self, kind: TypeKind) -> DiagnosticResult<TypeId> {
        // Fixed prefix slots for canonical scalars.
        match kind {
            TypeKind::String => Ok(TypeId(14)),
            _ => Err(native_codegen_error(
                "E-IR-TYPE",
                "unsupported canonical type",
                "",
            )),
        }
    }

    /// Locates the `TypeKind::DynValue` type id in the program type table.
    fn dyn_ty(&self) -> DiagnosticResult<TypeId> {
        for (i, k) in self.em.table.entries().iter().enumerate() {
            if matches!(k, TypeKind::DynValue) {
                return Ok(TypeId(i as u32));
            }
        }
        Err(native_codegen_error(
            "E-IR-TYPE",
            "DynValue type not present in type table",
            "the frontend must intern TypeKind::DynValue before emitting Dyn instructions",
        ))
    }

    fn find_int_ty(&self, width: IntWidth, signed: bool) -> DiagnosticResult<TypeId> {
        let slot = match (width, signed) {
            (IntWidth::I8, true) => 2,
            (IntWidth::I8, false) => 3,
            (IntWidth::I16, true) => 4,
            (IntWidth::I16, false) => 5,
            (IntWidth::I32, true) => 6,
            (IntWidth::I32, false) => 7,
            (IntWidth::I64, true) => 8,
            (IntWidth::I64, false) => 9,
        };
        Ok(TypeId(slot))
    }
}

// --- emitter ---
// ============================================================================
// Emitter
// ============================================================================

struct Emitter<'a> {
    table: &'a TypeTable,
    opts: &'a CodegenOptions,
    entry_policy: EntrySignaturePolicy,
    plan: ClosurePlan,
    strings: BTreeMap<Vec<u8>, usize>,
    decls: BTreeSet<String>,
    /// R2-01 rework: interned mutable global cells. Maps the IR-level global
    /// name to its pre-rendered module-level zero-initialized definition line;
    /// first reference wins, all later references reuse the same symbol so
    /// cross-function writes observe one storage object.
    global_cells: BTreeMap<String, String>,
    uses_rt: BTreeSet<&'static str>,
    dwarf_files: BTreeMap<String, usize>,
    dwarf_nodes: Vec<String>,
    dwarf_next: usize,
    /// Memoised line-0 `!DILocation` per DISubprogram scope (span-less instruction
    /// fallback so `--debug` IR always validates).
    dwarf_line0: BTreeMap<usize, usize>,
    line_indices: BTreeMap<String, LineIndex>,
    triple: String,
    datalayout: String,
    /// Concrete type ids that need a no-methods identity descriptor (`@__idesc_N`)
    /// (empty-interface `MakeInterface` / `WidenInterface` / `TypeAssertAt` targets).
    idesc_types: BTreeSet<u32>,
    /// The program spawns goroutines: loop back-edges get cooperative yield points.
    has_goroutines: bool,
    /// Per-spawn-site starter shims emitted after all functions.
    spawn_stubs: Vec<String>,
    /// Direct spawn target function indices whose `__gostart_fn_<N>` stub was already emitted.
    direct_spawn_emitted: BTreeSet<usize>,
    /// Functions containing `DeferPush { recover_block: Some(rb) }`: fn idx -> rb block idx.
    defer_recover_blocks: BTreeMap<usize, usize>,
    /// Functions containing `CleanupPush`: need the RAII frame drain at every `ret`.
    cleanup_frame_fns: BTreeSet<usize>,
    /// Concrete type ids for which a `__eq_<N>` deep-equality function has been emitted
    /// (interface payload structural comparison, Phase 1 M3-d).
    eq_fns_emitted: BTreeSet<u32>,
    /// Non-interface types (structs, arrays) compared via `CompareAt` that need `__eq_<N>`.
    needed_eq_types: BTreeSet<TypeId>,
    /// Map key types needing a C-ABI `i8 @__eq_c_<N>(ptr, ptr)` wrapper for `utiny_map_make_eq`.
    needed_eq_c_types: BTreeSet<TypeId>,
    /// Function indices that can be reached via a boxed `DynValue` (`ConstFunc` /
    /// `MakeClosure` whose value is later `DynBox`ed). Used to emit the
    /// `@utiny_dyn_call_dispatch` switch table for `CallDyn`.
    dyn_call_fns: BTreeSet<usize>,
    /// Module-level imports (symbol + signature) for resolving `CallExtern` when
    /// emitting a standalone module (empty for whole-program emission, where the
    /// linker has already rewritten `CallExtern` to `CallDirect`).
    module_imports: Vec<(String, Vec<TypeId>, Vec<TypeId>)>,
    /// ABI-CC-05: functions whose public symbol carries a C ABI wrapper, mapped
    /// to the internal name their real definition is emitted under.
    fn_name_overrides: BTreeMap<usize, String>,
    /// ABI-SYM-04: a standalone module is being emitted, so every definition
    /// that is not a visible C ABI export gets `hidden` visibility (the symbol
    /// stays external for cross-module static linking) and module-scope tables
    /// become `private`.
    abi_module: bool,
    /// C ABI symbols this module exports (public, not hidden, not `main`).
    visible_export_symbols: BTreeSet<String>,
}

impl<'a> Emitter<'a> {
    fn new(
        table: &'a TypeTable,
        opts: &'a CodegenOptions,
        entry_policy: EntrySignaturePolicy,
    ) -> Self {
        let (triple, datalayout) = match opts
            .target_triple
            .as_deref()
            .and_then(utiny_abi::abi_codegen_profile)
        {
            Some(profile) => (profile.triple.to_owned(), profile.datalayout.to_owned()),
            None => target_triple_and_datalayout(),
        };
        Self {
            table,
            opts,
            entry_policy,
            plan: ClosurePlan::default(),
            strings: BTreeMap::new(),
            decls: BTreeSet::new(),
            global_cells: BTreeMap::new(),
            uses_rt: BTreeSet::new(),
            dwarf_files: BTreeMap::new(),
            dwarf_nodes: Vec::new(),
            // DWARF metadata node counter starts above the fixed module-level ids
            // (!996/!997 module-flags, !998 compile-unit, !999 empty list, !1000 void
            // subroutine type) so large projects with many DILocation/DIFile nodes
            // never collide with them ("Metadata id is already used").
            dwarf_next: 1001,
            dwarf_line0: BTreeMap::new(),
            line_indices: BTreeMap::new(),
            triple,
            datalayout,
            idesc_types: BTreeSet::new(),
            has_goroutines: false,
            spawn_stubs: Vec::new(),
            direct_spawn_emitted: BTreeSet::new(),
            defer_recover_blocks: BTreeMap::new(),
            cleanup_frame_fns: BTreeSet::new(),
            eq_fns_emitted: BTreeSet::new(),
            needed_eq_types: BTreeSet::new(),
            needed_eq_c_types: BTreeSet::new(),
            dyn_call_fns: BTreeSet::new(),
            module_imports: Vec::new(),
            fn_name_overrides: BTreeMap::new(),
            abi_module: false,
            visible_export_symbols: BTreeSet::new(),
        }
    }

    /// LLVM IR function attribute suffix for active sanitizers (LLVM ignores
    /// `-fsanitize=address`/`thread` on `.ll` inputs without these attributes).
    fn sanitizer_attr_suffix(&self) -> String {
        let mut out = String::new();
        for s in &self.opts.sanitizers {
            match s.as_str() {
                "address" => out.push_str(" sanitize_address"),
                "thread" => out.push_str(" sanitize_thread"),
                _ => {}
            }
        }
        out
    }

    /// LLVM linkage prefix for a function definition in a module object. Visible
    /// C ABI exports (and `main`) stay `default`; every other definition is
    /// `hidden`, which is a private external on Mach-O and a non-exported global
    /// on ELF while still resolving for static cross-module links.
    fn fn_visibility(&self, name: &str) -> &'static str {
        if self.abi_module && name != "main" && !self.visible_export_symbols.contains(name) {
            "hidden "
        } else {
            ""
        }
    }

    /// Storage prefix for module-scope constant tables (itables and identity
    /// descriptors): private in module objects, default in whole-program IR.
    fn table_visibility(&self) -> &'static str {
        if self.abi_module { "private " } else { "" }
    }

    fn scan_closures(&mut self, ir: &ProgramIrV2) -> DiagnosticResult<()> {
        for (fn_idx, f) in ir.functions.iter().enumerate() {
            for b in &f.blocks {
                for inst in &b.instructions {
                    match inst {
                        InstructionV2::MakeClosure {
                            func_ty,
                            function,
                            env_ptr_ty,
                        } => {
                            let is_clo = matches!(
                                self.table.get(self.table.unwrap_named(*func_ty)),
                                Some(TypeKind::Func {
                                    is_closure: true,
                                    ..
                                })
                            );
                            if env_ptr_ty.is_some() {
                                self.plan.expects_env.insert(*function);
                            } else if is_clo {
                                self.plan.trampoline.insert(*function);
                            }
                        }
                        // NOTE: `ConstFunc` with a closure-capable Func TypeId is rejected by
                        // `verify_ir_v2` (closures must be built via `MakeClosure`), so no
                        // trampoline planning is needed for `ConstFunc` here.
                        InstructionV2::MakeInterface {
                            concrete_ty,
                            itable_idx,
                            ..
                        } => {
                            if itable_idx.is_none() {
                                self.idesc_types.insert(concrete_ty.0);
                            }
                        }
                        InstructionV2::SpawnGoroutineDirect { .. }
                        | InstructionV2::SpawnGoroutineIndirect { .. } => {
                            self.has_goroutines = true;
                        }
                        InstructionV2::DeferPush {
                            recover_block: Some(rb),
                            ..
                        } => {
                            self.defer_recover_blocks.insert(fn_idx, *rb);
                        }
                        InstructionV2::CleanupPush { .. } => {
                            self.cleanup_frame_fns.insert(fn_idx);
                        }
                        _ => {}
                    }
                }
            }
        }
        // Every concrete type appearing in program itables may also be widened/asserted
        // into the empty interface (`any`): pre-register its identity descriptor.
        for it in &ir.itables {
            self.idesc_types.insert(it.concrete_ty.0);
        }
        Ok(())
    }

    // ------------------------------------------------------------ spawn stubs

    fn emit_spawn_stubs(&mut self, out: &mut String) {
        for stub in std::mem::take(&mut self.spawn_stubs) {
            out.push_str(&stub);
            let _ = writeln!(out);
        }
    }
}

// --- export_abi ---
// ABI-CC-05: the C ABI shape of exported functions.
//
// 'ModuleIrV2::exports' names the symbols a native C caller links against,
// but the exported function body keeps utiny's plain internal signature. Each
// public export is therefore emitted as a wrapper with the measured C ABI
// ('SPEC-ABI-001' section 5): a 24-byte result crosses through a hidden sret
// pointer, a 24-byte input crosses as a pointer (byval on SysV), and a
// register-sized integer aggregate is coerced into its measured register
// classes. The real definition keeps the plain signature under a
// '.utiny_internal' suffix and every internal reference is renamed through
// 'Emitter::fn_name_overrides', so recursive, indirect and spawn calls stay
// coherent.

impl<'a> Emitter<'a> {
    /// Rename the definition behind every public export so its symbol can
    /// carry the C ABI wrapper.
    fn plan_export_wrappers(&mut self, module: &VerifiedModuleIrV2) {
        for export in &module.module().exports {
            if !export.is_public || export.is_hidden || export.symbol == "main" {
                continue;
            }
            self.visible_export_symbols.insert(export.symbol.clone());
            self.fn_name_overrides
                .entry(export.local_fn_idx)
                .or_insert_with(|| format!("{}.utiny_internal", export.symbol));
        }
    }

    fn emit_export_wrappers(
        &mut self,
        out: &mut String,
        module: &VerifiedModuleIrV2,
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        for export in &module.module().exports {
            if !export.is_public || export.is_hidden || export.symbol == "main" {
                continue;
            }
            self.emit_export_wrapper(
                out,
                &export.symbol,
                export.local_fn_idx,
                &export.params,
                &export.results,
                ir,
            )?;
        }
        Ok(())
    }

    /// ABI-CC-05 whole-program: rename the definition behind every promised
    /// C ABI export so the wrapper can take over the public symbol.
    fn plan_program_export_wrappers(&mut self, ir: &ProgramIrV2) {
        for (symbol, &fn_idx) in &ir.exports {
            if symbol == "main" {
                continue;
            }
            self.visible_export_symbols.insert(symbol.clone());
            self.fn_name_overrides
                .entry(fn_idx)
                .or_insert_with(|| format!("{symbol}.utiny_internal"));
        }
    }

    fn emit_program_export_wrappers(
        &mut self,
        out: &mut String,
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        for (symbol, &fn_idx) in &ir.exports {
            if symbol == "main" {
                continue;
            }
            let Some(function) = ir.functions.get(fn_idx) else {
                return Err(utiny_base::diagnostic::Diagnostic::project_config(
                    "E-ABI-CC-UNSUPPORTED",
                    format!("whole-program export {symbol:?} references missing function {fn_idx}"),
                    "rebuild the program so the export table points at a defined function",
                ));
            };
            self.emit_export_wrapper(out, symbol, fn_idx, &function.params, &function.results, ir)?;
        }
        Ok(())
    }

    fn emit_export_wrapper(
        &mut self,
        out: &mut String,
        symbol: &str,
        fn_idx: usize,
        params: &[TypeId],
        results: &[TypeId],
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        let sig = extern_sig(self.table, &self.triple, params, results)?;
        let mut ctx = TyLower::new(self.table);
        let mut parameters: Vec<String> = Vec::new();
        let mut body = String::new();
        let mut raw_args: Vec<String> = Vec::new();
        if sig.sret.is_some() {
            parameters.push(format!(
                "ptr sret({}) align {} %sret",
                sig.sret_llvm, sig.sret_align
            ));
        }
        for (index, (&param, arg_abi)) in params.iter().zip(&sig.args).enumerate() {
            let lowered = ctx.ty(param)?;
            let align = self.table.align_of(param).unwrap_or(8);
            match arg_abi {
                ArgAbi::Plain => {
                    parameters.push(format!(
                        "{} %arg{index}",
                        typed(self.table, param, &lowered)
                    ));
                    raw_args.push(format!("{lowered} %arg{index}"));
                }
                ArgAbi::Pointer {
                    byval,
                    align: arg_align,
                } => {
                    if *byval {
                        parameters.push(format!(
                            "ptr byval({lowered}) align {arg_align} %arg{index}"
                        ));
                    } else {
                        parameters.push(format!("ptr %arg{index}"));
                    }
                    let loaded = format!("%p{index}");
                    let _ = writeln!(
                        body,
                        "  {loaded} = load {lowered}, ptr %arg{index}, align {align}"
                    );
                    raw_args.push(format!("{lowered} {loaded}"));
                }
                ArgAbi::Split(chunks) => {
                    for (piece, chunk) in chunks.iter().enumerate() {
                        parameters.push(format!("{} %arg{index}_{piece}", chunk.llvm));
                    }
                    let slot = format!("%w{index}");
                    let _ = writeln!(body, "  {slot} = alloca [2 x i64], align 8");
                    for (piece, chunk) in chunks.iter().enumerate() {
                        let address = if chunk.offset == 0 {
                            slot.clone()
                        } else {
                            let address = format!("%w{index}_{piece}ptr");
                            let _ = writeln!(
                                body,
                                "  {address} = getelementptr i8, ptr {slot}, i64 {}",
                                chunk.offset
                            );
                            address
                        };
                        let _ = writeln!(
                            body,
                            "  store {} %arg{index}_{piece}, ptr {address}, align 8",
                            chunk.llvm
                        );
                    }
                    let loaded = format!("%p{index}");
                    let _ = writeln!(
                        body,
                        "  {loaded} = load {lowered}, ptr {slot}, align {align}"
                    );
                    raw_args.push(format!("{lowered} {loaded}"));
                }
            }
        }
        let internal = llvm_name(&self.llvm_fn_name(ir, fn_idx));
        let raw_ret = ctx.ret_ty(results)?;
        let call_args = raw_args.join(", ");
        let ret = match &sig.ret_abi {
            RetAbi::Coerced { llvm } => {
                let _ = writeln!(body, "  %r0 = call {raw_ret} {internal}({call_args})");
                let _ = writeln!(body, "  %wret = alloca [2 x i64], align 8");
                let _ = writeln!(body, "  store {raw_ret} %r0, ptr %wret, align 8");
                let _ = writeln!(body, "  %c0 = load {llvm}, ptr %wret, align 8");
                let _ = writeln!(body, "  ret {llvm} %c0");
                llvm.clone()
            }
            RetAbi::Plain if sig.sret.is_some() => {
                let _ = writeln!(body, "  %r0 = call {raw_ret} {internal}({call_args})");
                let _ = writeln!(
                    body,
                    "  store {raw_ret} %r0, ptr %sret, align {}",
                    sig.sret_align
                );
                let _ = writeln!(body, "  ret void");
                "void".to_owned()
            }
            RetAbi::Plain if results.is_empty() => {
                let _ = writeln!(body, "  call void {internal}({call_args})");
                let _ = writeln!(body, "  ret void");
                "void".to_owned()
            }
            RetAbi::Plain => {
                let _ = writeln!(body, "  %r0 = call {raw_ret} {internal}({call_args})");
                let _ = writeln!(body, "  ret {raw_ret} %r0");
                sig.ret.clone()
            }
        };
        let _ = writeln!(
            out,
            "define {ret} {}({}) {{",
            llvm_name(symbol),
            parameters.join(", ")
        );
        let _ = writeln!(out, "entry:");
        out.push_str(&body);
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        Ok(())
    }
}

// --- fn_ref_name ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn fn_ref_name(&self, idx: usize) -> String {
        llvm_name(&self.em.llvm_fn_name(self.ir, idx))
    }

    fn fn_ref_clo_name(&self, idx: usize) -> String {
        llvm_name(&format!("{}$clo", self.em.llvm_fn_name(self.ir, idx)))
    }

    // ------------------------------------------------------------- map helpers

    fn map_kv_tys(&self, map_ty: TypeId) -> DiagnosticResult<(TypeId, TypeId)> {
        match self.ctx.kind(map_ty)? {
            TypeKind::Map { key, value } => Ok((*key, *value)),
            _ => unreachable!(),
        }
    }

    /// Returns `(kind, key_size, value_size)` for the rt_go map object.
    fn map_kind_info(&self, map_ty: TypeId) -> DiagnosticResult<(i32, u64, u64)> {
        let (key_ty, val_ty) = self.map_kv_tys(map_ty)?;
        let kind = self.map_key_kind(key_ty)?;
        let ksize = self.ctx.size_of(key_ty).max(1);
        let vsize = self.ctx.size_of(val_ty).max(1);
        Ok((kind, ksize, vsize))
    }

    fn map_key_kind(&self, key_ty: TypeId) -> DiagnosticResult<i32> {
        let key_resolved = self.ctx.resolved(key_ty);
        match self.ctx.kind(key_resolved)? {
            TypeKind::Bool => Ok(0),
            TypeKind::Int { signed: true, .. } => Ok(1),
            TypeKind::Int { signed: false, .. }
            | TypeKind::Pointer { .. }
            | TypeKind::Chan { .. }
            | TypeKind::Rc { .. }
            | TypeKind::RefCell { .. } => Ok(2),
            TypeKind::Float { .. } => Ok(3),
            TypeKind::Complex { .. } => Ok(4),
            TypeKind::String => Ok(5),
            TypeKind::Enum { underlying, .. } => self.map_key_kind(*underlying),
            TypeKind::Array { .. } | TypeKind::Struct { .. } | TypeKind::Interface { .. } => Ok(6),
            other => Err(native_codegen_error(
                "E-NATIVE-UNSUPPORTED-TYPE",
                format!("map key type is not supported by the native ordered map: {other:?}"),
                "scalar, pointer/channel, string, array, struct, and interface map keys are supported",
            )),
        }
    }

    fn build_slice_value(
        &mut self,
        _slice_ty: TypeId,
        ptr: &str,
        len: &str,
        cap: &str,
    ) -> DiagnosticResult<String> {
        let a = self.v();
        self.line(format!(
            "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {ptr}, 0"
        ));
        let b = self.v();
        self.line(format!(
            "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {len}, 1"
        ));
        let c = self.v();
        self.line(format!(
            "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {cap}, 2"
        ));
        Ok(c)
    }

    // ------------------------------------------------------------- spawn helpers

    /// Packs spawn arguments into a heap block and returns `(arg_ptr, stub_llvm_text)`.
    fn emit_spawn_stub_direct(
        &mut self,
        function: usize,
        args: &[(TypeId, String)],
    ) -> DiagnosticResult<(String, String)> {
        let callee = &self.ir.functions[function];
        let results = callee.results.clone();
        let ret = self.ctx.ret_ty(&results)?;
        let ret_decl = ret_decl(self.em.table, &results, &ret);
        let name = self.fn_ref_name(function);
        self.em.decl_malloc();
        // pack args: layout each at 8-byte aligned offsets, load back in the stub
        let argp = self.v();
        let total = (args.len().max(1) * 8) as u64;
        self.line(format!("{argp} = call ptr @malloc(i64 {total})"));
        let mut stub_body = String::new();
        for (i, (ty, val)) in args.iter().enumerate() {
            let lt = self.ctx.ty(*ty)?;
            let off = (i * 8) as u64;
            let gp = self.v();
            self.line(format!("{gp} = getelementptr i8, ptr {argp}, i64 {off}"));
            self.line(format!("store {lt} {val}, ptr {gp}, align 8"));
            let _ = writeln!(
                stub_body,
                "  %ap{off} = getelementptr i8, ptr %argp, i64 {off}"
            );
            let _ = writeln!(stub_body, "  %a{off} = load {lt}, ptr %ap{off}, align 8");
        }
        let call_args: Vec<String> = args
            .iter()
            .enumerate()
            .map(|(i, ty)| {
                let lt = self.ctx.ty(ty.0)?;
                Ok(format!("{} %a{}", typed(self.em.table, ty.0, &lt), i * 8))
            })
            .collect::<DiagnosticResult<Vec<_>>>()?;
        let mut stub = String::new();
        let stub_name = stub_name_direct(function);
        let vis = self.em.fn_visibility("");
        let san = self.em.sanitizer_attr_suffix();
        let _ = writeln!(stub, "define {vis}void @\"{stub_name}\"(ptr %argp){san} {{");
        let _ = writeln!(stub, "entry:");
        stub.push_str(&stub_body);
        if results.is_empty() {
            let _ = writeln!(stub, "  call void {name}({})", call_args.join(", "));
        } else {
            let _ = writeln!(
                stub,
                "  %r = call {ret_decl} {name}({})",
                call_args.join(", ")
            );
        }
        let _ = writeln!(stub, "  ret void");
        let _ = writeln!(stub, "}}");
        Ok((argp, stub))
    }

    fn emit_spawn_stub_indirect(
        &mut self,
        func_ty: TypeId,
        params: &[TypeId],
        is_closure: bool,
        args: &[(TypeId, String)],
        fval: &str,
    ) -> DiagnosticResult<(String, String)> {
        let results = match self.em.table.get(self.em.table.unwrap_named(func_ty)) {
            Some(TypeKind::Func { results, .. }) => results.clone(),
            _ => unreachable!(),
        };
        let ret = self.ctx.ret_ty(&results)?;
        let ret_decl = ret_decl(self.em.table, &results, &ret);
        self.em.decl_malloc();
        // pack {fn, env, args...}
        let argp = self.v();
        let total = ((args.len() + 2).max(1) * 8) as u64;
        self.line(format!("{argp} = call ptr @malloc(i64 {total})"));
        let (fnv, envv) = if is_closure {
            let f = self.v();
            self.line(format!("{f} = extractvalue {{ptr, ptr}} {fval}, 0"));
            let e = self.v();
            self.line(format!("{e} = extractvalue {{ptr, ptr}} {fval}, 1"));
            (f, e)
        } else {
            (fval.to_owned(), "null".to_owned())
        };
        self.line(format!("store ptr {fnv}, ptr {argp}, align 8"));
        let env_off = 8_u64;
        let egp = self.v();
        self.line(format!(
            "{egp} = getelementptr i8, ptr {argp}, i64 {env_off}"
        ));
        self.line(format!("store ptr {envv}, ptr {egp}, align 8"));
        let mut stub_body = String::new();
        let _ = writeln!(stub_body, "  %fn = load ptr, ptr %argp, align 8");
        let _ = writeln!(
            stub_body,
            "  %envp = getelementptr i8, ptr %argp, i64 {env_off}"
        );
        let _ = writeln!(stub_body, "  %env = load ptr, ptr %envp, align 8");
        for (i, (ty, val)) in args.iter().enumerate() {
            let lt = self.ctx.ty(*ty)?;
            let off = ((i + 2) * 8) as u64;
            let gp = self.v();
            self.line(format!("{gp} = getelementptr i8, ptr {argp}, i64 {off}"));
            self.line(format!("store {lt} {val}, ptr {gp}, align 8"));
            let _ = writeln!(
                stub_body,
                "  %ap{off} = getelementptr i8, ptr %argp, i64 {off}"
            );
            let _ = writeln!(stub_body, "  %a{off} = load {lt}, ptr %ap{off}, align 8");
        }
        let mut call_args: Vec<String> = Vec::new();
        if is_closure {
            call_args.push("ptr %env".to_owned());
        }
        for (i, ty) in args.iter().enumerate() {
            let lt = self.ctx.ty(ty.0)?;
            call_args.push(format!(
                "{} %a{}",
                typed(self.em.table, ty.0, &lt),
                (i + 2) * 8
            ));
        }
        let _ = params;
        let stub_id = self.em.spawn_stubs.len();
        let mut stub = String::new();
        let vis = self.em.fn_visibility("");
        let san = self.em.sanitizer_attr_suffix();
        let _ = writeln!(
            stub,
            "define {vis}void @\"__gostart_{stub_id}\"(ptr %argp){san} {{"
        );
        let _ = writeln!(stub, "entry:");
        stub.push_str(&stub_body);
        if results.is_empty() {
            let _ = writeln!(stub, "  call void %fn({})", call_args.join(", "));
        } else {
            let _ = writeln!(stub, "  %r = call {ret_decl} %fn({})", call_args.join(", "));
        }
        let _ = writeln!(stub, "  ret void");
        let _ = writeln!(stub, "}}");
        Ok((argp, stub))
    }
}

// --- func_codegen ---
// ============================================================================
// Per-function codegen
// ============================================================================

struct FuncCodegen<'e, 'a> {
    em: &'e mut Emitter<'a>,
    ir: &'e ProgramIrV2,
    fn_idx: usize,
    dbg_scope: Option<usize>,
    cur_dbg: Option<usize>,
    has_defer_frame: bool,
    needs_cleanup_frame: bool,
    cleanup_marker_slot: Option<String>,
    ctx: TyLower<'a>,
    vstack: Vec<(TypeId, String)>,
    locals: Vec<Option<(TypeId, String)>>,
    /// SSA value name -> IR function index for fn values (ConstFunc / MakeClosure),
    /// propagated through StoreLocal/LoadLocal so `DynBox` recovers the index.
    fn_val_to_idx: std::collections::BTreeMap<String, usize>,
    fn_slot_to_idx: std::collections::BTreeMap<usize, usize>,
    vcounter: usize,
    trap_counter: usize,
    out: String,
}

impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn v(&mut self) -> String {
        let n = self.vcounter;
        self.vcounter += 1;
        format!("%v{n}")
    }

    fn line(&mut self, text: impl AsRef<str>) {
        match self.cur_dbg {
            Some(node) => {
                let _ = writeln!(self.out, "  {}, !dbg !{node}", text.as_ref());
            }
            None => {
                let _ = writeln!(self.out, "  {}", text.as_ref());
            }
        }
    }

    fn pop(&mut self) -> DiagnosticResult<(TypeId, String)> {
        self.vstack.pop().ok_or_else(|| {
            native_codegen_error(
                "E-NATIVE-STACK-UNDERFLOW",
                "operand stack underflow",
                "internal compiler invariant violated; verified IR must keep a balanced stack",
            )
        })
    }

    fn push(&mut self, ty: TypeId, val: String) {
        self.vstack.push((ty, val));
    }

    fn llvm_ty(&mut self, ty: TypeId) -> DiagnosticResult<String> {
        self.ctx.ty(ty)
    }

    // ------------------------------------------------------------- helpers

    /// Emits a conditional trap: `%cond` true → continue, false → call trap + unreachable.
    fn guard(&mut self, cond: String, trap_fn: &'static str) {
        let n = self.trap_counter;
        self.trap_counter += 1;
        self.em.rt(trap_fn);
        self.em
            .decl(format!("declare void @{trap_fn}() cold noreturn"));
        self.line(format!("br i1 {cond}, label %cont{n}, label %trap{n}"));
        let _ = writeln!(self.out, "trap{n}:");
        self.line(format!("call void @{trap_fn}()"));
        self.line("unreachable");
        let _ = writeln!(self.out, "cont{n}:");
    }

    fn null_guard(&mut self, ptr: &str) {
        let c = self.v();
        self.line(format!("{c} = icmp ne ptr {ptr}, null"));
        self.guard(c, "utiny_rt_trap_null");
    }

    fn spill(&mut self, ty: TypeId, val: &str) -> DiagnosticResult<String> {
        let llvm_ty = self.ctx.ty(ty)?;
        let align = self.ctx.align_of(ty);
        let slot = self.v();
        self.line(format!("{slot} = alloca {llvm_ty}, align {align}"));
        self.line(format!("store {llvm_ty} {val}, ptr {slot}, align {align}"));
        Ok(slot)
    }

    fn gep_byte_offset(&mut self, base: &str, offset: u64) -> String {
        let r = self.v();
        self.line(format!("{r} = getelementptr i8, ptr {base}, i64 {offset}"));
        r
    }

    fn canon_nan(&mut self, val: &str, width: FloatWidth) -> String {
        let ft = match width {
            FloatWidth::F32 => "float",
            FloatWidth::F64 => "double",
        };
        let c = self.v();
        self.line(format!("{c} = fcmp uno {ft} {val}, {val}"));
        let r = self.v();
        let nan_bits = match width {
            FloatWidth::F32 => 0x7FC0_0000_u64,
            FloatWidth::F64 => 0x7FF8_0000_0000_0000_u64,
        };
        self.line(format!(
            "{r} = select i1 {c}, {ft} {nan_const}, {ft} {val}",
            nan_const = float_hex_const(width, nan_bits)
        ));
        r
    }
}

// --- gen_eq ---
impl<'a> EqGen<'a> {
    /// Returns the SSA name of an `i1` holding `(*ap) == (*bp)` for `ty`.
    fn gen_eq(&mut self, ty: TypeId, ap: &str, bp: &str) -> DiagnosticResult<String> {
        let resolved = self.table.unwrap_named(ty);
        let kind = self.kind(resolved)?.clone();
        match &kind {
            TypeKind::Unit => {
                // Unit payloads are always equal.
                let r = self.v();
                self.line(format!("{r} = icmp eq i1 1, 1"));
                Ok(r)
            }
            TypeKind::Bool | TypeKind::Int { .. } | TypeKind::Enum { .. } => {
                let lt = match &kind {
                    TypeKind::Bool => "i1".to_owned(),
                    TypeKind::Int { width, .. } => match width {
                        IntWidth::I8 => "i8".to_owned(),
                        IntWidth::I16 => "i16".to_owned(),
                        IntWidth::I32 => "i32".to_owned(),
                        IntWidth::I64 => "i64".to_owned(),
                    },
                    TypeKind::Enum { .. } => {
                        let (bits, _) = self.int_bits(resolved)?;
                        format!("i{bits}")
                    }
                    _ => unreachable!(),
                };
                let align = self.align_of(resolved);
                let x = self.v();
                self.line(format!("{x} = load {lt}, ptr {ap}, align {align}"));
                let y = self.v();
                self.line(format!("{y} = load {lt}, ptr {bp}, align {align}"));
                let r = self.v();
                self.line(format!("{r} = icmp eq {lt} {x}, {y}"));
                Ok(r)
            }
            TypeKind::Float { width } => {
                let lt = match width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let align = self.align_of(resolved);
                let x = self.v();
                self.line(format!("{x} = load {lt}, ptr {ap}, align {align}"));
                let y = self.v();
                self.line(format!("{y} = load {lt}, ptr {bp}, align {align}"));
                let r = self.v();
                // `fcmp oeq` matches the VM's `eval_f64_cmp(Eq)` (NaN != NaN).
                self.line(format!("{r} = fcmp oeq {lt} {x}, {y}"));
                Ok(r)
            }
            TypeKind::Complex { elem } => {
                let lt = match elem {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let align = self.align_of(resolved);
                let esz = match elem {
                    FloatWidth::F32 => 4u64,
                    FloatWidth::F64 => 8u64,
                };
                // Compare re and im components separately, then AND.
                let x0 = self.v();
                self.line(format!("{x0} = load {lt}, ptr {ap}, align {align}"));
                let y0 = self.v();
                self.line(format!("{y0} = load {lt}, ptr {bp}, align {align}"));
                let ap1 = self.v();
                self.line(format!("{ap1} = getelementptr i8, ptr {ap}, i64 {esz}"));
                let bp1 = self.v();
                self.line(format!("{bp1} = getelementptr i8, ptr {bp}, i64 {esz}"));
                let x1 = self.v();
                self.line(format!("{x1} = load {lt}, ptr {ap1}, align {align}"));
                let y1 = self.v();
                self.line(format!("{y1} = load {lt}, ptr {bp1}, align {align}"));
                let re = self.v();
                self.line(format!("{re} = fcmp oeq {lt} {x0}, {y0}"));
                let im = self.v();
                self.line(format!("{im} = fcmp oeq {lt} {x1}, {y1}"));
                let r = self.v();
                self.line(format!("{r} = and i1 {re}, {im}"));
                Ok(r)
            }
            TypeKind::String => {
                // Load both {ptr, i64} and defer to the deterministic byte compare.
                let x = self.v();
                self.line(format!("{x} = load {{ptr, i64}}, ptr {ap}, align 8"));
                let y = self.v();
                self.line(format!("{y} = load {{ptr, i64}}, ptr {bp}, align 8"));
                let c = self.v();
                self.line(format!(
                    "{c} = call i8 @utiny_str_eq({{ptr, i64}} {x}, {{ptr, i64}} {y})"
                ));
                let r = self.v();
                self.line(format!("{r} = icmp ne i8 {c}, 0"));
                Ok(r)
            }
            TypeKind::Pointer { .. }
            | TypeKind::Chan { .. }
            | TypeKind::Rc { .. }
            | TypeKind::RefCell { .. }
            | TypeKind::Map { .. } => {
                // VM identity semantics: equal iff both null (maps) or same handle.
                // Native pointers compare by address; null == null holds.
                let x = self.v();
                self.line(format!("{x} = load ptr, ptr {ap}, align 8"));
                let y = self.v();
                self.line(format!("{y} = load ptr, ptr {bp}, align 8"));
                let r = self.v();
                self.line(format!("{r} = icmp eq ptr {x}, {y}"));
                Ok(r)
            }
            TypeKind::Func { is_closure, .. } => {
                if *is_closure {
                    // Closure {fn, env}: VM `Closure` eq is "both function none".
                    // Native closure payloads compare fn ptr identity.
                    let x = self.v();
                    self.line(format!("{x} = load {{ptr, ptr}}, ptr {ap}, align 8"));
                    let y = self.v();
                    self.line(format!("{y} = load {{ptr, ptr}}, ptr {bp}, align 8"));
                    let xf = self.v();
                    self.line(format!("{xf} = extractvalue {{ptr, ptr}} {x}, 0"));
                    let yf = self.v();
                    self.line(format!("{yf} = extractvalue {{ptr, ptr}} {y}, 0"));
                    let r = self.v();
                    self.line(format!("{r} = icmp eq ptr {xf}, {yf}"));
                    Ok(r)
                } else {
                    let x = self.v();
                    self.line(format!("{x} = load ptr, ptr {ap}, align 8"));
                    let y = self.v();
                    self.line(format!("{y} = load ptr, ptr {bp}, align 8"));
                    let r = self.v();
                    self.line(format!("{r} = icmp eq ptr {x}, {y}"));
                    Ok(r)
                }
            }
            TypeKind::Slice { .. } => {
                // VM `Slice` eq is "both data null". Compare data pointer null-ness.
                let x = self.v();
                self.line(format!("{x} = load {{ptr, i64, i64}}, ptr {ap}, align 8"));
                let y = self.v();
                self.line(format!("{y} = load {{ptr, i64, i64}}, ptr {bp}, align 8"));
                let xp = self.v();
                self.line(format!("{xp} = extractvalue {{ptr, i64, i64}} {x}, 0"));
                let yp = self.v();
                self.line(format!("{yp} = extractvalue {{ptr, i64, i64}} {y}, 0"));
                let xn = self.v();
                self.line(format!("{xn} = icmp eq ptr {xp}, null"));
                let yn = self.v();
                self.line(format!("{yn} = icmp eq ptr {yp}, null"));
                let r = self.v();
                self.line(format!("{r} = and i1 {xn}, {yn}"));
                Ok(r)
            }
            TypeKind::Array { elem, len } => {
                // Element-wise AND fold.
                let elem = *elem;
                let len = *len;
                let esz = self.size_of(elem).max(1);
                let mut acc: Option<String> = None;
                for i in 0..len {
                    let off = i * esz;
                    let eap = self.v();
                    self.line(format!("{eap} = getelementptr i8, ptr {ap}, i64 {off}"));
                    let ebp = self.v();
                    self.line(format!("{ebp} = getelementptr i8, ptr {bp}, i64 {off}"));
                    let e = self.gen_eq(elem, &eap, &ebp)?;
                    acc = Some(match acc {
                        None => e,
                        Some(prev) => {
                            let r = self.v();
                            self.line(format!("{r} = and i1 {prev}, {e}"));
                            r
                        }
                    });
                }
                match acc {
                    Some(r) => Ok(r),
                    None => {
                        // Zero-length arrays are always equal.
                        let r = self.v();
                        self.line(format!("{r} = icmp eq i1 1, 1"));
                        Ok(r)
                    }
                }
            }
            TypeKind::Struct { fields, size, .. } => {
                let fields = fields.clone();
                let size = *size;
                if fields.iter().any(|f| f.bitfield.is_some()) {
                    // Bitfield struct: byte-wise compare of the whole `[size x i8]`.
                    return self.gen_bytes_eq(ap, bp, size);
                }
                let mut acc: Option<String> = None;
                for f in &fields {
                    let eap = self.v();
                    self.line(format!(
                        "{eap} = getelementptr i8, ptr {ap}, i64 {}",
                        f.byte_offset
                    ));
                    let ebp = self.v();
                    self.line(format!(
                        "{ebp} = getelementptr i8, ptr {bp}, i64 {}",
                        f.byte_offset
                    ));
                    let e = self.gen_eq(f.ty, &eap, &ebp)?;
                    acc = Some(match acc {
                        None => e,
                        Some(prev) => {
                            let r = self.v();
                            self.line(format!("{r} = and i1 {prev}, {e}"));
                            r
                        }
                    });
                }
                match acc {
                    Some(r) => Ok(r),
                    None => {
                        let r = self.v();
                        self.line(format!("{r} = icmp eq i1 1, 1"));
                        Ok(r)
                    }
                }
            }
            TypeKind::Union { size, .. } => {
                // Union: conservative byte-wise compare of the whole representation.
                let size = *size;
                self.gen_bytes_eq(ap, bp, size)
            }
            TypeKind::TaggedEnum { .. } => {
                let size = self.size_of(resolved);
                // 1. Compare tags.
                let ta = self.v();
                self.line(format!("{ta} = load i32, ptr {ap}, align 4"));
                let tb = self.v();
                self.line(format!("{tb} = load i32, ptr {bp}, align 4"));
                let tag_eq = self.v();
                self.line(format!("{tag_eq} = icmp eq i32 {ta}, {tb}"));
                // 2. Payload: byte-wise compare of the payload region is the VM's
                //    structural semantics for the active variant. Because the tag is
                //    already equal, both active variants are the same; compare the
                //    packed payload bytes from offset 4 (skipping padding is not
                //    required for determinism since both sides were built by the
                //    same `MakeTaggedEnum` zero-initialised alloca layout).
                let payload_bytes = size.saturating_sub(4);
                if payload_bytes == 0 {
                    return Ok(tag_eq);
                }
                let pay = self.gen_bytes_eq_offset(ap, bp, 4, payload_bytes)?;
                let r = self.v();
                self.line(format!("{r} = and i1 {tag_eq}, {pay}"));
                Ok(r)
            }
            TypeKind::Interface { .. } => {
                // Nested interface payload: recurse via the dispatcher.
                let x = self.v();
                self.line(format!("{x} = load {{ptr, ptr}}, ptr {ap}, align 8"));
                let y = self.v();
                self.line(format!("{y} = load {{ptr, ptr}}, ptr {bp}, align 8"));
                let xd = self.v();
                self.line(format!("{xd} = extractvalue {{ptr, ptr}} {x}, 0"));
                let xp = self.v();
                self.line(format!("{xp} = extractvalue {{ptr, ptr}} {x}, 1"));
                let yd = self.v();
                self.line(format!("{yd} = extractvalue {{ptr, ptr}} {y}, 0"));
                let yp = self.v();
                self.line(format!("{yp} = extractvalue {{ptr, ptr}} {y}, 1"));
                // nil handling: both desc null -> true; exactly one null -> false.
                let xn = self.v();
                self.line(format!("{xn} = icmp eq ptr {xd}, null"));
                let yn = self.v();
                self.line(format!("{yn} = icmp eq ptr {yd}, null"));
                let both_nil = self.v();
                self.line(format!("{both_nil} = and i1 {xn}, {yn}"));
                let one_nil = self.v();
                self.line(format!("{one_nil} = xor i1 {xn}, {yn}"));
                let not_one = self.v();
                self.line(format!("{not_one} = xor i1 {one_nil}, 1"));
                let call = self.v();
                self.line(format!(
                    "{call} = call i1 @utiny_iface_deep_eq(ptr {xd}, ptr {xp}, ptr {yd}, ptr {yp})"
                ));
                let deep = self.v();
                self.line(format!("{deep} = and i1 {not_one}, {call}"));
                let r = self.v();
                self.line(format!("{r} = or i1 {both_nil}, {deep}"));
                Ok(r)
            }
            TypeKind::DynValue => Err(native_codegen_error(
                "E-NATIVE-UNSUPPORTED-TYPE",
                "DynValue interface payload deep equality lands with the DynValue object model",
                "tracked for the DynValue container milestone",
            )),
            TypeKind::Named { .. } => unreachable!("named resolved above"),
        }
    }
}

// --- go_int_min_const_fn ---
fn go_int_min_const(tbits: u8, tsigned: bool) -> String {
    if !tsigned {
        return "0".to_owned();
    }
    match tbits {
        8 => "-128".to_owned(),
        16 => "-32768".to_owned(),
        32 => "-2147483648".to_owned(),
        _ => "-9223372036854775808".to_owned(),
    }
}

fn go_int_max_const(tbits: u8, tsigned: bool) -> String {
    match (tbits, tsigned) {
        (8, true) => "127".to_owned(),
        (16, true) => "32767".to_owned(),
        (32, true) => "2147483647".to_owned(),
        (_, true) => "9223372036854775807".to_owned(),
        (8, false) => "255".to_owned(),
        (16, false) => "65535".to_owned(),
        (32, false) => "4294967295".to_owned(),
        (_, false) => "-1".to_owned(),
    }
}

fn stdout_global(triple: &str, stderr: bool) -> &'static str {
    let is_apple =
        triple.contains("-apple-") || triple.contains("darwin") || triple.contains("macosx");
    if is_apple {
        if stderr { "__stderrp" } else { "__stdoutp" }
    } else if stderr {
        "stderr"
    } else {
        "stdout"
    }
}

fn stub_name_direct(function: usize) -> String {
    format!("__gostart_fn_{function}")
}

// ============================================================================
// DynValue opcode maps (must match `utiny_rt_poly` dispatch tables, M3-d)
// ============================================================================

fn dyn_unary_opcode(op: utiny_ir::v2::inst::DynUnaryOp) -> u32 {
    use utiny_ir::v2::inst::DynUnaryOp as O;
    match op {
        O::Neg => 0,
        O::Pos => 1,
        O::BitNot => 2,
        O::Not => 3,
        O::Truthy => 4,
        O::TypeTag => 5,
        O::Len => 6,
        O::ToStr => 7,
        O::Repr => 8,
        O::Clone => 9,
    }
}

fn dyn_binary_opcode(op: utiny_ir::v2::inst::DynBinaryOp) -> u32 {
    use utiny_ir::v2::inst::DynBinaryOp as O;
    match op {
        O::Add => 0,
        O::Sub => 1,
        O::Mul => 2,
        O::TrueDiv => 3,
        O::FloorDiv => 4,
        O::Mod => 5,
        O::Pow => 6,
        O::BitAnd => 7,
        O::BitOr => 8,
        O::BitXor => 9,
        O::Shl => 10,
        O::Shr => 11,
        O::Eq => 12,
        O::Ne => 13,
        O::Lt => 14,
        O::Le => 15,
        O::Gt => 16,
        O::Ge => 17,
        O::Is => 18,
        O::Contains => 19,
        O::GetItem => 20,
    }
}

fn dyn_container_opcode(op: &utiny_ir::v2::inst::DynContainerOp) -> u32 {
    use utiny_ir::v2::inst::DynContainerOp as O;
    match op {
        O::MakeTuple => 0,
        O::MakeList => 1,
        O::MakeSet => 2,
        O::MakeDict => 3,
        O::MakeObject { .. } => 4,
        O::ListPush => 5,
        O::ListPop => 6,
        O::ListExtend => 7,
        O::ListInsert => 8,
        O::ListRemove => 9,
        O::ListReverse => 10,
        O::ListSort => 11,
        O::SliceGet => 12,
        O::SliceSet => 13,
        O::SetItem => 14,
        O::DelItem => 15,
        O::DictKeys => 16,
        O::DictValues => 17,
        O::DictItems => 18,
        O::DictGetDefault => 19,
        O::DictPop => 20,
        O::DictUpdate => 21,
        O::SetAdd => 22,
        O::SetDiscard => 23,
        O::SetUnion => 24,
        O::SetInter => 25,
        O::SetDiff => 26,
        O::ObjClassId => 27,
        O::ObjGetAttr => 28,
        O::ObjSetAttr => 29,
        O::ObjHasAttr => 30,
        O::ObjDelAttr => 31,
        O::ObjAttrsDict => 32,
        O::CallDyn => 33,
    }
}

// ============================================================================
// Interface deep-equality generator (Phase 1 M3-d)
// ============================================================================

/// Self-contained recursive generator of `__eq_<N>(ptr, ptr) -> i1` bodies that
/// mirror `vm_values_equal` byte-for-byte. Unlike the function-body codegen, this
/// emits into a standalone buffer with its own virtual-register counter so it can
/// be called from module-level `emit_itables` (no value stack). Nested aggregate /
/// interface types are queued into `nested` for the caller to emit on demand.
struct EqGen<'a> {
    table: &'a TypeTable,
    ctr: usize,
    buf: String,
}

impl<'a> EqGen<'a> {
    fn new(table: &'a TypeTable) -> Self {
        Self {
            table,
            ctr: 0,
            buf: String::new(),
        }
    }

    fn v(&mut self) -> String {
        let n = self.ctr;
        self.ctr += 1;
        format!("%e{n}")
    }

    fn line(&mut self, text: impl AsRef<str>) {
        let _ = writeln!(self.buf, "  {}", text.as_ref());
    }

    fn kind(&self, ty: TypeId) -> DiagnosticResult<&'a TypeKind> {
        self.table
            .get(self.table.unwrap_named(ty))
            .ok_or_else(|| native_codegen_error("E-IR-TYPE-ID", "type id out of bounds", ""))
    }

    fn size_of(&self, ty: TypeId) -> u64 {
        self.table.size_of(ty).unwrap_or(1)
    }

    fn align_of(&self, ty: TypeId) -> u64 {
        self.table.align_of(ty).unwrap_or(1)
    }

    /// Emits the full function body (`entry:` … `ret i1`) comparing `*a` vs `*b`.
    fn gen_root(&mut self, ty: TypeId) -> DiagnosticResult<String> {
        self.line("entry:");
        let r = self.gen_eq(ty, "%a", "%b")?;
        self.line(format!("ret i1 {r}"));
        Ok(std::mem::take(&mut self.buf))
    }
}

// --- int_bits ---
impl<'a> EqGen<'a> {
    fn int_bits(&self, ty: TypeId) -> DiagnosticResult<(u8, bool)> {
        match self.kind(ty)? {
            TypeKind::Int { width, signed } => Ok((width.bits(), *signed)),
            TypeKind::Bool => Ok((1, false)),
            TypeKind::Enum { underlying, .. } => self.int_bits(*underlying),
            _ => Err(native_codegen_error(
                "E-IR-TYPE",
                "expected integer type",
                "",
            )),
        }
    }

    /// Byte-wise equality of `len` bytes at `*ap` vs `*bp` (offset 0).
    fn gen_bytes_eq(&mut self, ap: &str, bp: &str, len: u64) -> DiagnosticResult<String> {
        self.gen_bytes_eq_offset(ap, bp, 0, len)
    }

    /// Byte-wise equality of `len` bytes starting at byte `base_off`.
    fn gen_bytes_eq_offset(
        &mut self,
        ap: &str,
        bp: &str,
        base_off: u64,
        len: u64,
    ) -> DiagnosticResult<String> {
        let mut acc: Option<String> = None;
        for i in 0..len {
            let off = base_off + i;
            let eap = self.v();
            self.line(format!("{eap} = getelementptr i8, ptr {ap}, i64 {off}"));
            let ebp = self.v();
            self.line(format!("{ebp} = getelementptr i8, ptr {bp}, i64 {off}"));
            let x = self.v();
            self.line(format!("{x} = load i8, ptr {eap}, align 1"));
            let y = self.v();
            self.line(format!("{y} = load i8, ptr {ebp}, align 1"));
            let e = self.v();
            self.line(format!("{e} = icmp eq i8 {x}, {y}"));
            acc = Some(match acc {
                None => e,
                Some(prev) => {
                    let r = self.v();
                    self.line(format!("{r} = and i1 {prev}, {e}"));
                    r
                }
            });
        }
        match acc {
            Some(r) => Ok(r),
            None => {
                let r = self.v();
                self.line(format!("{r} = icmp eq i1 1, 1"));
                Ok(r)
            }
        }
    }
}

fn target_triple_and_datalayout() -> (String, String) {
    let host_triple = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("linux", "x86_64") => Some("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-gnu"),
        _ => None,
    };
    if let Some(profile) = host_triple.and_then(utiny_abi::abi_codegen_profile) {
        (profile.triple.to_owned(), profile.datalayout.to_owned())
    } else {
        ("unknown-unknown-unknown".to_owned(), "e".to_owned())
    }
}

fn llvm_name(name: &str) -> String {
    let bare = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$' | '-'))
        && !name.chars().next().is_some_and(|c| c.is_ascii_digit());
    if bare {
        format!("@{name}")
    } else {
        format!("@\"{}\"", name.replace('\\', "\\\\").replace('"', "\\22"))
    }
}

fn escape_llvm_string(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        match b {
            0x20..=0x21 | 0x23..=0x5b | 0x5d..=0x7e => out.push(b as char),
            b'"' | b'\\' => out.push_str(&format!("\\{b:02X}")),
            _ => out.push_str(&format!("\\{b:02X}")),
        }
    }
    out
}

fn escape_comment(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

fn span_of_inst(inst: &InstructionV2) -> Option<&utiny_base::diagnostic::SourceSpan> {
    match inst {
        InstructionV2::IndexArrayAt { source, .. }
        | InstructionV2::SetArrayElemAt { source, .. }
        | InstructionV2::ReadUnionFieldAt { source, .. }
        | InstructionV2::WriteUnionFieldAt { source, .. }
        | InstructionV2::StackAllocAt { source, .. }
        | InstructionV2::HeapAllocAt { source, .. }
        | InstructionV2::HeapFreeAt { source, .. }
        | InstructionV2::LoadPtrAt { source, .. }
        | InstructionV2::StorePtrAt { source, .. }
        | InstructionV2::PtrAddAt { source, .. }
        | InstructionV2::PtrDiffAt { source, .. }
        | InstructionV2::SliceMakeAt { source, .. }
        | InstructionV2::SliceSubAt { source, .. }
        | InstructionV2::SliceGetAt { source, .. }
        | InstructionV2::SliceSetAt { source, .. }
        | InstructionV2::SliceAppendAt { source, .. }
        | InstructionV2::SliceCopyAt { source, .. }
        | InstructionV2::StringIndexAt { source }
        | InstructionV2::StringSliceAt { source }
        | InstructionV2::StringConcatAt { source }
        | InstructionV2::IntOpAt { source, .. }
        | InstructionV2::FloatOpAt { source, .. }
        | InstructionV2::ComplexOpAt { source, .. }
        | InstructionV2::CompareAt { source, .. }
        | InstructionV2::CastAt { source, .. }
        | InstructionV2::CallIndirectAt { source, .. }
        | InstructionV2::BuiltinAt { source, .. } => Some(source),
        _ => None,
    }
}

// --- load_struct_field_bytes ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- struct byte ops

    fn load_struct_field_bytes(
        &mut self,
        _struct_ty: TypeId,
        slot: &str,
        f: &utiny_ir::v2::types::StructFieldDef,
    ) -> DiagnosticResult<String> {
        if let Some(bf) = &f.bitfield {
            let unit_bits = u32::from(bf.storage_unit_bytes) * 8;
            let unit_ty = format!("i{unit_bits}");
            let g = self.gep_byte_offset(slot, bf.storage_unit_offset);
            let raw = self.v();
            self.line(format!("{raw} = load {unit_ty}, ptr {g}, align 1"));
            let shifted = self.v();
            self.line(format!(
                "{shifted} = lshr {unit_ty} {raw}, {}",
                bf.bit_offset
            ));
            let mask = if bf.bit_width >= unit_bits {
                -1i64 as u64
            } else {
                (1u64 << bf.bit_width) - 1
            };
            let masked = self.v();
            self.line(format!("{masked} = and {unit_ty} {shifted}, {mask}"));
            let f_llvm = self.llvm_ty(f.ty)?;
            let (fbits, fsigned) = self.ctx.int_bits_signed(f.ty)?;
            let _ = fbits;
            let r = self.v();
            if bf.signed && fsigned {
                // sign-extend from bit_width
                let shift_left = 64 - bf.bit_width;
                let wide = self.v();
                self.line(format!("{wide} = zext {unit_ty} {masked} to i64"));
                let sl = self.v();
                self.line(format!("{sl} = shl i64 {wide}, {shift_left}"));
                let sr = self.v();
                self.line(format!("{sr} = ashr i64 {sl}, {shift_left}"));
                self.line(format!("{r} = trunc i64 {sr} to {f_llvm}"));
                Ok(r)
            } else if unit_ty == f_llvm {
                Ok(masked)
            } else {
                self.line(format!("{r} = zext {unit_ty} {masked} to {f_llvm}"));
                Ok(r)
            }
        } else {
            let g = self.gep_byte_offset(slot, f.byte_offset);
            let f_llvm = self.llvm_ty(f.ty)?;
            let align = self.ctx.align_of(f.ty);
            let r = self.v();
            self.line(format!("{r} = load {f_llvm}, ptr {g}, align {align}"));
            Ok(r)
        }
    }

    fn store_struct_field_bytes(
        &mut self,
        _struct_ty: TypeId,
        slot: &str,
        f: &utiny_ir::v2::types::StructFieldDef,
        vty: TypeId,
        val: &str,
    ) -> DiagnosticResult<()> {
        if let Some(bf) = &f.bitfield {
            let unit_bits = u32::from(bf.storage_unit_bytes) * 8;
            let unit_ty = format!("i{unit_bits}");
            let g = self.gep_byte_offset(slot, bf.storage_unit_offset);
            let f_llvm = self.llvm_ty(vty)?;
            let z = if f_llvm == unit_ty {
                val.to_owned()
            } else {
                let z = self.v();
                self.line(format!("{z} = zext {f_llvm} {val} to {unit_ty}"));
                z
            };
            let mask_val = if bf.bit_width >= 64 {
                -1i64 as u64
            } else {
                (1u64 << bf.bit_width) - 1
            };
            let m = self.v();
            self.line(format!("{m} = and {unit_ty} {z}, {mask_val}"));
            let shl = self.v();
            self.line(format!("{shl} = shl {unit_ty} {m}, {}", bf.bit_offset));
            let keep_mask = !(mask_val << bf.bit_offset);
            let old = self.v();
            self.line(format!("{old} = load {unit_ty}, ptr {g}, align 1"));
            let cleared = self.v();
            self.line(format!("{cleared} = and {unit_ty} {old}, {keep_mask}"));
            let merged = self.v();
            self.line(format!("{merged} = or {unit_ty} {cleared}, {shl}"));
            self.line(format!("store {unit_ty} {merged}, ptr {g}, align 1"));
        } else {
            let g = self.gep_byte_offset(slot, f.byte_offset);
            let f_llvm = self.llvm_ty(f.ty)?;
            let align = self.ctx.align_of(f.ty);
            self.line(format!("store {f_llvm} {val}, ptr {g}, align {align}"));
        }
        Ok(())
    }

    // ------------------------------------------------------------- defer frame

    fn emit_defer_frame_setup(&mut self, recover_block: usize) -> DiagnosticResult<()> {
        self.rt_str_fn("utiny_frame_push", "ptr", &["ptr"]);
        self.em.decl("declare i32 @setjmp(ptr) returns_twice");
        let jb = self.v();
        self.line(format!("{jb} = alloca [1024 x i8], align 16"));
        let f = self.v();
        self.line(format!("{f} = call ptr @utiny_frame_push(ptr {jb})"));
        let c = self.v();
        self.line(format!("{c} = call i32 @setjmp(ptr {jb}) returns_twice"));
        let isrec = self.v();
        self.line(format!("{isrec} = icmp eq i32 {c}, 1"));
        self.line(format!(
            "br i1 {isrec}, label %defer_recover, label %defer_body"
        ));
        let _ = writeln!(self.out, "defer_recover:");
        self.line(format!("br label %bb{recover_block}"));
        let _ = writeln!(self.out, "defer_body:");
        let _ = f;
        Ok(())
    }

    // ------------------------------------------------------------- terminators

    fn emit_terminator(&mut self, term: &TerminatorV2) -> DiagnosticResult<()> {
        match term {
            TerminatorV2::Return { count } => {
                // RAII frame drain (VM: `Return` drains ALL remaining cleanups of the frame)
                if self.needs_cleanup_frame {
                    if let Some(slot) = self.cleanup_marker_slot.clone() {
                        self.rt_str_fn("utiny_cleanup_frame_exit", "void", &["ptr"]);
                        let m = self.v();
                        self.line(format!("{m} = load ptr, ptr {slot}, align 8"));
                        self.line(format!("call void @utiny_cleanup_frame_exit(ptr {m})"));
                    }
                }
                // frame chain hygiene for functions with a registered defer frame
                if self.has_defer_frame {
                    self.rt_str_fn("utiny_frame_pop", "void", &[]);
                    self.line("call void @utiny_frame_pop()");
                }
                if *count == 0 {
                    self.line("ret void");
                    return Ok(());
                }
                let mut vals = Vec::with_capacity(*count);
                for _ in 0..*count {
                    vals.push(self.pop()?);
                }
                vals.reverse();
                if *count == 1 {
                    let (ty, v) = &vals[0];
                    let lt = self.ctx.ty(*ty)?;
                    self.line(format!("ret {lt} {v}"));
                } else {
                    let results: Vec<TypeId> = vals.iter().map(|(t, _)| *t).collect();
                    let ret = self.ctx.ret_ty(&results)?;
                    let mut cur = "undef".to_owned();
                    for (i, (ty, v)) in vals.iter().enumerate() {
                        let lt = self.ctx.ty(*ty)?;
                        let n = self.v();
                        self.line(format!("{n} = insertvalue {ret} {cur}, {lt} {v}, {i}"));
                        cur = n;
                    }
                    self.line(format!("ret {ret} {cur}"));
                }
            }
            TerminatorV2::Jump { target } => {
                self.line(format!("br label %bb{target}"));
            }
            TerminatorV2::Branch { if_true, if_false } => {
                let (_, cond) = self.pop()?;
                self.line(format!(
                    "br i1 {cond}, label %bb{if_true}, label %bb{if_false}"
                ));
            }
        }
        Ok(())
    }
}

// ============================================================================
// Utilities
// ============================================================================

fn collect_local_tys(f: &FunctionIrV2, table: &TypeTable) -> DiagnosticResult<Vec<Option<TypeId>>> {
    let mut locals: Vec<Option<TypeId>> = f.params.iter().map(|&p| Some(p)).collect();
    for inst in f.blocks.iter().flat_map(|b| &b.instructions) {
        if let InstructionV2::Local(slot, ty) = *inst {
            if slot >= locals.len() {
                locals.resize(slot + 1, None);
            }
            locals[slot] = Some(ty);
        }
    }
    let _ = table;
    Ok(locals)
}

fn mask_bits(bits: u64, width: u8) -> u64 {
    if width >= 64 {
        bits
    } else {
        bits & ((1u64 << width) - 1)
    }
}

fn sign_bit_value(width: u8) -> i128 {
    match width {
        8 => i128::from(i8::MIN),
        16 => i128::from(i16::MIN),
        32 => i128::from(i32::MIN),
        _ => i128::from(i64::MIN),
    }
}

fn float_hex_const(width: FloatWidth, bits: u64) -> String {
    match width {
        // LLVM hexadecimal float constants for `float` use the 16-digit DOUBLE
        // bit pattern (the value must be exactly representable as f32; f32->f64
        // widening is exact for every IEEE-754 single, including qNaN payloads).
        FloatWidth::F32 => {
            let v64 = f64::from(f32::from_bits(bits as u32));
            format!("0x{:016X}", v64.to_bits())
        }
        FloatWidth::F64 => format!("0x{bits:016X}"),
    }
}

fn float_int_bounds(from_width: FloatWidth, tbits: u8, tsigned: bool) -> (String, String) {
    // Valid C11 float->int range: min (exclusive lower guard) and max+1 (exclusive).
    // Constants must be exactly representable in the SOURCE float width:
    // - f64 (53-bit mantissa): tight decimal bounds are exact;
    // - f32 (24-bit mantissa): only power-of-two bounds are exactly representable,
    //   and they coincide with the exact safe range at f32 granularity.
    let tight = matches!(from_width, FloatWidth::F64);
    let min = if tsigned {
        if tight {
            match tbits {
                8 => "-129.0".to_owned(),
                16 => "-32769.0".to_owned(),
                32 => "-2147483649.0".to_owned(),
                _ => "-9223372036854775809.0".to_owned(),
            }
        } else {
            match tbits {
                8 => "-128.0".to_owned(),
                16 => "-32768.0".to_owned(),
                32 => "-2147483648.0".to_owned(),
                _ => "-9223372036854775808.0".to_owned(),
            }
        }
    } else {
        "-1.0".to_owned()
    };
    let max_plus_1 = if tsigned {
        match tbits {
            8 => "128.0".to_owned(),
            16 => "32768.0".to_owned(),
            32 => "2147483648.0".to_owned(),
            _ => "9223372036854775808.0".to_owned(),
        }
    } else {
        match tbits {
            8 => "256.0".to_owned(),
            16 => "65536.0".to_owned(),
            32 => "4294967296.0".to_owned(),
            _ => "18446744073709551616.0".to_owned(),
        }
    };
    (min, max_plus_1)
}

// --- rt_str_fn ---
impl<'e, 'a> FuncCodegen<'e, 'a> {
    fn rt_str_fn(&mut self, name: &'static str, ret: &str, params: &[&str]) {
        self.em.rt(name);
        self.em
            .decl(format!("declare {} @{}({})", ret, name, params.join(", ")));
    }

    // ------------------------------------------------------------- calls

    fn emit_call_direct(&mut self, idx: usize) -> DiagnosticResult<()> {
        let callee = &self.ir.functions[idx];
        let results = callee.results.clone();
        let mut args = Vec::with_capacity(callee.params.len());
        for _ in &callee.params {
            args.push(self.pop()?);
        }
        args.reverse();
        let ret = self.ctx.ret_ty(&results)?;
        let ret_decl = ret_decl(self.em.table, &results, &ret);
        let name = self.fn_ref_name(idx);
        let arg_text = args
            .iter()
            .map(|(t, v)| {
                let lt = self.ctx.ty(*t);
                lt.map(|lt| format!("{} {v}", typed(self.em.table, *t, &lt)))
            })
            .collect::<DiagnosticResult<Vec<_>>>()?
            .join(", ");
        self.push_call_result(&ret, &results, |rcvr| {
            if results.is_empty() {
                format!("call void {name}({arg_text})")
            } else {
                let r = rcvr;
                format!("{r} = call {ret_decl} {name}({arg_text})")
            }
        })
    }

    fn push_call_result(
        &mut self,
        ret: &str,
        results: &[TypeId],
        emit: impl FnOnce(String) -> String,
    ) -> DiagnosticResult<()> {
        if results.is_empty() {
            self.line(emit(String::new()));
            return Ok(());
        }
        let r = self.v();
        self.line(emit(r.clone()));
        if results.len() == 1 {
            self.push(results[0], r);
        } else {
            for (i, &rt) in results.iter().enumerate() {
                let _lt = self.ctx.ty(rt)?;
                let e = self.v();
                self.line(format!("{e} = extractvalue {ret} {r}, {i}"));
                self.push(rt, e);
            }
        }
        Ok(())
    }

    fn emit_call_indirect(
        &mut self,
        func_ty: TypeId,
        _source: &utiny_base::diagnostic::SourceSpan,
    ) -> DiagnosticResult<()> {
        let (params, results, is_closure) =
            match self.em.table.get(self.em.table.unwrap_named(func_ty)) {
                Some(TypeKind::Func {
                    params,
                    results,
                    is_closure,
                }) => (params.clone(), results.clone(), *is_closure),
                _ => unreachable!(),
            };
        let mut args = Vec::with_capacity(params.len());
        for _ in &params {
            args.push(self.pop()?);
        }
        args.reverse();
        let (_, fval) = self.pop()?;
        let ret = self.ctx.ret_ty(&results)?;
        let ret_decl = ret_decl(self.em.table, &results, &ret);
        if is_closure {
            let fnp = self.v();
            self.line(format!("{fnp} = extractvalue {{ptr, ptr}} {fval}, 0"));
            let env = self.v();
            self.line(format!("{env} = extractvalue {{ptr, ptr}} {fval}, 1"));
            if self.em.opts.safety_checks {
                let ok = self.v();
                self.line(format!("{ok} = icmp ne ptr {fnp}, null"));
                self.guard(ok, "utiny_rt_trap_null_call");
            }
            let mut sig_params = vec!["ptr".to_owned()];
            let mut arg_text = vec![format!("ptr {env}")];
            for (t, v) in &args {
                let lt = self.ctx.ty(*t)?;
                let typed = typed(self.em.table, *t, &lt);
                sig_params.push(typed.clone());
                arg_text.push(format!("{typed} {v}"));
            }
            let fnty = format!("{ret} ({})", sig_params.join(", "));
            self.push_call_result(&ret, &results, |rcvr| {
                if results.is_empty() {
                    format!("call void {fnp}({})", arg_text.join(", "))
                } else {
                    format!("{rcvr} = call {ret_decl} {fnp}({})", arg_text.join(", "))
                }
            })?;
            let _ = fnty;
        } else {
            if self.em.opts.safety_checks {
                let fptr = if fval == "0" { "null" } else { &fval };
                let ok = self.v();
                self.line(format!("{ok} = icmp ne ptr {fptr}, null"));
                self.guard(ok, "utiny_rt_trap_null_call");
            }
            let mut arg_text = Vec::with_capacity(args.len());
            for (t, v) in &args {
                let lt = self.ctx.ty(*t)?;
                arg_text.push(format!("{} {v}", typed(self.em.table, *t, &lt)));
            }
            self.push_call_result(&ret, &results, |rcvr| {
                if results.is_empty() {
                    format!("call void {fval}({})", arg_text.join(", "))
                } else {
                    format!("{rcvr} = call {ret_decl} {fval}({})", arg_text.join(", "))
                }
            })?;
        }
        Ok(())
    }
}

// --- string_globals ---
// String-literal globals: interned on first use and emitted once as
// private, unnamed-address byte arrays.

impl<'a> Emitter<'a> {
    fn emit_string_globals(&mut self, out: &mut String) {
        self.flush_decls(out);
        let strings = std::mem::take(&mut self.strings);
        let had_strings = !strings.is_empty();
        for (bytes, id) in strings {
            let escaped = escape_llvm_string(&bytes);
            let _ = writeln!(
                out,
                "@\"str{id}\" = private unnamed_addr constant [{} x i8] c\"{escaped}\", align 1",
                bytes.len()
            );
        }
        if had_strings {
            let _ = writeln!(out);
        }
    }

    fn intern_string(&mut self, bytes: &[u8]) -> usize {
        if let Some(id) = self.strings.get(bytes) {
            return *id;
        }
        let id = self.strings.len();
        self.strings.insert(bytes.to_vec(), id);
        id
    }

    /// R2-01 rework: interns one module-level mutable global cell. First
    /// reference renders the zero-initialized definition; the returned symbol
    /// is what every referencing function must use, so cross-function writes
    /// observe one storage object.
    fn intern_global_cell(&mut self, name: &str, elem_llvm: &str, align: u64) -> String {
        let escaped = name.replace('\\', "\\\\").replace('"', "\\22");
        let sym = format!("@\"utiny.g.{escaped}\"");
        let line = format!("{sym} = global {elem_llvm} zeroinitializer, align {align}");
        self.global_cells.entry(name.to_string()).or_insert(line);
        sym
    }

    fn emit_global_cells(&mut self, out: &mut String) {
        let cells = std::mem::take(&mut self.global_cells);
        let had_cells = !cells.is_empty();
        for def_line in cells.values() {
            let _ = writeln!(out, "{def_line}");
        }
        if had_cells {
            let _ = writeln!(out);
        }
    }
}
