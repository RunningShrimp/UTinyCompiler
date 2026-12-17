//! LLVM type lowering (N-01c refactor, 2026-12-18, moved out of
//! `emit_result.rs`): the shared `TypeId` → LLVM type-text mapper used by the
//! module emitters and the function bodies, plus the closure-shape plan the
//! whole-program emitter computes once.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};

use super::*;

// ============================================================================
// Type lowering
// ============================================================================

pub(super) struct TyLower<'a> {
    pub(super) table: &'a TypeTable,
    pub(super) cache: BTreeMap<TypeId, String>,
}

impl<'a> TyLower<'a> {
    pub(super) fn new(table: &'a TypeTable) -> Self {
        Self {
            table,
            cache: BTreeMap::new(),
        }
    }

    pub(super) fn kind(&self, ty: TypeId) -> DiagnosticResult<&'a TypeKind> {
        self.table
            .get(self.table.unwrap_named(ty))
            .ok_or_else(|| native_codegen_error("E-IR-TYPE-ID", "type id out of bounds", ""))
    }

    pub(super) fn resolved(&self, ty: TypeId) -> TypeId {
        self.table.unwrap_named(ty)
    }

    pub(super) fn ty(&mut self, ty: TypeId) -> DiagnosticResult<String> {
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

    pub(super) fn ret_ty(&mut self, results: &[TypeId]) -> DiagnosticResult<String> {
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

    pub(super) fn int_bits_signed(&self, ty: TypeId) -> DiagnosticResult<(u8, bool)> {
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

    pub(super) fn size_of(&self, ty: TypeId) -> u64 {
        self.table.size_of(ty).unwrap_or(1)
    }

    pub(super) fn align_of(&self, ty: TypeId) -> u64 {
        self.table.align_of(ty).unwrap_or(1)
    }
}

// ============================================================================
// Closure analysis
// ============================================================================

#[derive(Default)]
pub(super) struct ClosurePlan {
    /// Functions whose declared `params[0]` IS the captured env pointer (Go closure literals).
    pub(super) expects_env: BTreeSet<usize>,
    /// Functions needing a `$clo` env-compatible trampoline (Go plain func values).
    pub(super) trampoline: BTreeSet<usize>,
}
