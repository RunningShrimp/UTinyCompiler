//! Pure `TargetSpec`-driven C type arena and ABI layout engine.
//!
//! Computes struct/union offsets, bitfield storage units, flexible array
//! members, packed/aligned attributes, transparent unions, GCC mode
//! attributes, integer promotions, usual arithmetic conversions, array/function
//! decay, and ISO C type compatibility without any host-target conditional code.

use std::collections::BTreeMap;

use utiny_frontend_kit::TargetSpec;
use utiny_frontend_kit::layout::{
    FieldSpec, align_up, compute_struct_layout, compute_union_layout, ptr_layout,
};

use crate::c_v2::RecordKind;

/// Interned handle into [`CTypeArena`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypeId(pub u32);

/// Handle to a struct or union definition inside [`CTypeArena`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordId(pub u32);

/// Handle to an enum definition inside [`CTypeArena`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EnumId(pub u32);

/// Interned C type descriptor.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CType {
    pub kind: CTypeKind,
    pub is_const: bool,
    pub is_volatile: bool,
    pub is_restrict: bool,
    pub is_atomic: bool,
}

impl CType {
    fn unqualified(kind: CTypeKind) -> Self {
        Self {
            kind,
            is_const: false,
            is_volatile: false,
            is_restrict: false,
            is_atomic: false,
        }
    }

    pub fn has_quals(&self) -> bool {
        self.is_const || self.is_volatile || self.is_restrict || self.is_atomic
    }
}

/// Canonical kind of a C type.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum CTypeKind {
    Void,
    Bool,
    Char,
    SChar,
    UChar,
    Short,
    UShort,
    Int,
    UInt,
    Long,
    ULong,
    LLong,
    ULLong,
    Int128,
    UInt128,
    Float,
    Double,
    LongDouble,
    Float128,
    ComplexFloat,
    ComplexDouble,
    ComplexLongDouble,
    VaList,
    OpaqueBuiltin(String),
    BitInt {
        bits: u32,
        signed: bool,
    },
    Ptr(TypeId),
    Array {
        elem: TypeId,
        len: Option<u64>,
    },
    Func {
        ret: TypeId,
        params: Vec<TypeId>,
        variadic: bool,
    },
    Record(RecordId),
    Enum(EnumId),
    Error,
}

/// Input describing one field when populating a record body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldLayoutInput {
    pub name: Option<String>,
    pub ty: TypeId,
    pub bit_width: Option<u32>,
    pub min_align: u64,
    pub packed: bool,
}

impl FieldLayoutInput {
    pub fn named(name: impl Into<String>, ty: TypeId) -> Self {
        Self {
            name: Some(name.into()),
            ty,
            bit_width: None,
            min_align: 0,
            packed: false,
        }
    }

    pub fn anon(ty: TypeId) -> Self {
        Self {
            name: None,
            ty,
            bit_width: None,
            min_align: 0,
            packed: false,
        }
    }

    pub fn bitfield(name: Option<&str>, ty: TypeId, width: u32) -> Self {
        Self {
            name: name.map(str::to_owned),
            ty,
            bit_width: Some(width),
            min_align: 0,
            packed: false,
        }
    }
}

/// Computed layout for one field inside a [`RecordInfo`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInfo {
    pub name: Option<String>,
    pub ty: TypeId,
    pub byte_offset: u64,
    pub bit_offset: Option<u32>,
    pub bit_width: Option<u32>,
    pub storage_unit_bytes: Option<u64>,
}

/// Result of recursively resolving a field name (including anonymous nested aggregates).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldLookup {
    pub ty: TypeId,
    pub byte_offset: u64,
    pub bit_offset: Option<u32>,
    pub bit_width: Option<u32>,
    pub storage_unit_bytes: Option<u64>,
    pub path: Vec<usize>,
}

/// Record (struct/union) metadata and laid-out fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordInfo {
    pub id: RecordId,
    pub tag: Option<String>,
    pub kind: RecordKind,
    pub complete: bool,
    pub fields: Vec<FieldInfo>,
    pub size: u64,
    pub align: u64,
    pub packed: bool,
    pub min_align: u64,
    pub transparent_union: bool,
    pub has_flexible_array: bool,
}

/// Enum metadata inside [`CTypeArena`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumInfo {
    pub id: EnumId,
    pub tag: Option<String>,
    pub complete: bool,
    pub underlying: TypeId,
    pub variants: BTreeMap<String, i128>,
}

/// Pure `TargetSpec`-backed C type arena.
#[derive(Debug, Clone)]
pub struct CTypeArena {
    pub target: TargetSpec,
    pub char_unsigned: bool,
    pub short_wchar: bool,
    types: Vec<CType>,
    index: BTreeMap<CType, TypeId>,
    records: Vec<RecordInfo>,
    enums: Vec<EnumInfo>,
}

