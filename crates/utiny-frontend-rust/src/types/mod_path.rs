pub type ModPath = Vec<String>;

pub type StructId = usize;

pub type EnumId = usize;

pub type TraitId = usize;

pub type FnId = usize;

pub type ImplId = usize;

pub type VarId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IntKind {
    I8,
    I16,
    I32,
    I64,
    Isize,
    U8,
    U16,
    U32,
    U64,
    Usize,
}

impl IntKind {
    pub fn is_signed(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::Isize
        )
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "i8" => Self::I8,
            "i16" => Self::I16,
            "i32" => Self::I32,
            "i64" => Self::I64,
            "isize" => Self::Isize,
            "u8" => Self::U8,
            "u16" => Self::U16,
            "u32" => Self::U32,
            "u64" => Self::U64,
            "usize" => Self::Usize,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::Isize => "isize",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::Usize => "usize",
        }
    }

    pub fn min_value(self) -> i128 {
        match self {
            Self::I8 => i128::from(i8::MIN),
            Self::I16 => i128::from(i16::MIN),
            Self::I32 => i128::from(i32::MIN),
            Self::I64 | Self::Isize => i128::from(i64::MIN),
            Self::U8 | Self::U16 | Self::U32 | Self::U64 | Self::Usize => 0,
        }
    }

    pub fn max_value(self) -> i128 {
        match self {
            Self::I8 => i128::from(i8::MAX),
            Self::I16 => i128::from(i16::MAX),
            Self::I32 => i128::from(i32::MAX),
            Self::I64 | Self::Isize => i128::from(i64::MAX),
            Self::U8 => i128::from(u8::MAX),
            Self::U16 => i128::from(u16::MAX),
            Self::U32 => i128::from(u32::MAX),
            Self::U64 | Self::Usize => i128::from(u64::MAX),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FloatKind {
    F32,
    F64,
}

impl FloatKind {
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "f32" => Some(Self::F32),
            "f64" => Some(Self::F64),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ty {
    Unit,
    Never,
    Bool,
    Char,
    Int(IntKind),
    IntVar,
    Float(FloatKind),
    FloatVar,
    Str,
    String,
    Ref {
        mutable: bool,
        lifetime: Option<String>,
        inner: Box<Ty>,
    },
    Array {
        elem: Box<Ty>,
        len: usize,
    },
    Slice(Box<Ty>),
    Tuple(Vec<Ty>),
    Struct {
        id: StructId,
        args: Vec<Ty>,
    },
    Enum {
        id: EnumId,
        args: Vec<Ty>,
    },
    Box(Box<Ty>),
    Rc(Box<Ty>),
    RefCell(Box<Ty>),
    RefGuard {
        mutable: bool,
        elem: Box<Ty>,
    },
    Vec(Box<Ty>),
    BTreeMap(Box<Ty>, Box<Ty>),
    HashMap(Box<Ty>, Box<Ty>),
    MapEntry {
        is_btree: bool,
        key: Box<Ty>,
        val: Box<Ty>,
    },
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    Range {
        elem: Box<Ty>,
        inclusive: bool,
    },
    DynTrait {
        trait_id: TraitId,
        args: Vec<Ty>,
    },
    FnPtr {
        params: Vec<Ty>,
        ret: Box<Ty>,
    },
    Closure {
        params: Vec<Ty>,
        ret: Box<Ty>,
        is_move: bool,
    },
    Iter {
        item: Box<Ty>,
        kind: IterKind,
    },
    Formatter,
    TypeParam(String),
    AssocType {
        base: Box<Ty>,
        name: String,
    },
    Infer,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IterKind {
    SliceRef,
    SliceMut,
    VecOwned,
    StrChars,
    StrBytes,
    StrSplit,
    Range,
    MapEntries,
    MapKeys,
    MapValues,
    Peekable(Box<IterKind>),
    Adapter,
    Custom(StructId, Vec<Ty>),
}
