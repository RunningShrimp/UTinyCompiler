//! Orthogonal machine-level types and `TargetSpec`-driven layout for SSA IR v3.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use utiny_abi::TargetSpec;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::hash::blake3_digest;

use crate::ssa::arena::{Arena, TypeId};

/// Maximum nesting depth permitted during type validation and layout queries.
pub const MAX_SSA_TYPE_DEPTH: usize = 64;

/// IEEE-754 / x87 extended scalar floating-point widths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FloatKind {
    F32,
    F64,
    F80,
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

const BUILTIN_TYPES: [SsaType; 9] = [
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
        for (expected, ty) in BUILTIN_TYPES.into_iter().enumerate() {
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

    pub fn is_sized(&self, id: TypeId) -> bool {
        matches!(
            self.get(id),
            Some(
                SsaType::Int { .. }
                    | SsaType::Float(_)
                    | SsaType::Ptr
                    | SsaType::Array { .. }
                    | SsaType::Struct { .. }
            )
        )
    }

    pub fn int_bits(&self, id: TypeId) -> Option<u16> {
        match self.get(id) {
            Some(SsaType::Int { bits }) => Some(*bits),
            _ => None,
        }
    }

    pub fn f80(&mut self) -> TypeId {
        self.intern(SsaType::Float(FloatKind::F80))
    }

    pub fn float_bits(&self, id: TypeId) -> Option<u16> {
        match self.get(id) {
            Some(SsaType::Float(FloatKind::F32)) => Some(32),
            Some(SsaType::Float(FloatKind::F64)) => Some(64),
            Some(SsaType::Float(FloatKind::F80)) => Some(80),
            _ => None,
        }
    }

    /// Validates builtin slots, widths, sized children, cycle freedom, and bounded depth in O(V+E).
    pub fn validate(&self) -> Result<(), Box<Diagnostic>> {
        let len = self.types.len();
        for (slot, expected) in BUILTIN_TYPES.iter().enumerate() {
            if self.types.get(slot as u32) != Some(expected) {
                return Err(type_err(format!(
                    "builtin type slot t{slot} corrupted (expected {expected:?})"
                )));
            }
        }
        for (raw_id, ty) in self.types.iter() {
            match ty {
                SsaType::Void | SsaType::Float(_) | SsaType::Ptr => {}
                SsaType::Int { bits } => {
                    if !matches!(*bits, 1..=128) {
                        return Err(type_err(format!(
                            "type t{raw_id}: integer width {bits} outside 1..=128"
                        )));
                    }
                }
                SsaType::Array { elem, .. } => {
                    self.check_child_sized(raw_id, *elem, len, "array element")?;
                }
                SsaType::Struct { fields, .. } => {
                    for (idx, field) in fields.iter().enumerate() {
                        self.check_child_sized(
                            raw_id,
                            *field,
                            len,
                            &format!("struct field {idx}"),
                        )?;
                    }
                }
                SsaType::Func { params, ret, .. } => {
                    for (idx, param) in params.iter().enumerate() {
                        self.check_child_sized(
                            raw_id,
                            *param,
                            len,
                            &format!("function parameter {idx}"),
                        )?;
                    }
                    if (ret.0 as usize) >= len {
                        return Err(type_err(format!(
                            "type t{raw_id}: return type t{} out of bounds",
                            ret.0
                        )));
                    }
                    if matches!(self.get(*ret), Some(SsaType::Func { .. })) {
                        return Err(type_err(format!(
                            "type t{raw_id}: function return cannot have Func type"
                        )));
                    }
                }
            }
        }
        let mut visiting = BTreeSet::new();
        let mut heights = BTreeMap::new();
        for (id, _) in self.iter() {
            let h = self.compute_height(id, 0, &mut visiting, &mut heights)?;
            if h > MAX_SSA_TYPE_DEPTH {
                return Err(type_err(format!(
                    "type t{} exceeds max nesting depth {MAX_SSA_TYPE_DEPTH}",
                    id.0
                )));
            }
        }
        Ok(())
    }

    fn check_child_sized(
        &self,
        owner: u32,
        child: TypeId,
        len: usize,
        role: &str,
    ) -> Result<(), Box<Diagnostic>> {
        if (child.0 as usize) >= len {
            return Err(type_err(format!(
                "type t{owner}: {role} type t{} out of bounds",
                child.0
            )));
        }
        if matches!(self.get(child), Some(SsaType::Void | SsaType::Func { .. })) {
            return Err(type_err(format!(
                "type t{owner}: {role} cannot have void or function type"
            )));
        }
        Ok(())
    }

    fn compute_height(
        &self,
        id: TypeId,
        depth: usize,
        visiting: &mut BTreeSet<TypeId>,
        heights: &mut BTreeMap<TypeId, usize>,
    ) -> Result<usize, Box<Diagnostic>> {
        if depth > MAX_SSA_TYPE_DEPTH {
            return Err(type_err(format!(
                "type t{} exceeds max nesting depth {MAX_SSA_TYPE_DEPTH}",
                id.0
            )));
        }
        if let Some(&h) = heights.get(&id) {
            return Ok(h);
        }
        if !visiting.insert(id) {
            return Err(type_err(format!(
                "recursive by-value cycle detected at type t{}",
                id.0
            )));
        }
        let height = match self.get(id) {
            Some(SsaType::Array { elem, .. }) => {
                1 + self.compute_height(*elem, depth + 1, visiting, heights)?
            }
            Some(SsaType::Struct { fields, .. }) => {
                let mut max_child = 0_usize;
                for f in fields {
                    max_child =
                        max_child.max(self.compute_height(*f, depth + 1, visiting, heights)?);
                }
                if fields.is_empty() { 0 } else { 1 + max_child }
            }
            _ => 0,
        };
        visiting.remove(&id);
        if height > MAX_SSA_TYPE_DEPTH {
            return Err(type_err(format!(
                "type t{} exceeds max nesting depth {MAX_SSA_TYPE_DEPTH}",
                id.0
            )));
        }
        heights.insert(id, height);
        Ok(height)
    }

    /// Byte size of `ty` for the explicit `target` specification (memoized O(V+E)).
    pub fn size_of(&self, target: &TargetSpec, ty: TypeId) -> Option<u64> {
        if let Some((sz, _)) = self.scalar_layout(target, ty) {
            return Some(sz);
        }
        let mut memo = BTreeMap::new();
        self.layout_at(target, ty, 0, &mut memo)
            .map(|(size, _)| size)
    }

    /// Byte alignment of `ty` for the explicit `target` specification (memoized O(V+E)).
    pub fn align_of(&self, target: &TargetSpec, ty: TypeId) -> Option<u64> {
        if let Some((_, al)) = self.scalar_layout(target, ty) {
            return Some(al);
        }
        let mut memo = BTreeMap::new();
        self.layout_at(target, ty, 0, &mut memo)
            .map(|(_, align)| align)
    }

    #[inline]
    fn scalar_layout(&self, target: &TargetSpec, ty: TypeId) -> Option<(u64, u64)> {
        let ptr_bytes = u64::from(target.pointer_width);
        match self.get(ty)? {
            SsaType::Int { bits } => {
                let bytes = match *bits {
                    1..=8 => 1,
                    9..=16 => 2,
                    17..=32 => 4,
                    33..=64 => 8,
                    65..=128 => 16,
                    _ => return None,
                };
                Some((bytes, bytes))
            }
            SsaType::Float(FloatKind::F32) => Some((4, 4)),
            SsaType::Float(FloatKind::F64) => Some((8, 8)),
            SsaType::Float(FloatKind::F80) => Some(if target.pointer_width >= 8 {
                (16, 16)
            } else {
                (12, 4)
            }),
            SsaType::Ptr => Some((ptr_bytes, ptr_bytes)),
            _ => None,
        }
    }

    /// Byte offset of `field_idx` inside a `Struct` type for `target`.
    pub fn field_offset(&self, target: &TargetSpec, ty: TypeId, field_idx: usize) -> Option<u64> {
        let Some(SsaType::Struct { fields, packed, .. }) = self.get(ty) else {
            return None;
        };
        if field_idx >= fields.len() {
            return None;
        }
        let mut memo = BTreeMap::new();
        let mut cur = 0_u64;
        for (idx, &field_ty) in fields.iter().enumerate() {
            let (f_size, f_align) = self.layout_at(target, field_ty, 1, &mut memo)?;
            let eff_align = if *packed { 1 } else { f_align };
            cur = align_up(cur, eff_align)?;
            if idx == field_idx {
                return Some(cur);
            }
            cur = cur.checked_add(f_size)?;
        }
        None
    }

    /// Checks whether a natural `Struct` with `field_tys` and `packed` matches
    /// every byte offset in `expected_offsets` and total `expected_size` in a
    /// single O(F) pass without cloning or mutating the type table.
    pub fn natural_struct_matches(
        &self,
        target: &TargetSpec,
        field_tys: &[TypeId],
        packed: bool,
        expected_offsets: &[u64],
        expected_size: u64,
    ) -> bool {
        if field_tys.len() != expected_offsets.len() {
            return false;
        }
        let mut memo = BTreeMap::new();
        let mut cur = 0_u64;
        let mut max_align = 1_u64;
        for (&field_ty, &expected_off) in field_tys.iter().zip(expected_offsets.iter()) {
            let Some((f_size, f_align)) = self.layout_at(target, field_ty, 1, &mut memo) else {
                return false;
            };
            let eff_align = if packed { 1 } else { f_align };
            let Some(aligned) = align_up(cur, eff_align) else {
                return false;
            };
            if aligned != expected_off {
                return false;
            }
            let Some(next) = aligned.checked_add(f_size) else {
                return false;
            };
            cur = next;
            max_align = max_align.max(eff_align);
        }
        align_up(cur, max_align) == Some(expected_size)
    }

    fn layout_at(
        &self,
        target: &TargetSpec,
        ty: TypeId,
        depth: usize,
        memo: &mut BTreeMap<TypeId, (u64, u64)>,
    ) -> Option<(u64, u64)> {
        if depth > MAX_SSA_TYPE_DEPTH {
            return None;
        }
        if let Some(&cached) = memo.get(&ty) {
            return Some(cached);
        }
        let ptr_bytes = u64::from(target.pointer_width);
        let result = match self.get(ty)? {
            SsaType::Void | SsaType::Func { .. } => return None,
            SsaType::Int { bits } => {
                // Matches `i64:64-i128:128` across all supported TargetSpecs.
                let bytes = match *bits {
                    1..=8 => 1,
                    9..=16 => 2,
                    17..=32 => 4,
                    33..=64 => 8,
                    65..=128 => 16,
                    _ => return None,
                };
                (bytes, bytes)
            }
            SsaType::Float(FloatKind::F32) => (4, 4),
            SsaType::Float(FloatKind::F64) => (8, 8),
            SsaType::Float(FloatKind::F80) => {
                if target.pointer_width >= 8 {
                    (16, 16)
                } else {
                    (12, 4)
                }
            }
            SsaType::Ptr => (ptr_bytes, ptr_bytes),
            SsaType::Array { elem, len } => {
                let (e_size, e_align) = self.layout_at(target, *elem, depth + 1, memo)?;
                (e_size.checked_mul(*len)?, e_align)
            }
            SsaType::Struct { fields, packed, .. } => {
                let mut offset = 0_u64;
                let mut max_align = 1_u64;
                for &field_ty in fields {
                    let (f_size, f_align) = self.layout_at(target, field_ty, depth + 1, memo)?;
                    let eff_align = if *packed { 1 } else { f_align };
                    offset = align_up(offset, eff_align)?;
                    offset = offset.checked_add(f_size)?;
                    max_align = max_align.max(eff_align);
                }
                (align_up(offset, max_align)?, max_align)
            }
        };
        memo.insert(ty, result);
        Some(result)
    }

    /// Deterministic BLAKE3 digest over the canonical serialized type table.
    pub fn digest(&self) -> [u8; 32] {
        let encoded = serde_json::to_vec(&self.types).expect("SsaTypeTable serializable");
        blake3_digest(&encoded)
    }
}

fn type_err(msg: String) -> Box<Diagnostic> {
    Diagnostic::ir_invalid(
        "E-SSA-TYPE-TABLE",
        "ir_verify",
        msg,
        "ensure builtin slots 0..=8 stay intact, children are sized, and types are acyclic within depth 64",
    )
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
