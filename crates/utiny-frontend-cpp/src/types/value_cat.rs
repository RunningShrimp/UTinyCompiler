use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueCat {
    LValue,
    XValue,
    PRValue,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CppType {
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
    LongLong,
    ULongLong,
    Float,
    Double,
    NullptrT,
    Pointer {
        pointee: Box<CppType>,
        is_const: bool,
    },
    LValueRef {
        inner: Box<CppType>,
        is_const: bool,
    },
    RValueRef {
        inner: Box<CppType>,
        is_const: bool,
    },
    Array {
        elem: Box<CppType>,
        len: u64,
    },
    Enum(String),
    Class(String),
    FuncPtr {
        params: Vec<CppType>,
        ret: Box<CppType>,
    },
    Closure {
        id: usize,
        params: Vec<CppType>,
        ret: Box<CppType>,
    },
    InitList(Box<CppType>),
    Error,
}

impl CppType {
    pub fn is_int(&self) -> bool {
        matches!(
            self,
            Self::Bool
                | Self::Char
                | Self::SChar
                | Self::UChar
                | Self::Short
                | Self::UShort
                | Self::Int
                | Self::UInt
                | Self::Long
                | Self::ULong
                | Self::LongLong
                | Self::ULongLong
        )
    }

    pub fn is_signed_int(&self) -> bool {
        matches!(
            self,
            Self::Char | Self::SChar | Self::Short | Self::Int | Self::Long | Self::LongLong
        )
    }

    pub fn is_unsigned_int(&self) -> bool {
        matches!(
            self,
            Self::UChar | Self::UShort | Self::UInt | Self::ULong | Self::ULongLong
        )
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Self::Float | Self::Double)
    }

    pub fn is_arithmetic(&self) -> bool {
        self.is_int() || self.is_float()
    }

    pub fn int_rank(&self) -> u8 {
        match self {
            Self::Bool => 1,
            Self::Char | Self::SChar | Self::UChar => 2,
            Self::Short | Self::UShort => 3,
            Self::Int | Self::UInt => 4,
            Self::Long | Self::ULong => 5,
            Self::LongLong | Self::ULongLong => 6,
            _ => 0,
        }
    }

    pub fn bit_width(&self) -> u8 {
        match self {
            Self::Bool => 1,
            Self::Char | Self::SChar | Self::UChar => 8,
            Self::Short | Self::UShort => 16,
            Self::Int | Self::UInt | Self::Float => 32,
            Self::Long | Self::ULong | Self::LongLong | Self::ULongLong | Self::Double => 64,
            _ => 64,
        }
    }

    pub fn strip_ref(&self) -> &CppType {
        match self {
            Self::LValueRef { inner, .. } | Self::RValueRef { inner, .. } => inner,
            other => other,
        }
    }

    pub fn is_const_ref(&self) -> bool {
        matches!(
            self,
            Self::LValueRef { is_const: true, .. } | Self::RValueRef { is_const: true, .. }
        )
    }

    pub fn is_ref(&self) -> bool {
        matches!(self, Self::LValueRef { .. } | Self::RValueRef { .. })
    }

    pub fn ptr_to(ty: CppType, is_const: bool) -> CppType {
        CppType::Pointer {
            pointee: Box::new(ty),
            is_const,
        }
    }

    pub fn const_char_ptr() -> CppType {
        CppType::Pointer {
            pointee: Box::new(CppType::Char),
            is_const: true,
        }
    }

    pub fn display(&self) -> String {
        match self {
            Self::Void => "void".to_owned(),
            Self::Bool => "bool".to_owned(),
            Self::Char => "char".to_owned(),
            Self::SChar => "signed char".to_owned(),
            Self::UChar => "unsigned char".to_owned(),
            Self::Short => "short".to_owned(),
            Self::UShort => "unsigned short".to_owned(),
            Self::Int => "int".to_owned(),
            Self::UInt => "unsigned int".to_owned(),
            Self::Long => "long".to_owned(),
            Self::ULong => "unsigned long".to_owned(),
            Self::LongLong => "long long".to_owned(),
            Self::ULongLong => "unsigned long long".to_owned(),
            Self::Float => "float".to_owned(),
            Self::Double => "double".to_owned(),
            Self::NullptrT => "std::nullptr_t".to_owned(),
            Self::Pointer { pointee, is_const } => {
                if *is_const {
                    format!("const {}*", pointee.display())
                } else {
                    format!("{}*", pointee.display())
                }
            }
            Self::LValueRef { inner, is_const } => {
                if *is_const {
                    format!("const {}&", inner.display())
                } else {
                    format!("{}&", inner.display())
                }
            }
            Self::RValueRef { inner, is_const } => {
                if *is_const {
                    format!("const {}&&", inner.display())
                } else {
                    format!("{}&&", inner.display())
                }
            }
            Self::Array { elem, len } => format!("{}[{len}]", elem.display()),
            Self::Enum(n) | Self::Class(n) => n.clone(),
            Self::FuncPtr { params, ret } => {
                let ps: Vec<String> = params.iter().map(CppType::display).collect();
                format!("{} (*)({})", ret.display(), ps.join(", "))
            }
            Self::Closure { params, ret, .. } => {
                let ps: Vec<String> = params.iter().map(CppType::display).collect();
                format!("lambda({}) -> {}", ps.join(", "), ret.display())
            }
            Self::InitList(t) => format!("std::initializer_list<{}>", t.display()),
            Self::Error => "<error>".to_owned(),
        }
    }

    pub fn mangle(&self) -> String {
        match self {
            Self::Void => "v".to_owned(),
            Self::Bool => "b".to_owned(),
            Self::Char => "c".to_owned(),
            Self::SChar => "a".to_owned(),
            Self::UChar => "h".to_owned(),
            Self::Short => "s".to_owned(),
            Self::UShort => "t".to_owned(),
            Self::Int => "i".to_owned(),
            Self::UInt => "j".to_owned(),
            Self::Long => "l".to_owned(),
            Self::ULong => "m".to_owned(),
            Self::LongLong => "x".to_owned(),
            Self::ULongLong => "y".to_owned(),
            Self::Float => "f".to_owned(),
            Self::Double => "d".to_owned(),
            Self::NullptrT => "Dn".to_owned(),
            Self::Pointer { pointee, is_const } => {
                if *is_const {
                    format!("PK{}", pointee.mangle())
                } else {
                    format!("P{}", pointee.mangle())
                }
            }
            Self::LValueRef { inner, is_const } => {
                if *is_const {
                    format!("RK{}", inner.mangle())
                } else {
                    format!("R{}", inner.mangle())
                }
            }
            Self::RValueRef { inner, is_const } => {
                if *is_const {
                    format!("OK{}", inner.mangle())
                } else {
                    format!("O{}", inner.mangle())
                }
            }
            Self::Array { elem, len } => format!("A{len}_{}", elem.mangle()),
            Self::Enum(n) | Self::Class(n) => mangle_qualified_ident(n),
            Self::FuncPtr { params, ret } => {
                let mut s = format!("PF{}", ret.mangle());
                if params.is_empty() {
                    s.push('v');
                } else {
                    for p in params {
                        s.push_str(&p.mangle());
                    }
                }
                s.push('E');
                s
            }
            Self::Closure { id, .. } => format!("Ul{id}_E"),
            Self::InitList(t) => format!("Iil{}E", t.mangle()),
            Self::Error => "e".to_owned(),
        }
    }
}

pub fn mangle_qualified_ident(name: &str) -> String {
    let parts: Vec<&str> = name.split("::").filter(|s| !s.is_empty()).collect();
    if parts.len() == 1 {
        let seg = sanitize_mangle_seg(parts[0]);
        format!("{}{seg}", seg.len())
    } else {
        let mut out = String::from("N");
        for p in parts {
            let seg = sanitize_mangle_seg(p);
            out.push_str(&format!("{}{seg}", seg.len()));
        }
        out.push('E');
        out
    }
}
