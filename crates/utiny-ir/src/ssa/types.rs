//! Orthogonal machine-level types and `TargetSpec`-driven layout for SSA IR v3.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use utiny_abi::TargetSpec;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::hash::blake3_digest;

use crate::ssa::arena::{Arena, TypeId};

/// Maximum nesting depth permitted during type validation and layout queries.
pub const MAX_SSA_TYPE_DEPTH: usize = 64;

/// IEEE-754 scalar floating-point widths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FloatKind {
    F32,
    F64,
}

/// Machine-level SSA type descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SsaType {
    Void,
    Int {
        bits: u16,
    },
    Float(FloatKind),
    /// Opaque pointer; width & alignment come strictly from `TargetSpec`.
    Ptr,
    Array {
        elem: TypeId,
        len: u64,
    },
    Struct {
        name: Option<String>,
        fields: Vec<TypeId>,
        packed: bool,
    },
    Func {
        params: Vec<TypeId>,
        ret: TypeId,
        variadic: bool,
    },
}

/// Interned arena of `SsaType` values with pre-populated primitive scalars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SsaTypeTable {
    types: Arena<SsaType>,
}

impl Default for SsaTypeTable {
    fn default() -> Self {
        Self::new()
    }
}

impl SsaTypeTable {
    pub const VOID: TypeId = TypeId(0);
    pub const I1: TypeId = TypeId(1);
    pub const I8: TypeId = TypeId(2);
    pub const I16: TypeId = TypeId(3);
    pub const I32: TypeId = TypeId(4);
    pub const I64: TypeId = TypeId(5);
    pub const F32: TypeId = TypeId(6);
    pub const F64: TypeId = TypeId(7);
    pub const PTR: TypeId = TypeId(8);

    pub fn new() -> Self {
        let mut types = Arena::new();
        let builtins = [
            SsaType::Void,
            SsaType::Int { bits: 1 },
            SsaType::Int { bits: 8 },
            SsaType::Int { bits: 16 },
            SsaType::Int { bits: 32 },
            SsaType::Int { bits: 64 },
            SsaType::Float(FloatKind::F32),
            SsaType::Float(FloatKind::F64),
            SsaType::Ptr,
        ];
        for (expected, ty) in builtins.into_iter().enumerate() {
            let got = types.alloc(ty);
            debug_assert_eq!(got as usize, expected);
        }
        Self { types }
    }

    /// Interns `ty`, deduplicating structurally equal types while keeping distinct
    /// named structs separate by `name`.
    pub fn intern(&mut self, ty: SsaType) -> TypeId {
        if let Some((id, _)) = self.types.iter().find(|(_, existing)| **existing == ty) {
            return TypeId(id);
        }
        TypeId(self.types.alloc(ty))
    }

    pub fn get(&self, id: TypeId) -> Option<&SsaType> {
        self.types.get(id.0)
    }

    pub fn len(&self) -> usize {
        self.types.len()
    }

    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (TypeId, &SsaType)> {
        self.types.iter().map(|(i, ty)| (TypeId(i), ty))
    }

    pub fn is_int(&self, id: TypeId) -> bool {
        matches!(self.get(id), Some(SsaType::Int { .. }))
    }

    pub fn is_float(&self, id: TypeId) -> bool {
        matches!(self.get(id), Some(SsaType::Float(_)))
    }

    pub fn is_ptr(&self, id: TypeId) -> bool {
        matches!(self.get(id), Some(SsaType::Ptr))
    }

    pub fn int_bits(&self, id: TypeId) -> Option<u16> {
        match self.get(id) {
            Some(SsaType::Int { bits }) => Some(*bits),
            _ => None,
        }
    }

    /// Validates all entries for well-formed widths, non-void elements, valid
    /// child indices, cycle freedom, and bounded nesting depth.
    pub fn validate(&self) -> Result<(), Box<Diagnostic>> {
        let len = self.types.len();
        for (raw_id, ty) in self.types.iter() {
            match ty {
                SsaType::Void | SsaType::Float(_) | SsaType::Ptr => {}
                SsaType::Int { bits } => {
                    if !matches!(*bits, 1..=128) {
                        return Err(Diagnostic::ir_invalid(
                            "E-SSA-TYPE-TABLE",
                            "ir_verify",
                            format!("type t{raw_id}: integer width {bits} outside 1..=128"),
                            "use an integer bit width between 1 and 128",
                        ));
                    }
                }
                SsaType::Array { elem, .. } => {
                    self.check_child_non_void(raw_id, *elem, len, "array element")?;
                }
                SsaType::Struct { fields, .. } => {
                    for (idx, field) in fields.iter().enumerate() {
                        self.check_child_non_void(
                            raw_id,
                            *field,
                            len,
                            &format!("struct field {idx}"),
                        )?;
                    }
                }
                SsaType::Func { params, ret, .. } => {
                    for (idx, param) in params.iter().enumerate() {
                        self.check_child_non_void(
                            raw_id,
                            *param,
                            len,
                            &format!("function parameter {idx}"),
                        )?;
                    }
                    if (ret.0 as usize) >= len {
                        return Err(Diagnostic::ir_invalid(
                            "E-SSA-TYPE-TABLE",
                            "ir_verify",
                            format!("type t{raw_id}: return type t{} out of bounds", ret.0),
                            "reference a valid TypeId inside SsaTypeTable",
                        ));
                    }
                }
            }
        }
        let mut visiting = BTreeSet::new();
        for (id, _) in self.iter() {
            self.check_acyclic(id, 0, &mut visiting)?;
        }
        Ok(())
    }