impl CTypeArena {
    // Pre-interned primitive type handles (fixed indices 0..27).
    pub const VOID: TypeId = TypeId(0);
    pub const BOOL: TypeId = TypeId(1);
    pub const CHAR: TypeId = TypeId(2);
    pub const SCHAR: TypeId = TypeId(3);
    pub const UCHAR: TypeId = TypeId(4);
    pub const SHORT: TypeId = TypeId(5);
    pub const USHORT: TypeId = TypeId(6);
    pub const INT: TypeId = TypeId(7);
    pub const UINT: TypeId = TypeId(8);
    pub const LONG: TypeId = TypeId(9);
    pub const ULONG: TypeId = TypeId(10);
    pub const LLONG: TypeId = TypeId(11);
    pub const ULLONG: TypeId = TypeId(12);
    pub const INT128: TypeId = TypeId(13);
    pub const UINT128: TypeId = TypeId(14);
    pub const FLOAT: TypeId = TypeId(15);
    pub const DOUBLE: TypeId = TypeId(16);
    pub const LONG_DOUBLE: TypeId = TypeId(17);
    pub const VOID_PTR: TypeId = TypeId(18);
    pub const CHAR_PTR: TypeId = TypeId(19);
    pub const CONST_CHAR_PTR: TypeId = TypeId(20);
    pub const VA_LIST: TypeId = TypeId(21);
    pub const ERROR: TypeId = TypeId(22);
    pub const COMPLEX_FLOAT: TypeId = TypeId(23);
    pub const COMPLEX_DOUBLE: TypeId = TypeId(24);
    pub const COMPLEX_LONG_DOUBLE: TypeId = TypeId(25);
    pub const FLOAT128: TypeId = TypeId(26);
    const CONST_CHAR: TypeId = TypeId(27);

    pub fn new(target: TargetSpec, char_unsigned: bool, short_wchar: bool) -> Self {
        let mut types = Vec::with_capacity(64);
        let mut index = BTreeMap::new();
        let fixed = [
            CType::unqualified(CTypeKind::Void),                  // 0
            CType::unqualified(CTypeKind::Bool),                  // 1
            CType::unqualified(CTypeKind::Char),                  // 2
            CType::unqualified(CTypeKind::SChar),                 // 3
            CType::unqualified(CTypeKind::UChar),                 // 4
            CType::unqualified(CTypeKind::Short),                 // 5
            CType::unqualified(CTypeKind::UShort),                // 6
            CType::unqualified(CTypeKind::Int),                   // 7
            CType::unqualified(CTypeKind::UInt),                  // 8
            CType::unqualified(CTypeKind::Long),                  // 9
            CType::unqualified(CTypeKind::ULong),                 // 10
            CType::unqualified(CTypeKind::LLong),                 // 11
            CType::unqualified(CTypeKind::ULLong),                // 12
            CType::unqualified(CTypeKind::Int128),                // 13
            CType::unqualified(CTypeKind::UInt128),               // 14
            CType::unqualified(CTypeKind::Float),                 // 15
            CType::unqualified(CTypeKind::Double),                // 16
            CType::unqualified(CTypeKind::LongDouble),            // 17
            CType::unqualified(CTypeKind::Ptr(Self::VOID)),       // 18
            CType::unqualified(CTypeKind::Ptr(Self::CHAR)),       // 19
            CType::unqualified(CTypeKind::Ptr(Self::CONST_CHAR)), // 20
            CType::unqualified(CTypeKind::VaList),                // 21
            CType::unqualified(CTypeKind::Error),                 // 22
            CType::unqualified(CTypeKind::ComplexFloat),          // 23
            CType::unqualified(CTypeKind::ComplexDouble),         // 24
            CType::unqualified(CTypeKind::ComplexLongDouble),     // 25
            CType::unqualified(CTypeKind::Float128),              // 26
            CType {
                kind: CTypeKind::Char,
                is_const: true,
                is_volatile: false,
                is_restrict: false,
                is_atomic: false,
            }, // 27
        ];
        for (idx, ty) in fixed.into_iter().enumerate() {
            index.insert(ty.clone(), TypeId(idx as u32));
            types.push(ty);
        }
        Self {
            target,
            char_unsigned,
            short_wchar,
            types,
            index,
            records: Vec::new(),
            enums: Vec::new(),
        }
    }

    pub fn get(&self, id: TypeId) -> &CType {
        self.types
            .get(id.0 as usize)
            .unwrap_or(&self.types[Self::ERROR.0 as usize])
    }

    pub fn intern(&mut self, ty: CType) -> TypeId {
        if let Some(&id) = self.index.get(&ty) {
            return id;
        }
        let id = TypeId(self.types.len() as u32);
        self.index.insert(ty.clone(), id);
        self.types.push(ty);
        id
    }

    pub fn ptr_to(&mut self, pointee: TypeId) -> TypeId {
        self.intern(CType::unqualified(CTypeKind::Ptr(pointee)))
    }

    pub fn array_of(&mut self, elem: TypeId, len: Option<u64>) -> TypeId {
        self.intern(CType::unqualified(CTypeKind::Array { elem, len }))
    }

    pub fn func_type(&mut self, ret: TypeId, params: Vec<TypeId>, variadic: bool) -> TypeId {
        self.intern(CType::unqualified(CTypeKind::Func {
            ret,
            params,
            variadic,
        }))
    }

    pub fn bit_int(&mut self, bits: u32, signed: bool) -> TypeId {
        self.intern(CType::unqualified(CTypeKind::BitInt { bits, signed }))
    }

    pub fn opaque_builtin(&mut self, name: impl Into<String>) -> TypeId {
        self.intern(CType::unqualified(CTypeKind::OpaqueBuiltin(name.into())))
    }

    pub fn opaque_builtin_name(&self, id: TypeId) -> Option<&str> {
        match &self.get(id).kind {
            CTypeKind::OpaqueBuiltin(name) => Some(name.as_str()),
            _ => None,
        }
    }

