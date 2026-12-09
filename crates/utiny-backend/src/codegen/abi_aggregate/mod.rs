//! ABI-CC-03/04/05: aggregate arguments and results at the native boundary.
//!
//! clang 21.0.0 returns an aggregate larger than 16 bytes through a hidden
//! sret pointer and passes such an aggregate input as a pointer: SysV marks
//! the pointer byval, AAPCS64 passes a bare pointer. A register-sized
//! integer-class aggregate is coerced into its measured register classes
//! instead of crossing as an LLVM aggregate: AAPCS64 passes i64 for arguments
//! and i8/i16/i24/i32/i64 or [2 x i64] for results; SysV splits the shape by
//! eightbyte. Floating-point aggregates (HFA/SSE) have no implemented
//! coercion and are refused on the native targets. clang wasm32 (measured
//! 2026-12-09) coerces a single-field struct whose field fills exactly one
//! scalar slot into that scalar (i8/i16/i32/i64, float/double for lone
//! float/double fields); every other aggregate crosses through memory: the
//! result through a hidden sret pointer (align 4) and inputs through a
//! byval pointer (align 4). The measurements live in
//! docs/acceptance/evidence/abi-clang-baseline-2026-12-07.md and
//! SPEC-ABI-001 section 5.

use utiny_core::abi::CcId;

use super::*;

mod register_class;

use register_class::{arg_chunks, cc_id, register_aggregate, ret_chunk};

/// ABI-CC-03: the measured by-value register limit on both supported targets.
pub(super) const BY_VALUE_LIMIT: u64 = 16;

/// The single aggregate result that the C ABI returns through a hidden
/// pointer, if the signature has one.
pub(super) fn sret_result(table: &TypeTable, results: &[TypeId]) -> Option<TypeId> {
    match results {
        [only] if is_large_aggregate(table, *only) => Some(*only),
        _ => None,
    }
}

/// The measured baseline passes a large aggregate input as a pointer on both
/// targets; SysV marks it byval, AAPCS64 keeps the bare pointer.
pub(super) fn large_param(table: &TypeTable, ty: TypeId) -> bool {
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
pub(super) struct Chunk {
    pub(super) offset: u64,
    pub(super) llvm: String,
}

/// How one extern parameter crosses the boundary.
pub(super) enum ArgAbi {
    /// First-class LLVM value (scalars, pointers, String and friends).
    Plain,
    /// A slot is allocated and its address passed (aggregates over 16 bytes).
    Pointer { byval: bool, align: u64 },
    /// The aggregate is loaded piece by piece into the natural register classes.
    Split(Vec<Chunk>),
}

/// How the extern result comes back.
pub(super) enum RetAbi {
    /// A first-class LLVM value.
    Plain,
    /// A coerced register-class value that must be reassembled into an aggregate.
    Coerced { llvm: String },
}

/// The ABI-lowered spelling of an extern signature, shared by the declare
/// line and the call site so both sides always agree.
pub(super) struct ExternSig {
    /// The result carried through the hidden pointer, when the signature is sret.
    pub(super) sret: Option<TypeId>,
    /// Lowered LLVM type of the sret storage (empty when not sret).
    pub(super) sret_llvm: String,
    /// Alignment carried in the sret parameter attribute (8 for the native
    /// targets, the aggregate alignment for wasm32).
    pub(super) sret_align: u64,
    /// Declared return spelling: void for sret, otherwise the ABI-lowered type.
    pub(super) ret: String,
    /// How the call site obtains the result.
    pub(super) ret_abi: RetAbi,
    /// Declared parameter spellings, the hidden sret parameter first.
    pub(super) params: Vec<String>,
    /// Per-parameter crossing rule, in declaration order.
    pub(super) args: Vec<ArgAbi>,
}

pub(super) fn extern_sig(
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
                declared.push(abi_cc::typed(table, param, &lowered));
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
                            (abi_cc::ret_decl(table, results, &lowered), RetAbi::Plain)
                        }
                    }
                }
            }
            _ => {
                let lowered = lower.ret_ty(results)?;
                (abi_cc::ret_decl(table, results, &lowered), RetAbi::Plain)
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
