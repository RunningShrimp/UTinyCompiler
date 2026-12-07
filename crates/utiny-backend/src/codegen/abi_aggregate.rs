//! ABI-CC-03/04/05: aggregate arguments and results at the native boundary.
//!
//! clang 21.0.0 on both supported targets returns an aggregate larger than
//! 16 bytes through a hidden sret pointer and passes such an aggregate input
//! as a pointer: SysV marks the pointer byval, AAPCS64 passes a bare
//! pointer. Register-sized shapes stay first-class LLVM aggregates. The
//! measurements live in docs/acceptance/evidence/abi-clang-baseline-2026-12-07.md
//! and SPEC-ABI-001 section 5.

use super::*;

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
    let resolved = table.unwrap_named(ty);
    let aggregate = matches!(
        table.get(resolved),
        Some(TypeKind::Struct { .. } | TypeKind::Union { .. } | TypeKind::Array { .. })
    );
    aggregate
        && table
            .size_of(resolved)
            .is_some_and(|size| size > BY_VALUE_LIMIT)
}

/// The ABI-lowered spelling of an extern signature, shared by the declare
/// line and the call site so both sides always agree.
pub(super) struct ExternSig {
    /// The result carried through the hidden pointer, when the signature is sret.
    pub(super) sret: Option<TypeId>,
    /// Lowered LLVM type of the sret storage (empty when not sret).
    pub(super) sret_llvm: String,
    /// Declared return spelling: void for sret, otherwise the attributed type.
    pub(super) ret: String,
    /// Declared parameter spellings, the hidden sret parameter first.
    pub(super) params: Vec<String>,
    /// Per-parameter: true when the caller allocates a slot and passes a pointer.
    pub(super) pointer: Vec<bool>,
    /// True when pointer parameters carry the SysV byval attribute.
    pub(super) byval_attr: bool,
}

pub(super) fn extern_sig(
    table: &TypeTable,
    triple: &str,
    params: &[TypeId],
    results: &[TypeId],
) -> DiagnosticResult<ExternSig> {
    let mut lower = TyLower::new(table);
    let byval_attr = triple.starts_with("x86_64");
    let sret = sret_result(table, results);
    let mut declared = Vec::with_capacity(params.len() + 1);
    let mut sret_llvm = String::new();
    if let Some(ty) = sret {
        sret_llvm = lower.ty(ty)?;
        declared.push(format!("ptr sret({sret_llvm}) align 8"));
    }
    let mut pointer = Vec::with_capacity(params.len());
    for &param in params {
        let lowered = lower.ty(param)?;
        let is_pointer = large_param(table, param);
        if is_pointer {
            if byval_attr {
                declared.push(format!("ptr byval({lowered}) align 8"));
            } else {
                declared.push("ptr".to_owned());
            }
        } else {
            declared.push(abi_cc::typed(table, param, &lowered));
        }
        pointer.push(is_pointer);
    }
    let ret = match sret {
        Some(_) => "void".to_owned(),
        None => {
            let lowered = lower.ret_ty(results)?;
            abi_cc::ret_decl(table, results, &lowered)
        }
    };
    Ok(ExternSig {
        sret,
        sret_llvm,
        ret,
        params: declared,
        pointer,
        byval_attr,
    })
}
