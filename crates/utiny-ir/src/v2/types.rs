use serde::{Deserialize, Serialize};

pub const MAX_TYPE_TABLE_ENTRIES: usize = 65_536;
pub const MAX_TYPE_DEPTH: usize = 64;
/// Internal sanity cap for by-value aggregates (structs, unions, fixed arrays).
///
/// Raised from 64 KiB to 16 MiB on 2026-12-13 (review r2 action 10, decision
/// 31a, R2-41) so lz4-style lookup tables compile; recorded in SPEC-TYPE-002
/// REV and docs/project/INSTANCE.md.
pub const MAX_BY_VALUE_AGGREGATE_BYTES: u64 = 16_777_216;

/// Shared help hint for every `E-IR-AGGREGATE-SIZE` emitter (action 10).
pub const OVERSIZE_AGGREGATE_HELP: &str = "split the aggregate, pass it indirectly through a pointer or slice, or move the storage to the heap; the by-value limit is 16 MiB (MAX_BY_VALUE_AGGREGATE_BYTES)";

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

/// Trailing flexible array member metadata of a C struct (ISO C11
/// 6.7.2.1p18): not part of the fixed field list or `size`, but the IR keeps
/// its name, element type, fixed byte offset and requested alignment so
/// static initializers and member access stay representable for downstream
/// backends.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct StructFlexMember {
    pub name: String,
    pub elem: TypeId,
    pub byte_offset: u64,
    #[serde(default = "default_flex_align")]
    pub align: u64,
}

fn default_flex_align() -> u64 {
    1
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
        #[serde(default)]
        flex_member: Option<StructFlexMember>,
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

mod abi_surface;
mod enum_variants_serde;
mod ids;
mod layout;
mod store;
mod support;
mod validate;
mod visit;
mod visit_aggregate;
mod visit_nominal;
mod visit_ref;