    pub fn qualify(
        &mut self,
        id: TypeId,
        is_const: bool,
        is_volatile: bool,
        is_restrict: bool,
    ) -> TypeId {
        // ISO C11 §6.7.3p9: qualifiers on an array type qualify its element type.
        if let CTypeKind::Array { elem, len } = self.get(id).kind.clone() {
            let q_elem = self.qualify(elem, is_const, is_volatile, is_restrict);
            return self.array_of(q_elem, len);
        }
        let mut ty = self.get(id).clone();
        ty.is_const |= is_const;
        ty.is_volatile |= is_volatile;
        ty.is_restrict |= is_restrict;
        self.intern(ty)
    }

    pub fn unqual(&mut self, id: TypeId) -> TypeId {
        let ty = self.get(id);
        if !ty.has_quals() {
            return id;
        }
        let kind = ty.kind.clone();
        self.intern(CType::unqualified(kind))
    }

    fn unqual_lookup(&self, id: TypeId) -> TypeId {
        let ty = self.get(id);
        if !ty.has_quals() {
            return id;
        }
        let unq = CType::unqualified(ty.kind.clone());
        self.index.get(&unq).copied().unwrap_or(id)
    }

    pub fn decay(&mut self, id: TypeId) -> TypeId {
        let kind = self.get(id).kind.clone();
        match kind {
            CTypeKind::Array { elem, .. } => self.ptr_to(elem),
            CTypeKind::Func { .. } => self.ptr_to(id),
            _ => self.unqual(id),
        }
    }

    pub fn define_record(&mut self, tag: Option<String>, kind: RecordKind) -> RecordId {
        let id = RecordId(self.records.len() as u32);
        self.records.push(RecordInfo {
            id,
            tag,
            kind,
            complete: false,
            fields: Vec::new(),
            size: 0,
            align: 1,
            packed: false,
            min_align: 0,
            transparent_union: false,
            has_flexible_array: false,
        });
        id
    }

    pub fn record_type(&mut self, rid: RecordId) -> TypeId {
        self.intern(CType::unqualified(CTypeKind::Record(rid)))
    }

    pub fn record(&self, rid: RecordId) -> &RecordInfo {
        &self.records[rid.0 as usize]
    }

    pub fn record_mut(&mut self, rid: RecordId) -> &mut RecordInfo {
        &mut self.records[rid.0 as usize]
    }

    pub fn define_enum(&mut self, tag: Option<String>, underlying: TypeId) -> EnumId {
        let id = EnumId(self.enums.len() as u32);
        self.enums.push(EnumInfo {
            id,
            tag,
            complete: false,
            underlying,
            variants: BTreeMap::new(),
        });
        id
    }

    pub fn enum_type(&mut self, eid: EnumId) -> TypeId {
        self.intern(CType::unqualified(CTypeKind::Enum(eid)))
    }

    pub fn enum_info(&self, eid: EnumId) -> &EnumInfo {
        &self.enums[eid.0 as usize]
    }

    pub fn enum_mut(&mut self, eid: EnumId) -> &mut EnumInfo {
        &mut self.enums[eid.0 as usize]
    }

    pub fn is_transparent_union(&self, rid: RecordId) -> bool {
        self.records
            .get(rid.0 as usize)
            .is_some_and(|r| r.kind == RecordKind::Union && r.transparent_union)
    }

    /// Computes exact ABI layout for a struct or union body using `utiny_frontend_kit::layout`.
    pub fn set_record_body(
        &mut self,
        rid: RecordId,
        inputs: Vec<FieldLayoutInput>,
        packed: bool,
        min_align: u64,
        transparent_union: bool,
    ) {
        self.set_record_body_with_pack(rid, inputs, packed, min_align, transparent_union, None);
    }

    /// Like [`Self::set_record_body`], additionally capping natural field alignment
    /// to `pack_align` (from `#pragma pack(N)`).
    pub fn set_record_body_with_pack(
        &mut self,
        rid: RecordId,
        inputs: Vec<FieldLayoutInput>,
        packed: bool,
        min_align: u64,
        transparent_union: bool,
        pack_align: Option<u64>,
    ) {
        let eff_packed = packed || pack_align == Some(1);
        let eff_pack = if eff_packed { None } else { pack_align };
        let kind = self.records[rid.0 as usize].kind;
        let (fields, size, align, has_flex) = match kind {
            RecordKind::Struct => {
                self.compute_struct_fields(&inputs, eff_packed, min_align, eff_pack)
            }
            RecordKind::Union => {
                self.compute_union_fields(&inputs, eff_packed, min_align, eff_pack)
            }
        };
        let rec = &mut self.records[rid.0 as usize];
        rec.fields = fields;
        rec.size = size;
        rec.align = align;
        rec.packed = eff_packed;
        rec.min_align = min_align;
        rec.transparent_union = kind == RecordKind::Union && transparent_union;
        rec.has_flexible_array = has_flex;
        rec.complete = true;
    }

