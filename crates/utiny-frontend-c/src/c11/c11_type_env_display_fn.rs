//! I-04 集成棘轮拆分：`c11_type_env.rs` 合并 G1（属性保真）与 G3（块作用域
//! extern/typedef）后超过 300 行，将类型显示名渲染移入本文件；方法仍附着于
//! `C11TypeEnv` impl 块，外部调用路径不变。

use super::*;

impl C11TypeEnv {
    /// `offsetof(T, m)` as a compile-time constant (C11 7.19). Walks the
    pub(crate) fn display_name(&self, ty: &C11Type) -> String {
        match ty {
            C11Type::Void => "void".to_owned(),
            C11Type::Bool => "_Bool".to_owned(),
            C11Type::Char => "char".to_owned(),
            C11Type::SChar => "signed char".to_owned(),
            C11Type::UChar => "unsigned char".to_owned(),
            C11Type::Short => "short".to_owned(),
            C11Type::UShort => "unsigned short".to_owned(),
            C11Type::Int => "int".to_owned(),
            C11Type::UInt => "unsigned int".to_owned(),
            C11Type::Long => "long".to_owned(),
            C11Type::ULong => "unsigned long".to_owned(),
            C11Type::LongLong => "long long".to_owned(),
            C11Type::ULongLong => "unsigned long long".to_owned(),
            C11Type::Int128 => "__int128".to_owned(),
            C11Type::UInt128 => "unsigned __int128".to_owned(),
            C11Type::Float => "float".to_owned(),
            C11Type::Double => "double".to_owned(),
            C11Type::LongDouble => "long double".to_owned(),
            C11Type::FloatComplex => "float _Complex".to_owned(),
            C11Type::DoubleComplex => "double _Complex".to_owned(),
            C11Type::LongDoubleComplex => "long double _Complex".to_owned(),
            C11Type::Array(elem, len) => format!("{}[{len}]", self.display_name(elem)),
            C11Type::Vla(elem) => format!("{}[*]", self.display_name(elem)),
            C11Type::IncompleteArray(elem) => format!("{}[]", self.display_name(elem)),
            C11Type::Struct(id) => format!("struct {}", self.structs[*id].name),
            C11Type::Union(id) => format!("union {}", self.unions[*id].name),
            C11Type::Enum(id) => format!("enum {}", self.enums[*id].name),
            C11Type::Pointer { target, quals } => {
                let prefix = if quals.is_const { "const " } else { "" };
                format!("{prefix}{}*", self.display_name(target))
            }
            C11Type::FuncPtr {
                params,
                return_type,
                is_variadic,
            } => {
                let ps: Vec<String> = params.iter().map(|p| self.display_name(p)).collect();
                let tail = if *is_variadic { ", ..." } else { "" };
                format!(
                    "{} (*)({}{tail})",
                    self.display_name(return_type),
                    ps.join(", ")
                )
            }
            C11Type::Nullptr => "nullptr_t".to_owned(),
            C11Type::BitInt { bits, signed } => {
                if *signed {
                    format!("_BitInt({bits})")
                } else {
                    format!("unsigned _BitInt({bits})")
                }
            }
            C11Type::Aligned(inner, _) => self.display_name(inner),
            C11Type::Error => "<error>".to_owned(),
        }
    }
}
