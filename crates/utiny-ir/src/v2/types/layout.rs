use utiny_base::source::digest_bytes;

use super::support::align_up_8;
use super::{TypeId, TypeKind, TypeTable};

impl TypeTable {
    pub fn aggregate_layout_digest(&self) -> String {
        let layouts: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, kind)| match kind {
                TypeKind::Array { elem, len } => Some(serde_json::json!({
                    "index": idx, "kind": "array", "elem": elem.0, "len": len,
                })),
                TypeKind::Struct {
                    nominal_id,
                    fields,
                    size,
                    align,
                    has_flex_array,
                } => Some(serde_json::json!({
                    "index": idx, "kind": "struct", "name": nominal_id.name,
                    "size": size, "align": align, "has_flex_array": has_flex_array, "fields": fields,
                })),
                TypeKind::Union {
                    nominal_id,
                    fields,
                    size,
                    align,
                } => Some(serde_json::json!({
                    "index": idx, "kind": "union", "name": nominal_id.name,
                    "size": size, "align": align, "fields": fields,
                })),
                TypeKind::Enum {
                    nominal_id,
                    underlying,
                    variants,
                } => Some(serde_json::json!({
                    "index": idx, "kind": "enum", "name": nominal_id.name,
                    "underlying": underlying.0, "variants": variants,
                })),
                TypeKind::Named {
                    nominal_id,
                    underlying,
                } => Some(serde_json::json!({
                    "index": idx, "kind": "named", "name": nominal_id.name,
                    "underlying": underlying.0,
                })),
                TypeKind::TaggedEnum {
                    nominal_id,
                    variants,
                } => Some(serde_json::json!({
                    "index": idx, "kind": "tagged_enum", "name": nominal_id.name,
                    "variants": variants,
                })),
                _ => None,
            })
            .collect();
        let bytes = serde_json::to_vec(&layouts).expect("aggregate layout is serializable");
        digest_bytes(&bytes)
    }

    pub fn size_of(&self, id: TypeId) -> Option<u64> {
        self.size_of_for_pointer_width(id, 8)
    }

    pub fn size_of_for_target(&self, id: TypeId, target: &utiny_abi::TargetSpec) -> Option<u64> {
        self.size_of_for_pointer_width(id, u64::from(target.pointer_width))
    }

    pub fn size_of_for_pointer_width(&self, id: TypeId, pointer_width: u64) -> Option<u64> {
        let ptr = pointer_width.max(1);
        match self.get(id)? {
            TypeKind::Unit => Some(0),
            TypeKind::Bool => Some(1),
            TypeKind::Int { width, .. } => Some(width.bytes()),
            TypeKind::Float { width } => Some(width.bytes()),
            TypeKind::Complex { elem } => Some(elem.bytes() * 2),
            TypeKind::String | TypeKind::Interface { .. } => Some(ptr * 2),
            TypeKind::Func {
                is_closure: true, ..
            } => Some(ptr * 2),
            TypeKind::Slice { .. } => Some(ptr * 3),
            TypeKind::Pointer { .. }
            | TypeKind::Func {
                is_closure: false, ..
            }
            | TypeKind::Map { .. }
            | TypeKind::Chan { .. }
            | TypeKind::DynValue
            | TypeKind::Rc { .. }
            | TypeKind::RefCell { .. } => Some(ptr),
            TypeKind::Array { elem, len } => self
                .size_of_for_pointer_width(*elem, ptr)?
                .checked_mul(*len),
            TypeKind::Struct { size, .. } | TypeKind::Union { size, .. } => Some(*size),
            TypeKind::Enum { underlying, .. } | TypeKind::Named { underlying, .. } => {
                self.size_of_for_pointer_width(*underlying, ptr)
            }
            TypeKind::TaggedEnum { variants, .. } => {
                let mut max_p = 0_u64;
                for v in variants {
                    let mut sum = 0_u64;
                    for &p in &v.payload {
                        sum = sum.checked_add(self.size_of(p)?)?;
                    }
                    max_p = max_p.max(sum);
                }
                Some(align_up_8(4_u64.saturating_add(max_p)))
            }
        }
    }

    pub fn align_of(&self, id: TypeId) -> Option<u64> {
        match self.get(id)? {
            TypeKind::Unit => Some(1),
            TypeKind::Bool => Some(1),
            TypeKind::Int { width, .. } => Some(width.bytes()),
            TypeKind::Float { width } => Some(width.bytes()),
            TypeKind::Complex { elem } => Some(elem.bytes()),
            TypeKind::String
            | TypeKind::Slice { .. }
            | TypeKind::Pointer { .. }
            | TypeKind::Func { .. }
            | TypeKind::Map { .. }
            | TypeKind::Interface { .. }
            | TypeKind::Chan { .. }
            | TypeKind::TaggedEnum { .. }
            | TypeKind::DynValue
            | TypeKind::Rc { .. }
            | TypeKind::RefCell { .. } => Some(8),
            TypeKind::Array { elem, .. } => self.align_of(*elem),
            TypeKind::Struct { align, .. } | TypeKind::Union { align, .. } => Some(*align),
            TypeKind::Enum { underlying, .. } | TypeKind::Named { underlying, .. } => {
                self.align_of(*underlying)
            }
        }
    }

    /// ABI-LAYOUT-05: utiny.abi.v1 refuses to pass an over-aligned aggregate
    /// (align > 8) by value across the native boundary; callers pass a pointer
    /// instead. Pointers and scalars resolve to align <= 8 and stay allowed.
    /// Returns the measured (align, size) so diagnostics can name both.
    pub fn over_aligned_by_value(&self, id: TypeId) -> Option<(u64, u64)> {
        let resolved = self.unwrap_named(id);
        match self.get(resolved)? {
            TypeKind::Struct { .. } | TypeKind::Union { .. } | TypeKind::Array { .. } => {
                let align = self.align_of(resolved)?;
                (align > 8).then(|| (align, self.size_of(resolved).unwrap_or(0)))
            }
            _ => None,
        }
    }
}