    fn compute_struct_fields(
        &self,
        inputs: &[FieldLayoutInput],
        packed: bool,
        min_align: u64,
        pack_align: Option<u64>,
    ) -> (Vec<FieldInfo>, u64, u64, bool) {
        let has_bitfields = inputs.iter().any(|f| f.bit_width.is_some());
        let has_field_min_align = inputs.iter().any(|f| f.min_align > 0);
        let has_flex = inputs.last().is_some_and(|f| {
            f.bit_width.is_none()
                && matches!(self.get(f.ty).kind, CTypeKind::Array { len: None, .. })
        });
        let cap_align = |a: u64| -> u64 {
            match pack_align {
                Some(p) if p > 0 => a.min(p).max(1),
                _ => a.max(1),
            }
        };

        // Fast path reusing `utiny_frontend_kit::layout::compute_struct_layout` when no bitfields.
        if !has_bitfields && !has_field_min_align {
            let specs: Vec<FieldSpec> = inputs
                .iter()
                .map(|f| {
                    let raw_align = self.alignof(f.ty).unwrap_or(1);
                    let f_align = if packed || f.packed {
                        1
                    } else {
                        cap_align(raw_align)
                    };
                    if matches!(self.get(f.ty).kind, CTypeKind::Array { len: None, .. }) {
                        FieldSpec {
                            size: 0,
                            align: f_align,
                        }
                    } else {
                        FieldSpec {
                            size: self.sizeof(f.ty).unwrap_or(0),
                            align: f_align,
                        }
                    }
                })
                .collect();
            if let Some(layout) = compute_struct_layout(&specs, packed, min_align) {
                let fields = inputs
                    .iter()
                    .zip(layout.offsets.iter())
                    .map(|(inp, &off)| FieldInfo {
                        name: inp.name.clone(),
                        ty: inp.ty,
                        byte_offset: off,
                        bit_offset: None,
                        bit_width: None,
                        storage_unit_bytes: None,
                    })
                    .collect();
                return (fields, layout.size, layout.align, has_flex);
            }
        }

        let mut fields = Vec::with_capacity(inputs.len());
        let mut bit_pos: u64 = 0;
        let mut max_align: u64 = min_align.max(1);
        let unnamed_bf_affects_align = self.target.is_linux() && self.target.arch == "aarch64";

        for inp in inputs {
            let unit_size = self.sizeof(inp.ty).unwrap_or(0);
            let bf_type_align = cap_align(self.alignof(inp.ty).unwrap_or(1).max(1));
            let natural_align = bf_type_align.max(inp.min_align);
            let is_packed = packed || inp.packed;
            let eff_align = if is_packed {
                inp.min_align.max(1)
            } else {
                natural_align.max(1)
            };

            if let Some(width) = inp.bit_width {
                let unit_bits = unit_size.max(1) * 8;
                let is_unnamed = inp.name.is_none();
                if width == 0 {
                    // Zero-width bitfield aligns to the storage unit boundary using
                    // its natural alignment even in packed structs.
                    let zero_align = bf_type_align.max(inp.min_align);
                    let byte_off = bit_pos.div_ceil(8);
                    let aligned_byte = align_up(byte_off, zero_align).unwrap_or(byte_off);
                    bit_pos = aligned_byte * 8;
                    if unnamed_bf_affects_align {
                        max_align = max_align.max(zero_align);
                    } else if inp.min_align > 0 {
                        max_align = max_align.max(inp.min_align);
                    }
                    continue;
                }
                let w = u64::from(width);
                if is_packed {
                    if inp.min_align > 0 {
                        let explicit_align_bits = inp.min_align * 8;
                        bit_pos = align_up(bit_pos, explicit_align_bits).unwrap_or(bit_pos);
                        max_align = max_align.max(inp.min_align);
                    }
                    let byte_offset = bit_pos / 8;
                    let bit_offset = (bit_pos % 8) as u32;
                    bit_pos = bit_pos.saturating_add(w);
                    let span_bytes = (u64::from(bit_offset) + w).div_ceil(8);
                    let storage_unit_bytes = unit_size.max(1).max(span_bytes);
                    fields.push(FieldInfo {
                        name: inp.name.clone(),
                        ty: inp.ty,
                        byte_offset,
                        bit_offset: Some(bit_offset),
                        bit_width: Some(width),
                        storage_unit_bytes: Some(storage_unit_bytes),
                    });
                } else {
                    if !is_unnamed || unnamed_bf_affects_align {
                        max_align = max_align.max(eff_align);
                    } else if inp.min_align > 0 {
                        max_align = max_align.max(inp.min_align);
                    }
                    if inp.min_align > 0 {
                        let explicit_align_bits = inp.min_align * 8;
                        bit_pos = align_up(bit_pos, explicit_align_bits).unwrap_or(bit_pos);
                    }
                    let unit_align_bits = bf_type_align * 8;
                    let unit_start_bits = (bit_pos / unit_align_bits) * unit_align_bits;
                    if bit_pos + w > unit_start_bits + unit_bits {
                        bit_pos = align_up(bit_pos, unit_align_bits).unwrap_or(bit_pos);
                    }
                    let storage_byte = (bit_pos / unit_align_bits) * bf_type_align;
                    let bit_offset = (bit_pos - storage_byte * 8) as u32;
                    bit_pos = bit_pos.saturating_add(w);
                    let span_bytes = (u64::from(bit_offset) + w).div_ceil(8);
                    let storage_unit_bytes = unit_size.max(1).max(span_bytes);
                    fields.push(FieldInfo {
                        name: inp.name.clone(),
                        ty: inp.ty,
                        byte_offset: storage_byte,
                        bit_offset: Some(bit_offset),
                        bit_width: Some(width),
                        storage_unit_bytes: Some(storage_unit_bytes),
                    });
                }
            } else {
                let is_flex = matches!(self.get(inp.ty).kind, CTypeKind::Array { len: None, .. });
                let byte_cur = bit_pos.div_ceil(8);
                let aligned_off = align_up(byte_cur, eff_align).unwrap_or(byte_cur);
                let fsize = if is_flex { 0 } else { unit_size };
                max_align = max_align.max(eff_align);
                fields.push(FieldInfo {
                    name: inp.name.clone(),
                    ty: inp.ty,
                    byte_offset: aligned_off,
                    bit_offset: None,
                    bit_width: None,
                    storage_unit_bytes: None,
                });
                bit_pos = aligned_off.saturating_add(fsize) * 8;
            }
        }

        let total_bytes = bit_pos.div_ceil(8);
        let size = align_up(total_bytes, max_align).unwrap_or(total_bytes);
        // Ensure no bitfield's storage unit extends past the record end (e.g. under `#pragma pack`).
        for f in &mut fields {
            if let Some(w) = f.bit_width {
                let bo = u64::from(f.bit_offset.unwrap_or(0));
                let span_bytes = (bo + u64::from(w)).div_ceil(8).max(1);
                let avail = size.saturating_sub(f.byte_offset).max(span_bytes);
                if let Some(su) = f.storage_unit_bytes.as_mut() {
                    *su = (*su).min(avail).max(span_bytes);
                }
            }
        }
        (fields, size, max_align, has_flex)
    }

