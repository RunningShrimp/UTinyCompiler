use super::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};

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
}
