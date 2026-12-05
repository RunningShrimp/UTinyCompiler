use super::*;

pub(super) fn sanitize_mangle_seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
            out.push_str(&format!("{:02x}", ch as u32));
        }
    }
    out
}

pub fn mangle_function(
    qualified_name: &str,
    params: &[CppType],
    is_const_method: bool,
    is_extern_c: bool,
    is_internal: bool,
    tu_salt: &str,
) -> String {
    if qualified_name == "main" && params.is_empty() {
        return "main".to_owned();
    }
    if is_extern_c {
        return qualified_name
            .rsplit("::")
            .next()
            .unwrap_or(qualified_name)
            .to_owned();
    }
    let mut out = String::from("_Z");
    if is_internal {
        out.push('L');
        out.push_str(&sanitize_mangle_seg(tu_salt));
        out.push('_');
    }
    if is_const_method {
        out.push('K');
    }
    out.push_str(&mangle_qualified_ident(qualified_name));
    if params.is_empty() {
        out.push('v');
    } else {
        for p in params {
            out.push_str(&p.mangle());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StlKind {
    String,
    StringView,
    Vector(CppType),
    Array(CppType, u64),
    Map(CppType, CppType),
    UnorderedMap(CppType, CppType),
    Pair(CppType, CppType),
    Optional(CppType),
    UniquePtr(CppType),
    SharedPtr(CppType),
    OStream { is_err: bool },
    OStringStream,
    InitializerList(CppType),
    VectorIter(CppType),
    StringIter,
    ArrayIter(CppType, u64),
    MapIter(CppType, CppType),
    BackInsertIter(CppType),
    NulloptT,
}

#[derive(Debug, Clone)]
pub struct EnumInfo {
    pub qualified_name: String,
    pub is_class: bool,
    pub underlying: CppType,
    pub variants: BTreeMap<String, i64>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub name: String,
    pub ty: CppType,
    pub is_const: bool,
    pub is_static: bool,
    pub is_mutable: bool,
    pub access: Access,
    pub has_default_init: bool,
    pub default_init: Option<CheckedExpr>,
    pub field_idx: usize, // IR struct field index
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VTableSlot {
    pub slot_idx: usize,
    pub method_name: String,
    pub is_dtor: bool,
    pub param_types: Vec<CppType>,
    pub ret_type: CppType,
    pub is_const: bool,
    pub defining_class: String,
    pub impl_mangled: Option<String>, // None if pure virtual
    pub is_final: bool,
    pub decl_span: Span,
}

#[derive(Debug, Clone)]
pub struct MethodInfo {
    pub name: String,
    pub op_kind: Option<OpKind>,
    pub is_ctor: bool,
    pub is_dtor: bool,
    pub is_static: bool,
    pub is_const: bool,
    pub is_virtual: bool,
    pub is_pure_virtual: bool,
    pub is_final: bool,
    pub is_deleted: bool,
    pub is_defaulted: bool,
    pub is_explicit: bool,
    pub is_inline: bool,
    pub access: Access,
    pub params: Vec<CppType>,
    pub min_args: usize,
    pub default_args: Vec<Option<CheckedExpr>>,
    pub ret_type: CppType,
    pub mangled: String,
    pub display_sig: String,
    pub vtable_slot: Option<usize>,
    pub owner_class: String,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct BaseSubobject {
    pub base_class: String,
    pub access: Access,
    pub field_idx: usize, // IR struct field index inside derived class
    pub byte_offset: u64,
    pub vtable_slots: Vec<VTableSlot>,
}

#[derive(Debug, Clone)]
pub struct ClassInfo {
    pub qualified_name: String,
    pub is_final: bool,
    pub is_complete: bool,
    pub stl_kind: Option<StlKind>,
    pub bases: Vec<BaseSubobject>,
    pub all_ancestors: BTreeSet<String>,
    pub fields: Vec<FieldInfo>,
    pub methods: Vec<MethodInfo>,
    pub friends: BTreeSet<String>,
    pub is_polymorphic: bool,
    pub has_own_vptr: bool, // true if polymorphic and primary base doesn't already provide vptr at offset 0
    pub vtable: Vec<VTableSlot>,
    pub needs_dtor: bool,
    pub dtor_mangled: Option<String>,
    pub abstract_methods: Vec<(String, Span)>,
    pub span: Span,
}

impl ClassInfo {
    pub fn is_abstract(&self) -> bool {
        !self.abstract_methods.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct CheckedParam {
    pub name: String,
    pub ty: CppType,
    pub is_const: bool,
    pub is_this: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CheckedFunc {
    pub mangled: String,
    pub display_name: String,
    pub params: Vec<CheckedParam>,
    pub ret_type: CppType,
    pub is_public: bool,
    pub is_defined: bool,
    pub is_ctor: bool,
    pub is_dtor: bool,
    pub owner_class: Option<String>,
    pub ctor_base_inits: Vec<(String, Option<String>, Vec<CheckedExpr>)>, // (base_class, ctor_mangled, args)
    pub ctor_field_inits: Vec<(usize, CppType, CheckedExpr)>,
    pub dtor_field_dtors: Vec<(usize, CppType, String)>, // (field_idx, field_ty, dtor_mangled)
    pub dtor_base_dtors: Vec<(usize, String, String)>, // (base_field_idx, base_class, dtor_mangled)
    pub body: Vec<CheckedStmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CheckedLambda {
    pub id: usize,
    pub mangled: String,
    pub captures: Vec<(String, CppType, bool)>, // (name, ty, by_ref)
    pub params: Vec<CheckedParam>,
    pub ret_type: CppType,
    pub body: Vec<CheckedStmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CheckedUnit {
    pub file: String,
    pub classes: BTreeMap<String, ClassInfo>,
    pub enums: BTreeMap<String, EnumInfo>,
    pub functions: Vec<CheckedFunc>,
    pub lambdas: Vec<CheckedLambda>,
    pub static_vars: BTreeMap<String, (CppType, Option<CheckedExpr>)>,
    /// mangled name -> (param types, return type), for all known free functions
    pub extern_fns: BTreeMap<String, (Vec<CppType>, CppType)>,
}

#[derive(Debug, Clone)]
pub struct CheckedVarDecl {
    pub name: String,
    pub ty: CppType,
    pub is_const: bool,
    pub init: Option<CheckedVarInit>,
    pub dtor_mangled: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum CheckedVarInit {
    Expr(CheckedExpr),
    CtorCall {
        class_name: String,
        ctor_mangled: Option<String>,
        args: Vec<CheckedExpr>,
    },
    Aggregate(Vec<CheckedExpr>),
}