    fn compute_union_fields(
        &self,
        inputs: &[FieldLayoutInput],
        packed: bool,
        min_align: u64,
        pack_align: Option<u64>,
    ) -> (Vec<FieldInfo>, u64, u64, bool) {
        let unnamed_bf_affects_align = self.target.is_linux() && self.target.arch == "aarch64";
        let cap_align = |a: u64| -> u64 {
            match pack_align {
                Some(p) if p > 0 => a.min(p).max(1),
                _ => a.max(1),
            }
        };
        let specs: Vec<FieldSpec> = inputs
            .iter()
            .map(|f| {
                let is_unnamed = f.name.is_none();
                let is_packed = packed || f.packed;
                let nat_al = cap_align(self.alignof(f.ty).unwrap_or(1)).max(f.min_align);
                let (sz, al) = if let Some(w) = f.bit_width {
                    if w == 0 {
                        let a = if unnamed_bf_affects_align {
                            nat_al
                        } else {
                            f.min_align.max(1)
                        };
                        (0, a)
                    } else if is_packed || (is_unnamed && !unnamed_bf_affects_align) {
                        (u64::from(w).div_ceil(8), f.min_align.max(1))
                    } else {
                        (self.sizeof(f.ty).unwrap_or(0), nat_al)
                    }
                } else {
                    (
                        self.sizeof(f.ty).unwrap_or(0),
                        if is_packed {
                            f.min_align.max(1)
                        } else {
                            nat_al
                        },
                    )
                };
                FieldSpec {
                    size: sz,
                    align: al,
                }
            })
            .collect();
        let layout = compute_union_layout(&specs, false, min_align);
        let (size, align) = layout
            .map(|l| (l.size, l.align))
            .unwrap_or((0, min_align.max(1)));
        let fields = inputs
            .iter()
            .map(|inp| FieldInfo {
                name: inp.name.clone(),
                ty: inp.ty,
                byte_offset: 0,
                bit_offset: inp.bit_width.map(|_| 0),
                bit_width: inp.bit_width,
                storage_unit_bytes: inp.bit_width.map(|w| {
                    let span = u64::from(w).div_ceil(8).max(1);
                    let avail = size.max(span);
                    self.sizeof(inp.ty).unwrap_or(1).max(span).min(avail)
                }),
            })
            .collect();
        (fields, size, align, false)
    }

    /// Recursively resolves `name` inside record `rid`, descending into anonymous
    /// nested structs/unions and accumulating `byte_offset`.
    pub fn lookup_field(&self, rid: RecordId, name: &str) -> Option<FieldLookup> {
        let mut path = Vec::new();
        self.lookup_field_rec(rid, name, 0, &mut path, 0)
    }

    fn lookup_field_rec(
        &self,
        rid: RecordId,
        name: &str,
        base_offset: u64,
        path: &mut Vec<usize>,
        depth: usize,
    ) -> Option<FieldLookup> {
        if depth > 64 {
            return None;
        }
        let rec = self.records.get(rid.0 as usize)?;
        for (idx, field) in rec.fields.iter().enumerate() {
            if field.name.as_deref() == Some(name) {
                path.push(idx);
                return Some(FieldLookup {
                    ty: field.ty,
                    byte_offset: base_offset.saturating_add(field.byte_offset),
                    bit_offset: field.bit_offset,
                    bit_width: field.bit_width,
                    storage_unit_bytes: field.storage_unit_bytes,
                    path: path.clone(),
                });
            }
            if field.name.is_none() {
                if let CTypeKind::Record(nested_rid) = self.get(field.ty).kind {
                    path.push(idx);
                    if let Some(found) = self.lookup_field_rec(
                        nested_rid,
                        name,
                        base_offset.saturating_add(field.byte_offset),
                        path,
                        depth + 1,
                    ) {
                        return Some(found);
                    }
                    let _ = path.pop();
                }
            }
        }
        None
    }

