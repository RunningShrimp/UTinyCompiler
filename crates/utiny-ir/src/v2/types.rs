use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::source::digest_bytes;

pub const MAX_TYPE_TABLE_ENTRIES: usize = 65_536;
pub const MAX_TYPE_DEPTH: usize = 64;
pub const MAX_BY_VALUE_AGGREGATE_BYTES: u64 = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TypeId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntWidth {
    I8,
    I16,
    I32,
    I64,
}

impl IntWidth {
    pub fn bits(self) -> u8 {
        match self {
            Self::I8 => 8,
            Self::I16 => 16,
            Self::I32 => 32,
            Self::I64 => 64,
        }
    }

    pub fn bytes(self) -> u64 {
        u64::from(self.bits() / 8)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloatWidth {
    F32,
    F64,
}

impl FloatWidth {
    pub fn bytes(self) -> u64 {
        match self {
            Self::F32 => 4,
            Self::F64 => 8,
        }
    }
}

#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Qualifiers {
    #[serde(default)]
    pub is_const: bool,
    #[serde(default)]
    pub is_volatile: bool,
    #[serde(default)]
    pub is_restrict: bool,
    #[serde(default)]
    pub is_atomic: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NominalId {
    pub profile: String,
    pub file: String,
    pub name: String,
    pub def_digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BitFieldSpec {
    pub bit_offset: u32,
    pub bit_width: u32,
    pub storage_unit_offset: u64,
    pub storage_unit_bytes: u8,
    pub signed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct StructFieldDef {
    pub name: String,
    pub ty: TypeId,
    pub byte_offset: u64,
    #[serde(default)]
    pub bitfield: Option<BitFieldSpec>,
    #[serde(default)]
    pub embedded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct UnionFieldDef {
    pub name: String,
    pub ty: TypeId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChanDir {
    Both,
    SendOnly,
    RecvOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct InterfaceMethodSig {
    pub name: String,
    pub params: Vec<TypeId>,
    pub results: Vec<TypeId>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TaggedVariantDef {
    pub name: String,
    pub tag: u32,
    pub payload: Vec<TypeId>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TypeKind {
    Unit,
    Bool,
    Int {
        width: IntWidth,
        signed: bool,
    },
    Float {
        width: FloatWidth,
    },
    Complex {
        elem: FloatWidth,
    },
    String,
    Array {
        elem: TypeId,
        len: u64,
    },
    Slice {
        elem: TypeId,
    },
    Struct {
        nominal_id: NominalId,
        fields: Vec<StructFieldDef>,
        size: u64,
        align: u64,
        #[serde(default)]
        has_flex_array: bool,
    },
    Union {
        nominal_id: NominalId,
        fields: Vec<UnionFieldDef>,
        size: u64,
        align: u64,
    },
    Enum {
        nominal_id: NominalId,
        underlying: TypeId,
        #[serde(with = "enum_variants_serde")]
        variants: Vec<(String, i128)>,
    },
    Pointer {
        target: TypeId,
        #[serde(default)]
        qualifiers: Qualifiers,
        #[serde(default)]
        allow_arithmetic: bool,
    },
    Func {
        params: Vec<TypeId>,
        results: Vec<TypeId>,
        #[serde(default)]
        is_closure: bool,
    },
    Map {
        key: TypeId,
        value: TypeId,
    },
    Interface {
        nominal_id: Option<NominalId>,
        methods: Vec<InterfaceMethodSig>,
    },
    Chan {
        elem: TypeId,
        dir: ChanDir,
    },
    Named {
        nominal_id: NominalId,
        underlying: TypeId,
    },
    /// ADR-017: Algebraic tagged sum type (Rust `enum` with payloads, C++ `std::optional`).
    TaggedEnum {
        nominal_id: NominalId,
        variants: Vec<TaggedVariantDef>,
    },
    /// ADR-017: Deterministic boxed dynamic value (Python objects, BigInt, insertion-ordered dicts).
    DynValue,
    /// ADR-017: Deterministic reference-counted heap handle (Rust `Rc<T>`, C++ `std::shared_ptr<T>`).
    Rc {
        elem: TypeId,
    },
    /// ADR-017: Deterministic interior-mutable cell with runtime borrow checking (Rust `RefCell<T>`).
    RefCell {
        elem: TypeId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeTable {
    entries: Vec<TypeKind>,
}

impl TypeTable {
    /// Constructs a canonical v2 type table with fixed scalar/string prefix slots 0..=14.
    pub fn new_v2() -> Self {
        Self {
            entries: vec![
                TypeKind::Unit, // 0
                TypeKind::Bool, // 1
                TypeKind::Int {
                    width: IntWidth::I8,
                    signed: true,
                }, // 2
                TypeKind::Int {
                    width: IntWidth::I8,
                    signed: false,
                }, // 3
                TypeKind::Int {
                    width: IntWidth::I16,
                    signed: true,
                }, // 4
                TypeKind::Int {
                    width: IntWidth::I16,
                    signed: false,
                }, // 5
                TypeKind::Int {
                    width: IntWidth::I32,
                    signed: true,
                }, // 6
                TypeKind::Int {
                    width: IntWidth::I32,
                    signed: false,
                }, // 7
                TypeKind::Int {
                    width: IntWidth::I64,
                    signed: true,
                }, // 8
                TypeKind::Int {
                    width: IntWidth::I64,
                    signed: false,
                }, // 9
                TypeKind::Float {
                    width: FloatWidth::F32,
                }, // 10
                TypeKind::Float {
                    width: FloatWidth::F64,
                }, // 11
                TypeKind::Complex {
                    elem: FloatWidth::F32,
                }, // 12
                TypeKind::Complex {
                    elem: FloatWidth::F64,
                }, // 13
                TypeKind::String, // 14
            ],
        }
    }

    pub fn unit_id(&self) -> TypeId {
        TypeId(0)
    }
    pub fn bool_id(&self) -> TypeId {
        TypeId(1)
    }
    pub fn i8_id(&self) -> TypeId {
        TypeId(2)
    }
    pub fn u8_id(&self) -> TypeId {
        TypeId(3)
    }
    pub fn i16_id(&self) -> TypeId {
        TypeId(4)
    }
    pub fn u16_id(&self) -> TypeId {
        TypeId(5)
    }
    pub fn i32_id(&self) -> TypeId {
        TypeId(6)
    }
    pub fn u32_id(&self) -> TypeId {
        TypeId(7)
    }
    pub fn i64_id(&self) -> TypeId {
        TypeId(8)
    }
    pub fn u64_id(&self) -> TypeId {
        TypeId(9)
    }
    pub fn f32_id(&self) -> TypeId {
        TypeId(10)
    }
    pub fn f64_id(&self) -> TypeId {
        TypeId(11)
    }
    pub fn complex64_id(&self) -> TypeId {
        TypeId(12)
    }
    pub fn complex128_id(&self) -> TypeId {
        TypeId(13)
    }
    pub fn string_id(&self) -> TypeId {
        TypeId(14)
    }

    pub fn int_id(&self, width: IntWidth, signed: bool) -> TypeId {
        match (width, signed) {
            (IntWidth::I8, true) => TypeId(2),
            (IntWidth::I8, false) => TypeId(3),
            (IntWidth::I16, true) => TypeId(4),
            (IntWidth::I16, false) => TypeId(5),
            (IntWidth::I32, true) => TypeId(6),
            (IntWidth::I32, false) => TypeId(7),
            (IntWidth::I64, true) => TypeId(8),
            (IntWidth::I64, false) => TypeId(9),
        }
    }

    pub fn float_id(&self, width: FloatWidth) -> TypeId {
        match width {
            FloatWidth::F32 => self.f32_id(),
            FloatWidth::F64 => self.f64_id(),
        }
    }

    pub fn complex_id(&self, elem: FloatWidth) -> TypeId {
        match elem {
            FloatWidth::F32 => self.complex64_id(),
            FloatWidth::F64 => self.complex128_id(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[TypeKind] {
        &self.entries
    }

    pub fn get(&self, id: TypeId) -> Option<&TypeKind> {
        self.entries.get(id.0 as usize)
    }

    pub fn push_raw(&mut self, kind: TypeKind) -> TypeId {
        let id = TypeId(self.entries.len() as u32);
        self.entries.push(kind);
        id
    }

    pub fn set_entry(&mut self, id: TypeId, kind: TypeKind) {
        self.entries[id.0 as usize] = kind;
    }

    pub fn intern(&mut self, kind: TypeKind) -> TypeId {
        if let Some(pos) = self.entries.iter().position(|e| e == &kind) {
            return TypeId(pos as u32);
        }
        self.push_raw(kind)
    }

    pub fn digest(&self) -> String {
        let bytes = serde_json::to_vec(&self.entries).expect("TypeTable is serializable");
        digest_bytes(&bytes)
    }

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

    pub fn validate(&self) -> DiagnosticResult<()> {
        if self.entries.len() < 15 || self.entries.len() > MAX_TYPE_TABLE_ENTRIES {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "type table is missing required v2 prefix slots or exceeds maximum entries",
            ));
        }
        let expected_prefix = Self::new_v2();
        if self.entries[..15] != expected_prefix.entries[..15] {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "type table prefix slots 0..=14 do not match canonical utiny.ir.v2 types",
            ));
        }
        let mut state = vec![0_u8; self.entries.len()];
        let mut memo = vec![None::<(u64, usize)>; self.entries.len()];
        for idx in 0..self.entries.len() {
            let (_, depth) = self.visit_type(idx, &mut state, &mut memo)?;
            if depth > MAX_TYPE_DEPTH {
                return Err(type_table_err(
                    "E-IR-TYPE-DEPTH",
                    "type nesting depth exceeds maximum limit of 64",
                ));
            }
        }
        // Second pass (after cycle check): validate map key comparability and interface method order
        for kind in &self.entries {
            match kind {
                TypeKind::Map { key, .. } => {
                    if !self.is_comparable(*key) {
                        return Err(type_table_err(
                            "E-IR-MAP-KEY",
                            "map key type is not comparable",
                        ));
                    }
                }
                TypeKind::Interface { methods, .. } => {
                    for pair in methods.windows(2) {
                        if pair[0].name >= pair[1].name {
                            return Err(type_table_err(
                                "E-IR-ITABLE",
                                "interface methods must be strictly sorted and unique by name",
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn visit_type(
        &self,
        idx: usize,
        state: &mut [u8],
        memo: &mut [Option<(u64, usize)>],
    ) -> DiagnosticResult<(u64, usize)> {
        if idx >= self.entries.len() {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "type table contains an out-of-bounds TypeId reference",
            ));
        }
        if state[idx] == 1 {
            return Err(type_table_err(
                "E-IR-TYPE-CYCLE",
                "type table contains an illegal by-value recursive cycle",
            ));
        }
        if state[idx] == 2 {
            return Ok(memo[idx].expect("visited type has computed size and depth"));
        }
        state[idx] = 1;
        let (size, depth) = match &self.entries[idx] {
            TypeKind::Unit => (0, 0),
            TypeKind::Bool => (1, 0),
            TypeKind::Int { width, .. } => (width.bytes(), 0),
            TypeKind::Float { width } => (width.bytes(), 0),
            TypeKind::Complex { elem } => (elem.bytes() * 2, 0),
            TypeKind::String => (16, 0),
            TypeKind::Pointer { target, .. } => {
                if (target.0 as usize) >= self.entries.len() {
                    return Err(type_table_err(
                        "E-IR-TYPE-ID",
                        "pointer target TypeId is out of bounds",
                    ));
                }
                (8, 0)
            }
            TypeKind::Slice { elem } => {
                let eidx = elem.0 as usize;
                if eidx >= self.entries.len() {
                    return Err(type_table_err(
                        "E-IR-TYPE-ID",
                        "slice element TypeId is out of bounds",
                    ));
                }
                if matches!(self.entries[eidx], TypeKind::Unit) {
                    return Err(type_table_err(
                        "E-IR-TYPE",
                        "slice element type cannot be unit",
                    ));
                }
                (24, 0)
            }
            TypeKind::Func {
                params, results, ..
            } => {
                for &p in params.iter().chain(results) {
                    let pidx = p.0 as usize;
                    if pidx >= self.entries.len() {
                        return Err(type_table_err(
                            "E-IR-TYPE-ID",
                            "function type parameter/result TypeId out of bounds",
                        ));
                    }
                    if matches!(self.entries[pidx], TypeKind::Unit) {
                        return Err(type_table_err(
                            "E-IR-TYPE",
                            "function parameter/result value cannot be unit",
                        ));
                    }
                }
                (8, 0)
            }
            TypeKind::Map { key, value } => {
                let kidx = key.0 as usize;
                let vidx = value.0 as usize;
                if kidx >= self.entries.len() || vidx >= self.entries.len() {
                    return Err(type_table_err(
                        "E-IR-TYPE-ID",
                        "map key or value TypeId is out of bounds",
                    ));
                }
                if matches!(self.entries[kidx], TypeKind::Unit)
                    || matches!(self.entries[vidx], TypeKind::Unit)
                {
                    return Err(type_table_err(
                        "E-IR-TYPE",
                        "map key/value type cannot be unit",
                    ));
                }
                (8, 0)
            }
            TypeKind::Interface { methods, .. } => {
                for m in methods {
                    for &p in m.params.iter().chain(&m.results) {
                        let pidx = p.0 as usize;
                        if pidx >= self.entries.len() {
                            return Err(type_table_err(
                                "E-IR-TYPE-ID",
                                "interface method parameter/result TypeId out of bounds",
                            ));
                        }
                        if matches!(self.entries[pidx], TypeKind::Unit) {
                            return Err(type_table_err(
                                "E-IR-TYPE",
                                "interface method parameter/result cannot be unit",
                            ));
                        }
                    }
                }
                (16, 0)
            }
            TypeKind::Chan { elem, .. } => {
                let eidx = elem.0 as usize;
                if eidx >= self.entries.len() {
                    return Err(type_table_err(
                        "E-IR-TYPE-ID",
                        "channel element TypeId is out of bounds",
                    ));
                }
                if matches!(self.entries[eidx], TypeKind::Unit) {
                    return Err(type_table_err(
                        "E-IR-TYPE",
                        "channel element type cannot be unit",
                    ));
                }
                (8, 0)
            }
            TypeKind::Array { elem, len } => {
                let elem_idx = elem.0 as usize;
                let (elem_size, elem_depth) = self.visit_type(elem_idx, state, memo)?;
                if matches!(self.entries.get(elem_idx), Some(TypeKind::Unit)) {
                    return Err(type_table_err(
                        "E-IR-TYPE",
                        "array element type cannot be unit",
                    ));
                }
                let total = elem_size.checked_mul(*len).ok_or_else(|| {
                    type_table_err(
                        "E-IR-AGGREGATE-SIZE",
                        "array size overflows 64-bit byte count",
                    )
                })?;
                if total > MAX_BY_VALUE_AGGREGATE_BYTES {
                    return Err(type_table_err(
                        "E-IR-AGGREGATE-SIZE",
                        "by-value array exceeds 64 KiB aggregate size limit",
                    ));
                }
                (total, elem_depth + 1)
            }
            TypeKind::Struct {
                fields,
                size,
                has_flex_array,
                ..
            } => {
                if *size > MAX_BY_VALUE_AGGREGATE_BYTES {
                    return Err(type_table_err(
                        "E-IR-AGGREGATE-SIZE",
                        "by-value struct exceeds 64 KiB aggregate size limit",
                    ));
                }
                if *has_flex_array && fields.is_empty() {
                    return Err(type_table_err(
                        "E-IR-FLEX-ARRAY",
                        "struct with flexible array member must have at least one named member",
                    ));
                }
                let mut max_child_depth = 0_usize;
                for field in fields {
                    let fidx = field.ty.0 as usize;
                    let (fsize, fdepth) = self.visit_type(fidx, state, memo)?;
                    max_child_depth = max_child_depth.max(fdepth + 1);
                    if matches!(self.entries.get(fidx), Some(TypeKind::Unit)) {
                        return Err(type_table_err(
                            "E-IR-FIELD",
                            "struct field cannot have unit type",
                        ));
                    }
                    if let Some(bf) = field.bitfield {
                        let unit_bits = u32::from(bf.storage_unit_bytes) * 8;
                        if bf.storage_unit_bytes == 0
                            || bf.bit_width == 0
                            || bf.bit_width > unit_bits
                            || bf.bit_offset.saturating_add(bf.bit_width) > unit_bits
                            || bf
                                .storage_unit_offset
                                .checked_add(u64::from(bf.storage_unit_bytes))
                                .is_none_or(|end| end > *size)
                        {
                            return Err(type_table_err(
                                "E-IR-BITFIELD",
                                "invalid bit-field width, offset or storage unit bounds",
                            ));
                        }
                    } else {
                        let end = field.byte_offset.checked_add(fsize).ok_or_else(|| {
                            type_table_err("E-IR-FIELD", "struct field offset overflow")
                        })?;
                        if end > *size {
                            return Err(type_table_err(
                                "E-IR-FIELD",
                                "struct field extends beyond declared struct size",
                            ));
                        }
                    }
                }
                (*size, max_child_depth)
            }
            TypeKind::Union { fields, size, .. } => {
                if fields.is_empty() || *size > MAX_BY_VALUE_AGGREGATE_BYTES {
                    return Err(type_table_err(
                        "E-IR-AGGREGATE-SIZE",
                        "union must be non-empty and within 64 KiB aggregate size limit",
                    ));
                }
                let mut max_child_depth = 0_usize;
                for field in fields {
                    let fidx = field.ty.0 as usize;
                    let (fsize, fdepth) = self.visit_type(fidx, state, memo)?;
                    max_child_depth = max_child_depth.max(fdepth + 1);
                    if matches!(self.entries.get(fidx), Some(TypeKind::Unit)) {
                        return Err(type_table_err(
                            "E-IR-FIELD",
                            "union field cannot have unit type",
                        ));
                    }
                    if fsize > *size {
                        return Err(type_table_err(
                            "E-IR-FIELD",
                            "union field exceeds declared union size",
                        ));
                    }
                }
                (*size, max_child_depth)
            }
            TypeKind::Enum { underlying, .. } => {
                let uidx = underlying.0 as usize;
                let (usize_bytes, udepth) = self.visit_type(uidx, state, memo)?;
                if !matches!(self.entries.get(uidx), Some(TypeKind::Int { .. })) {
                    return Err(type_table_err(
                        "E-IR-TYPE",
                        "enum underlying type must be an integer type",
                    ));
                }
                (usize_bytes, udepth + 1)
            }
            TypeKind::Named { underlying, .. } => {
                let uidx = underlying.0 as usize;
                let (usize_bytes, udepth) = self.visit_type(uidx, state, memo)?;
                if matches!(self.entries.get(uidx), Some(TypeKind::Unit)) {
                    return Err(type_table_err(
                        "E-IR-TYPE",
                        "named type underlying cannot be unit",
                    ));
                }
                (usize_bytes, udepth + 1)
            }
            TypeKind::TaggedEnum { variants, .. } => {
                if variants.is_empty() {
                    return Err(type_table_err(
                        "E-IR-TAGGED-ENUM",
                        "tagged enum must define at least one variant",
                    ));
                }
                let mut seen_names = BTreeSet::new();
                let mut seen_tags = BTreeSet::new();
                let mut max_payload_bytes = 0_u64;
                let mut max_child_depth = 0_usize;
                for v in variants {
                    if v.name.is_empty() || !seen_names.insert(v.name.as_str()) {
                        return Err(type_table_err(
                            "E-IR-TAGGED-ENUM",
                            "tagged enum variant names must be non-empty and unique",
                        ));
                    }
                    if !seen_tags.insert(v.tag) {
                        return Err(type_table_err(
                            "E-IR-TAGGED-ENUM",
                            "tagged enum variant tags must be unique",
                        ));
                    }
                    let mut v_bytes = 0_u64;
                    for &pty in &v.payload {
                        let pidx = pty.0 as usize;
                        let (psize, pdepth) = self.visit_type(pidx, state, memo)?;
                        max_child_depth = max_child_depth.max(pdepth + 1);
                        if matches!(self.entries.get(pidx), Some(TypeKind::Unit)) {
                            return Err(type_table_err(
                                "E-IR-TYPE",
                                "tagged enum payload field cannot have unit type",
                            ));
                        }
                        v_bytes = v_bytes.checked_add(psize).ok_or_else(|| {
                            type_table_err(
                                "E-IR-AGGREGATE-SIZE",
                                "tagged enum payload size overflows 64-bit byte count",
                            )
                        })?;
                    }
                    max_payload_bytes = max_payload_bytes.max(v_bytes);
                }
                let total = align_up_8(4_u64.saturating_add(max_payload_bytes));
                if total > MAX_BY_VALUE_AGGREGATE_BYTES {
                    return Err(type_table_err(
                        "E-IR-AGGREGATE-SIZE",
                        "tagged enum exceeds 64 KiB aggregate size limit",
                    ));
                }
                (total, max_child_depth)
            }
            TypeKind::DynValue => (8, 0),
            TypeKind::Rc { elem } => {
                let eidx = elem.0 as usize;
                if eidx >= self.entries.len() {
                    return Err(type_table_err(
                        "E-IR-TYPE-ID",
                        "Rc element TypeId is out of bounds",
                    ));
                }
                if matches!(self.entries[eidx], TypeKind::Unit) {
                    return Err(type_table_err("E-IR-RC", "Rc element type cannot be unit"));
                }
                (8, 0)
            }
            TypeKind::RefCell { elem } => {
                let eidx = elem.0 as usize;
                if eidx >= self.entries.len() {
                    return Err(type_table_err(
                        "E-IR-TYPE-ID",
                        "RefCell element TypeId is out of bounds",
                    ));
                }
                if matches!(self.entries[eidx], TypeKind::Unit) {
                    return Err(type_table_err(
                        "E-IR-REFCELL",
                        "RefCell element type cannot be unit",
                    ));
                }
                (8, 0)
            }
        };
        if depth > MAX_TYPE_DEPTH {
            return Err(type_table_err(
                "E-IR-TYPE-DEPTH",
                "type nesting depth exceeds maximum limit of 64",
            ));
        }
        state[idx] = 2;
        memo[idx] = Some((size, depth));
        Ok((size, depth))
    }

    pub fn size_of(&self, id: TypeId) -> Option<u64> {
        match self.get(id)? {
            TypeKind::Unit => Some(0),
            TypeKind::Bool => Some(1),
            TypeKind::Int { width, .. } => Some(width.bytes()),
            TypeKind::Float { width } => Some(width.bytes()),
            TypeKind::Complex { elem } => Some(elem.bytes() * 2),
            TypeKind::String | TypeKind::Interface { .. } => Some(16),
            TypeKind::Slice { .. } => Some(24),
            TypeKind::Pointer { .. }
            | TypeKind::Func { .. }
            | TypeKind::Map { .. }
            | TypeKind::Chan { .. }
            | TypeKind::DynValue
            | TypeKind::Rc { .. }
            | TypeKind::RefCell { .. } => Some(8),
            TypeKind::Array { elem, len } => self.size_of(*elem)?.checked_mul(*len),
            TypeKind::Struct { size, .. } | TypeKind::Union { size, .. } => Some(*size),
            TypeKind::Enum { underlying, .. } | TypeKind::Named { underlying, .. } => {
                self.size_of(*underlying)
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

    pub fn is_comparable(&self, id: TypeId) -> bool {
        match self.get(id) {
            Some(
                TypeKind::Bool
                | TypeKind::Int { .. }
                | TypeKind::Float { .. }
                | TypeKind::Complex { .. }
                | TypeKind::String
                | TypeKind::Pointer { .. }
                | TypeKind::Interface { .. }
                | TypeKind::Chan { .. }
                | TypeKind::Enum { .. },
            ) => true,
            Some(TypeKind::Array { elem, .. }) => self.is_comparable(*elem),
            Some(TypeKind::Struct { fields, .. }) => {
                fields.iter().all(|f| self.is_comparable(f.ty))
            }
            Some(TypeKind::TaggedEnum { variants, .. }) => variants
                .iter()
                .all(|v| v.payload.iter().all(|&p| self.is_comparable(p))),
            Some(TypeKind::Named { underlying, .. }) => self.is_comparable(*underlying),
            _ => false,
        }
    }

    pub fn unwrap_named(&self, mut id: TypeId) -> TypeId {
        while let Some(TypeKind::Named { underlying, .. } | TypeKind::Enum { underlying, .. }) =
            self.get(id)
        {
            id = *underlying;
        }
        id
    }
}

fn align_up_8(n: u64) -> u64 {
    (n.saturating_add(7)) & !7
}

fn type_table_err(code: &str, message: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(code, message, "rebuild with a valid IR v2 type table")
}

mod enum_variants_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        variants: &[(String, i128)],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let encoded: Vec<(&str, String)> = variants
            .iter()
            .map(|(k, v)| (k.as_str(), v.to_string()))
            .collect();
        encoded.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<(String, i128)>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Val {
            Str(String),
            Int(i64),
        }
        let raw: Vec<(String, Val)> = Vec::deserialize(deserializer)?;
        raw.into_iter()
            .map(|(k, v)| match v {
                Val::Str(s) => s
                    .parse::<i128>()
                    .map(|n| (k, n))
                    .map_err(serde::de::Error::custom),
                Val::Int(n) => Ok((k, i128::from(n))),
            })
            .collect()
    }
}
