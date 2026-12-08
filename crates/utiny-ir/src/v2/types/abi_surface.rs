//! Statically decidable ABI type-face predicates for the utiny.abi.v1 boundary.
//!
//! The same predicates guard both directions of the boundary: the linker
//! checker (v2/linker/abi_boundary.rs) applies them to native extern imports,
//! and the module verifier applies them to public exports before header,
//! manifest or codegen work starts.
//!
//! The scans are deliberately conservative: they follow pointers, array
//! elements, aggregate fields, nominal aliases and tagged payloads. A pointer
//! to a handle is still a saved handle for handle_escape, because native code
//! could store it. The slice and tagged-enum scans stop at a pointer, which is
//! an opaque address at the boundary.

use std::collections::BTreeSet;

use super::{TypeId, TypeKind, TypeTable};

impl TypeTable {
    /// ABI-BOUND-10: Map, Chan, Interface, closure, DynValue, Rc and RefCell
    /// are runtime-owned handles and never cross the native boundary.
    pub(crate) fn handle_escape(&self, ty: TypeId) -> bool {
        self.handle_escape_inner(ty, &mut BTreeSet::new())
    }

    /// SLICE-02: a by-value slice would hand the 24-byte utiny_slice layout
    /// to native code, where the boundary representation is 16 bytes.
    pub(crate) fn slice_by_value(&self, ty: TypeId) -> bool {
        self.slice_by_value_inner(ty, &mut BTreeSet::new())
    }

    /// ABI-LAYOUT-07: a tagged enum must cross the boundary behind a pointer.
    pub(crate) fn tagged_by_value(&self, ty: TypeId) -> bool {
        self.tagged_by_value_inner(ty, &mut BTreeSet::new())
    }

    fn handle_escape_inner(&self, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> bool {
        if !visited.insert(ty) {
            return false;
        }
        match self.get(ty) {
            Some(
                TypeKind::Map { .. }
                | TypeKind::Chan { .. }
                | TypeKind::Interface { .. }
                | TypeKind::DynValue
                | TypeKind::Rc { .. }
                | TypeKind::RefCell { .. },
            ) => true,
            Some(TypeKind::Func { is_closure, .. }) => *is_closure,
            Some(TypeKind::Pointer { target, .. }) => self.handle_escape_inner(*target, visited),
            Some(TypeKind::Array { elem, .. }) => self.handle_escape_inner(*elem, visited),
            Some(TypeKind::Struct { fields, .. }) => fields
                .iter()
                .any(|field| self.handle_escape_inner(field.ty, visited)),
            Some(TypeKind::Union { fields, .. }) => fields
                .iter()
                .any(|field| self.handle_escape_inner(field.ty, visited)),
            Some(TypeKind::Named { underlying, .. }) => {
                self.handle_escape_inner(*underlying, visited)
            }
            Some(TypeKind::TaggedEnum { variants, .. }) => variants.iter().any(|variant| {
                variant
                    .payload
                    .iter()
                    .any(|&payload| self.handle_escape_inner(payload, visited))
            }),
            _ => false,
        }
    }

    fn slice_by_value_inner(&self, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> bool {
        if !visited.insert(ty) {
            return false;
        }
        match self.get(ty) {
            Some(TypeKind::Slice { .. }) => true,
            Some(TypeKind::Pointer { .. }) => false,
            Some(TypeKind::Array { elem, .. }) => self.slice_by_value_inner(*elem, visited),
            Some(TypeKind::Struct { fields, .. }) => fields
                .iter()
                .any(|field| self.slice_by_value_inner(field.ty, visited)),
            Some(TypeKind::Union { fields, .. }) => fields
                .iter()
                .any(|field| self.slice_by_value_inner(field.ty, visited)),
            Some(TypeKind::Named { underlying, .. }) => {
                self.slice_by_value_inner(*underlying, visited)
            }
            Some(TypeKind::TaggedEnum { variants, .. }) => variants.iter().any(|variant| {
                variant
                    .payload
                    .iter()
                    .any(|&payload| self.slice_by_value_inner(payload, visited))
            }),
            _ => false,
        }
    }

    fn tagged_by_value_inner(&self, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> bool {
        if !visited.insert(ty) {
            return false;
        }
        match self.get(ty) {
            Some(TypeKind::TaggedEnum { .. }) => true,
            Some(TypeKind::Pointer { .. }) => false,
            Some(TypeKind::Array { elem, .. }) => self.tagged_by_value_inner(*elem, visited),
            Some(TypeKind::Struct { fields, .. }) => fields
                .iter()
                .any(|field| self.tagged_by_value_inner(field.ty, visited)),
            Some(TypeKind::Union { fields, .. }) => fields
                .iter()
                .any(|field| self.tagged_by_value_inner(field.ty, visited)),
            Some(TypeKind::Named { underlying, .. }) => {
                self.tagged_by_value_inner(*underlying, visited)
            }
            _ => false,
        }
    }
}