    pub fn is_complete(&self, id: TypeId) -> bool {
        match &self.get(id).kind {
            CTypeKind::Void | CTypeKind::Func { .. } | CTypeKind::OpaqueBuiltin(_) => false,
            CTypeKind::Array { elem, len } => len.is_some() && self.is_complete(*elem),
            CTypeKind::Record(rid) => self.records.get(rid.0 as usize).is_some_and(|r| r.complete),
            CTypeKind::Enum(eid) => self.enums.get(eid.0 as usize).is_some_and(|e| e.complete),
            _ => true,
        }
    }

    pub fn sizeof(&self, id: TypeId) -> Option<u64> {
        let long_bytes = if self.target.pointer_width >= 8 { 8 } else { 4 };
        let long_double_bytes = if self.target.is_apple() { 8 } else { 16 };
        match &self.get(id).kind {
            CTypeKind::Void
            | CTypeKind::Func { .. }
            | CTypeKind::OpaqueBuiltin(_)
            | CTypeKind::Error => None,
            CTypeKind::Bool | CTypeKind::Char | CTypeKind::SChar | CTypeKind::UChar => Some(1),
            CTypeKind::Short | CTypeKind::UShort => Some(2),
            CTypeKind::Int | CTypeKind::UInt | CTypeKind::Float => Some(4),
            CTypeKind::Long | CTypeKind::ULong => Some(long_bytes),
            CTypeKind::LLong | CTypeKind::ULLong | CTypeKind::Double | CTypeKind::ComplexFloat => {
                Some(8)
            }
            CTypeKind::Int128
            | CTypeKind::UInt128
            | CTypeKind::Float128
            | CTypeKind::ComplexDouble => Some(16),
            CTypeKind::LongDouble => Some(long_double_bytes),
            CTypeKind::ComplexLongDouble => Some(long_double_bytes * 2),
            CTypeKind::Ptr(_) => Some(ptr_layout(&self.target).size),
            CTypeKind::VaList => Some(if self.target.is_linux() && self.target.arch == "x86_64" {
                24
            } else if self.target.is_linux() && self.target.arch == "aarch64" {
                32
            } else {
                ptr_layout(&self.target).size
            }),
            CTypeKind::BitInt { bits, .. } => {
                let bytes = u64::from(*bits).div_ceil(8).max(1);
                if *bits <= 64 {
                    Some(bytes.next_power_of_two())
                } else {
                    align_up(bytes, 8)
                }
            }
            CTypeKind::Array { elem, len } => {
                let n = (*len)?;
                self.sizeof(*elem)?.checked_mul(n)
            }
            CTypeKind::Record(rid) => {
                let r = self.records.get(rid.0 as usize)?;
                r.complete.then_some(r.size)
            }
            CTypeKind::Enum(eid) => {
                let e = self.enums.get(eid.0 as usize)?;
                self.sizeof(e.underlying)
            }
        }
    }

    pub fn alignof(&self, id: TypeId) -> Option<u64> {
        let long_bytes = if self.target.pointer_width >= 8 { 8 } else { 4 };
        let long_double_align = if self.target.is_apple() { 8 } else { 16 };
        match &self.get(id).kind {
            CTypeKind::Void
            | CTypeKind::Func { .. }
            | CTypeKind::OpaqueBuiltin(_)
            | CTypeKind::Error => None,
            CTypeKind::Bool | CTypeKind::Char | CTypeKind::SChar | CTypeKind::UChar => Some(1),
            CTypeKind::Short | CTypeKind::UShort => Some(2),
            CTypeKind::Int | CTypeKind::UInt | CTypeKind::Float | CTypeKind::ComplexFloat => {
                Some(4)
            }
            CTypeKind::Long | CTypeKind::ULong => Some(long_bytes),
            CTypeKind::LLong | CTypeKind::ULLong | CTypeKind::Double | CTypeKind::ComplexDouble => {
                Some(8)
            }
            CTypeKind::Int128 | CTypeKind::UInt128 | CTypeKind::Float128 => Some(16),
            CTypeKind::LongDouble | CTypeKind::ComplexLongDouble => Some(long_double_align),
            CTypeKind::Ptr(_) => Some(ptr_layout(&self.target).align),
            CTypeKind::VaList => Some(8.min(ptr_layout(&self.target).align.max(4))),
            CTypeKind::BitInt { bits, .. } => {
                let bytes = u64::from(*bits).div_ceil(8).max(1);
                if *bits <= 64 {
                    Some(bytes.next_power_of_two())
                } else {
                    Some(8)
                }
            }
            CTypeKind::Array { elem, .. } => self.alignof(*elem),
            CTypeKind::Record(rid) => {
                let r = self.records.get(rid.0 as usize)?;
                r.complete.then_some(r.align)
            }
            CTypeKind::Enum(eid) => {
                let e = self.enums.get(eid.0 as usize)?;
                self.alignof(e.underlying)
            }
        }
    }

    pub fn is_int(&self, id: TypeId) -> bool {
        matches!(
            self.get(id).kind,
            CTypeKind::Bool
                | CTypeKind::Char
                | CTypeKind::SChar
                | CTypeKind::UChar
                | CTypeKind::Short
                | CTypeKind::UShort
                | CTypeKind::Int
                | CTypeKind::UInt
                | CTypeKind::Long
                | CTypeKind::ULong
                | CTypeKind::LLong
                | CTypeKind::ULLong
                | CTypeKind::Int128
                | CTypeKind::UInt128
                | CTypeKind::BitInt { .. }
                | CTypeKind::Enum(_)
        )
    }