    fn check_child_non_void(
        &self,
        owner: u32,
        child: TypeId,
        len: usize,
        role: &str,
    ) -> Result<(), Box<Diagnostic>> {
        if (child.0 as usize) >= len {
            return Err(Diagnostic::ir_invalid(
                "E-SSA-TYPE-TABLE",
                "ir_verify",
                format!("type t{owner}: {role} type t{} out of bounds", child.0),
                "reference a valid TypeId inside SsaTypeTable",
            ));
        }
        if matches!(self.get(child), Some(SsaType::Void)) {
            return Err(Diagnostic::ir_invalid(
                "E-SSA-TYPE-TABLE",
                "ir_verify",
                format!("type t{owner}: {role} cannot have void type"),
                "use a sized non-void type",
            ));
        }
        Ok(())
    }

    fn check_acyclic(
        &self,
        id: TypeId,
        depth: usize,
        visiting: &mut BTreeSet<TypeId>,
    ) -> Result<(), Box<Diagnostic>> {
        if depth > MAX_SSA_TYPE_DEPTH {
            return Err(Diagnostic::ir_invalid(
                "E-SSA-TYPE-TABLE",
                "ir_verify",
                format!(
                    "type t{} exceeds max nesting depth {MAX_SSA_TYPE_DEPTH}",
                    id.0
                ),
                "break deep aggregate nesting via opaque pointers",
            ));
        }
        if !visiting.insert(id) {
            return Err(Diagnostic::ir_invalid(
                "E-SSA-TYPE-TABLE",
                "ir_verify",
                format!("recursive by-value cycle detected at type t{}", id.0),
                "break recursive struct/array cycles via Ptr",
            ));
        }
        if let Some(ty) = self.get(id) {
            match ty {
                SsaType::Array { elem, .. } => self.check_acyclic(*elem, depth + 1, visiting)?,
                SsaType::Struct { fields, .. } => {
                    for f in fields {
                        self.check_acyclic(*f, depth + 1, visiting)?;
                    }
                }
                SsaType::Void
                | SsaType::Int { .. }
                | SsaType::Float(_)
                | SsaType::Ptr
                | SsaType::Func { .. } => {}
            }
        }
        visiting.remove(&id);
        Ok(())
    }

    /// Byte size of `ty` for the explicit `target` specification.
    pub fn size_of(&self, target: &TargetSpec, ty: TypeId) -> Option<u64> {
        self.layout_at(target, ty, 0).map(|(size, _)| size)
    }

    /// Byte alignment of `ty` for the explicit `target` specification.
    pub fn align_of(&self, target: &TargetSpec, ty: TypeId) -> Option<u64> {
        self.layout_at(target, ty, 0).map(|(_, align)| align)
    }

    /// Byte offset of `field_idx` inside a `Struct` type for `target`.
    pub fn field_offset(&self, target: &TargetSpec, ty: TypeId, field_idx: usize) -> Option<u64> {
        let Some(SsaType::Struct { fields, packed, .. }) = self.get(ty) else {
            return None;
        };
        if field_idx >= fields.len() {
            return None;
        }
        let mut cur = 0_u64;
        for (idx, &field_ty) in fields.iter().enumerate() {
            let (f_size, f_align) = self.layout_at(target, field_ty, 1)?;
            let eff_align = if *packed { 1 } else { f_align };
            cur = align_up(cur, eff_align)?;
            if idx == field_idx {
                return Some(cur);
            }
            cur = cur.checked_add(f_size)?;
        }
        None
    }

    fn layout_at(&self, target: &TargetSpec, ty: TypeId, depth: usize) -> Option<(u64, u64)> {
        if depth > MAX_SSA_TYPE_DEPTH {
            return None;
        }
        let ptr_bytes = u64::from(target.pointer_width);
        match self.get(ty)? {
            SsaType::Void | SsaType::Func { .. } => None,
            SsaType::Int { bits } => {
                let bytes = match *bits {
                    1..=8 => 1,
                    9..=16 => 2,
                    17..=32 => 4,
                    33..=64 => 8,
                    65..=128 => 16,
                    _ => return None,
                };
                let max_scalar_align = ptr_bytes.max(8);
                let align = if bytes == 16 && target.arch == "x86_64" {
                    16
                } else {
                    bytes.min(max_scalar_align)
                };
                Some((bytes, align))
            }
            SsaType::Float(FloatKind::F32) => Some((4, 4)),
            SsaType::Float(FloatKind::F64) => Some((8, 8)),
            SsaType::Ptr => Some((ptr_bytes, ptr_bytes)),
            SsaType::Array { elem, len } => {
                let (e_size, e_align) = self.layout_at(target, *elem, depth + 1)?;
                Some((e_size.checked_mul(*len)?, e_align))
            }
            SsaType::Struct { fields, packed, .. } => {
                let mut offset = 0_u64;
                let mut max_align = 1_u64;
                for &field_ty in fields {
                    let (f_size, f_align) = self.layout_at(target, field_ty, depth + 1)?;
                    let eff_align = if *packed { 1 } else { f_align };
                    offset = align_up(offset, eff_align)?;
                    offset = offset.checked_add(f_size)?;
                    max_align = max_align.max(eff_align);
                }
                let total = align_up(offset, max_align)?;
                Some((total, max_align))
            }
        }
    }

    /// Deterministic BLAKE3 digest over the canonical serialized type table.
    pub fn digest(&self) -> [u8; 32] {
        let encoded = serde_json::to_vec(&self.types).expect("SsaTypeTable serializable");
        blake3_digest(&encoded)
    }
}

fn align_up(offset: u64, align: u64) -> Option<u64> {
    if align <= 1 {
        return Some(offset);
    }
    let rem = offset % align;
    if rem == 0 {
        Some(offset)
    } else {
        offset.checked_add(align - rem)
    }
}