    /// Exact value bit width of an integer, `_Bool`, enum, or `_BitInt` type (clamped to `1..=128`).
    pub fn int_bit_width(&self, id: TypeId) -> u32 {
        match self.get(id).kind {
            CTypeKind::Bool => 1,
            CTypeKind::OpaqueBuiltin(_) => 0,
            CTypeKind::BitInt { bits, .. } => bits.clamp(1, 128),
            CTypeKind::Enum(eid) => self
                .enums
                .get(eid.0 as usize)
                .map_or(32, |e| self.int_bit_width(e.underlying)),
            _ => (self.sizeof(id).unwrap_or(8).min(16) * 8) as u32,
        }
    }

    pub fn is_signed_int(&self, id: TypeId) -> bool {
        match self.get(id).kind {
            CTypeKind::Char => !self.char_unsigned,
            CTypeKind::SChar
            | CTypeKind::Short
            | CTypeKind::Int
            | CTypeKind::Long
            | CTypeKind::LLong
            | CTypeKind::Int128 => true,
            CTypeKind::BitInt { signed, .. } => signed,
            CTypeKind::Enum(eid) => self
                .enums
                .get(eid.0 as usize)
                .is_some_and(|e| self.is_signed_int(e.underlying)),
            _ => false,
        }
    }

    pub fn is_float(&self, id: TypeId) -> bool {
        matches!(
            self.get(id).kind,
            CTypeKind::Float
                | CTypeKind::Double
                | CTypeKind::LongDouble
                | CTypeKind::Float128
                | CTypeKind::ComplexFloat
                | CTypeKind::ComplexDouble
                | CTypeKind::ComplexLongDouble
        )
    }

    pub fn is_arithmetic(&self, id: TypeId) -> bool {
        self.is_int(id) || self.is_float(id)
    }

    pub fn is_ptr(&self, id: TypeId) -> bool {
        matches!(self.get(id).kind, CTypeKind::Ptr(_))
    }

    pub fn is_scalar(&self, id: TypeId) -> bool {
        self.is_arithmetic(id) || self.is_ptr(id)
    }

    pub fn int_rank(&self, id: TypeId) -> u8 {
        match self.get(id).kind {
            CTypeKind::Bool => 1,
            CTypeKind::Char | CTypeKind::SChar | CTypeKind::UChar => 2,
            CTypeKind::Short | CTypeKind::UShort => 3,
            CTypeKind::Int | CTypeKind::UInt => 4,
            CTypeKind::Long | CTypeKind::ULong => 5,
            CTypeKind::LLong | CTypeKind::ULLong => 6,
            CTypeKind::Int128 | CTypeKind::UInt128 => 7,
            CTypeKind::Enum(eid) => self
                .enums
                .get(eid.0 as usize)
                .map_or(4, |e| self.int_rank(e.underlying)),
            CTypeKind::BitInt { bits, .. } => {
                if bits <= 8 {
                    2
                } else if bits <= 16 {
                    3
                } else if bits <= 32 {
                    4
                } else if bits <= 64 {
                    6
                } else {
                    7
                }
            }
            _ => 0,
        }
    }

    /// ISO C11 §6.3.1.1 integer promotions (strips top-level qualifiers; `_BitInt` does not promote).
    pub fn int_promote(&self, id: TypeId) -> TypeId {
        let id = self.unqual_lookup(id);
        if let CTypeKind::Enum(eid) = self.get(id).kind {
            if let Some(e) = self.enums.get(eid.0 as usize) {
                return self.int_promote(e.underlying);
            }
        }
        if matches!(self.get(id).kind, CTypeKind::BitInt { .. }) {
            return id;
        }
        if !self.is_int(id) {
            return id;
        }
        if self.int_rank(id) < self.int_rank(Self::INT) {
            let size = self.sizeof(id).unwrap_or(1);
            let int_size = self.sizeof(Self::INT).unwrap_or(4);
            if size < int_size || self.is_signed_int(id) {
                Self::INT
            } else {
                Self::UINT
            }
        } else {
            id
        }
    }

    /// ISO C11 §6.3.1.8 usual arithmetic conversions.
    pub fn usual_arith(&self, a: TypeId, b: TypeId) -> TypeId {
        let ka = &self.get(a).kind;
        let kb = &self.get(b).kind;
        let float_domain = |k: &CTypeKind| -> (u8, bool) {
            match k {
                CTypeKind::Float => (1, false),
                CTypeKind::ComplexFloat => (1, true),
                CTypeKind::Double => (2, false),
                CTypeKind::ComplexDouble => (2, true),
                CTypeKind::LongDouble => (3, false),
                CTypeKind::ComplexLongDouble => (3, true),
                CTypeKind::Float128 => (4, false),
                _ => (0, false),
            }
        };
        let (fa, ca) = float_domain(ka);
        let (fb, cb) = float_domain(kb);
        let max_f = fa.max(fb);
        if max_f > 0 {
            let is_complex = ca || cb;
            return match (max_f, is_complex) {
                (4, false) => Self::FLOAT128,
                (3 | 4, true) => Self::COMPLEX_LONG_DOUBLE,
                (3, false) => Self::LONG_DOUBLE,
                (2, true) => Self::COMPLEX_DOUBLE,
                (2, false) => Self::DOUBLE,
                (1, true) => Self::COMPLEX_FLOAT,
                _ => Self::FLOAT,
            };
        }
        let pa = self.int_promote(a);
        let pb = self.int_promote(b);
        if pa == pb {
            return pa;
        }
        let sa = self.is_signed_int(pa);
        let sb = self.is_signed_int(pb);
        let ra = self.int_rank(pa);
        let rb = self.int_rank(pb);
        if sa == sb {
            return if ra >= rb { pa } else { pb };
        }
        let (signed_t, signed_r, unsigned_t, unsigned_r) = if sa {
            (pa, ra, pb, rb)
        } else {
            (pb, rb, pa, ra)
        };
        if unsigned_r >= signed_r {
            return unsigned_t;
        }
        if self.sizeof(signed_t).unwrap_or(0) > self.sizeof(unsigned_t).unwrap_or(0) {
            return signed_t;
        }
        self.unsigned_counterpart(signed_t)
    }

    pub fn unsigned_counterpart(&self, id: TypeId) -> TypeId {
        match self.get(id).kind {
            CTypeKind::Char | CTypeKind::SChar | CTypeKind::UChar => Self::UCHAR,
            CTypeKind::Short | CTypeKind::UShort => Self::USHORT,
            CTypeKind::Int | CTypeKind::UInt => Self::UINT,
            CTypeKind::Long | CTypeKind::ULong => Self::ULONG,
            CTypeKind::LLong | CTypeKind::ULLong => Self::ULLONG,
            CTypeKind::Int128 | CTypeKind::UInt128 => Self::UINT128,
            _ => id,
        }
    }

    /// ISO C11 §6.2.7 type compatibility check.
    pub fn types_compatible(&self, a: TypeId, b: TypeId) -> bool {
        self.types_compatible_inner(a, b, true)
    }

    fn types_compatible_inner(&self, a: TypeId, b: TypeId, check_top_quals: bool) -> bool {
        if a == b {
            return true;
        }
        let ta = self.get(a);
        let tb = self.get(b);
        if check_top_quals
            && (ta.is_const != tb.is_const
                || ta.is_volatile != tb.is_volatile
                || ta.is_restrict != tb.is_restrict
                || ta.is_atomic != tb.is_atomic)
        {
            return false;
        }
        match (&ta.kind, &tb.kind) {
            (CTypeKind::Ptr(pa), CTypeKind::Ptr(pb)) => self.types_compatible(*pa, *pb),
            (CTypeKind::Array { elem: ea, len: la }, CTypeKind::Array { elem: eb, len: lb }) => {
                self.types_compatible(*ea, *eb) && (la.is_none() || lb.is_none() || la == lb)
            }
            (
                CTypeKind::Func {
                    ret: ra,
                    params: pa,
                    variadic: va,
                },
                CTypeKind::Func {
                    ret: rb,
                    params: pb,
                    variadic: vb,
                },
            ) => {
                va == vb
                    && pa.len() == pb.len()
                    && self.types_compatible(*ra, *rb)
                    // ISO C11 §6.7.6.3p15: top-level qualifiers on function parameters are ignored.
                    && pa
                        .iter()
                        .zip(pb.iter())
                        .all(|(x, y)| self.types_compatible_inner(*x, *y, false))
            }
            (CTypeKind::Record(ra), CTypeKind::Record(rb)) => ra == rb,
            (CTypeKind::Enum(ea), CTypeKind::Enum(eb)) => ea == eb,
            _ => !check_top_quals && ta.kind == tb.kind,
        }
    }

    /// Maps GCC `__attribute__((mode(MODE)))` onto the target-appropriate primitive type.
    pub fn apply_mode_attr(&self, base: TypeId, mode: &str) -> Option<TypeId> {
        let unsigned = self.is_int(base) && !self.is_signed_int(base);
        let norm = mode.trim_matches('_');
        let ty = match norm {
            "QI" | "byte" => {
                if unsigned {
                    Self::UCHAR
                } else {
                    Self::SCHAR
                }
            }
            "HI" => {
                if unsigned {
                    Self::USHORT
                } else {
                    Self::SHORT
                }
            }
            "SI" => {
                if unsigned {
                    Self::UINT
                } else {
                    Self::INT
                }
            }
            "DI" => {
                if unsigned {
                    Self::ULLONG
                } else {
                    Self::LLONG
                }
            }
            "TI" => {
                if unsigned {
                    Self::UINT128
                } else {
                    Self::INT128
                }
            }
            "word" | "pointer" => {
                if self.target.pointer_width >= 8 {
                    if unsigned { Self::ULONG } else { Self::LONG }
                } else if unsigned {
                    Self::UINT
                } else {
                    Self::INT
                }
            }
            "SF" => Self::FLOAT,
            "DF" => Self::DOUBLE,
            "TF" => Self::FLOAT128,
            "XF" => Self::LONG_DOUBLE,
            _ => return None,
        };
        Some(ty)
    }

    pub fn wchar_type(&self) -> TypeId {
        if self.short_wchar {
            Self::USHORT
        } else if self.target.is_linux() && self.target.arch == "aarch64" {
            Self::UINT
        } else {
            Self::INT
        }
    }
}
