//! Canonical C++20/23 semantic types, class/vtable metadata, deterministic mangling,
//! and checked AST structures shared between `sema.rs` and `lower.rs` (`SPEC-CPP-001`).

use super::ast::{Access, AssignOp, BinOp, OpKind, UnaryOp};
use super::lexer::Span;
use std::collections::{BTreeMap, BTreeSet};

// --- checked_expr_kind ---
#[derive(Debug, Clone)]
pub enum CheckedExprKind {
    IntLit(i64),
    UIntLit(u64),
    FloatLit(f64),
    BoolLit(bool),
    CharLit(i8),
    StrLit(Vec<u8>),
    Nullptr,
    This,
    Var(String),
    StaticConst(i64),
    FuncRef(String),
    Unary {
        op: UnaryOp,
        expr: Box<CheckedExpr>,
    },
    PostIncDec {
        is_inc: bool,
        expr: Box<CheckedExpr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<CheckedExpr>,
        rhs: Box<CheckedExpr>,
    },
    Assign {
        op: AssignOp,
        lhs: Box<CheckedExpr>,
        rhs: Box<CheckedExpr>,
    },
    Ternary {
        cond: Box<CheckedExpr>,
        then_expr: Box<CheckedExpr>,
        else_expr: Box<CheckedExpr>,
    },
    CallDirect {
        mangled: String,
        args: Vec<CheckedExpr>,
    },
    CallVirtual {
        receiver: Box<CheckedExpr>,
        base_class: String,
        vtable_slot: usize,
        args: Vec<CheckedExpr>,
    },
    CallIndirect {
        callee: Box<CheckedExpr>,
        args: Vec<CheckedExpr>,
    },
    Construct {
        class_name: String,
        ctor_mangled: Option<String>,
        args: Vec<CheckedExpr>,
        is_aggregate: bool,
    },
    FieldAccess {
        base: Box<CheckedExpr>,
        is_arrow: bool,
        owner_class: String,
        field_idx: usize,
        base_path: Vec<usize>,
    },
    ArrayIndex {
        base: Box<CheckedExpr>,
        index: Box<CheckedExpr>,
    },
    Cast {
        expr: Box<CheckedExpr>,
        from: CppType,
        to: CppType,
    },
    DerivedToBasePtr {
        expr: Box<CheckedExpr>,
        base_path: Vec<usize>,
        target_ptr_ty: CppType,
    },
    NewObj {
        elem_ty: CppType,
        ctor_mangled: Option<String>,
        args: Vec<CheckedExpr>,
        array_len: Option<Box<CheckedExpr>>,
    },
    DeleteObj {
        expr: Box<CheckedExpr>,
        elem_ty: CppType,
        dtor_mangled: Option<String>,
        is_virtual_dtor: bool,
        is_array: bool,
    },
    MoveExpr(Box<CheckedExpr>),
    MakeLambda {
        lambda_id: usize,
        captures: Vec<(String, CppType, bool)>,
    },
    StlOp {
        op: StlCallOp,
        args: Vec<CheckedExpr>,
    },
    InitList(Vec<CheckedExpr>),
    OStreamRef {
        is_err: bool,
    },
    Endl,
    Error,
}

// --- checked_stmt ---
#[derive(Debug, Clone)]
pub enum CheckedStmt {
    Block(Vec<CheckedStmt>, Span),
    VarDecl(CheckedVarDecl),
    Expr(CheckedExpr, Span),
    Return(Option<CheckedExpr>, Span),
    If {
        cond: CheckedExpr,
        then_branch: Box<CheckedStmt>,
        else_branch: Option<Box<CheckedStmt>>,
        span: Span,
    },
    While {
        cond: CheckedExpr,
        body: Box<CheckedStmt>,
        span: Span,
    },
    DoWhile {
        body: Box<CheckedStmt>,
        cond: CheckedExpr,
        span: Span,
    },
    For {
        init: Option<Box<CheckedStmt>>,
        cond: Option<CheckedExpr>,
        step: Option<CheckedExpr>,
        body: Box<CheckedStmt>,
        span: Span,
    },
    Switch {
        cond: CheckedExpr,
        cases: Vec<CheckedSwitchCase>,
        span: Span,
    },
    Break(Span),
    Continue(Span),
    Try {
        try_body: Vec<CheckedStmt>,
        catches: Vec<CheckedCatch>,
        span: Span,
    },
    Throw {
        expr: Option<CheckedExpr>,
        span: Span,
    },
    Empty,
}

#[derive(Debug, Clone)]
pub struct CheckedSwitchCase {
    pub label: Option<i64>,
    pub stmts: Vec<CheckedStmt>,
}

#[derive(Debug, Clone)]
pub struct CheckedCatch {
    pub catch_ty: Option<CppType>, // None = catch (...)
    pub match_class: Option<String>,
    pub match_kind: Option<String>,
    pub var_name: Option<String>,
    pub by_ref: bool,
    pub body: Vec<CheckedStmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CheckedExpr {
    pub kind: CheckedExprKind,
    pub ty: CppType,
    pub cat: ValueCat,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StlCallOp {
    // std::string / std::string_view
    StrFromCStr,
    StrFromLiteral(Vec<u8>),
    StrSize,
    StrEmpty,
    StrPushBack,
    StrAppend,
    StrAppendCStr,
    StrSubstr,
    StrFind,
    StrRFind,
    StrCompare,
    StrCStr,
    StrIndex,
    StrConcat,
    StrEq,
    StrNe,
    StrLt,
    StrLe,
    StrGt,
    StrGe,
    StrClear,
    StrBegin,
    StrEnd,
    ToStringI64,
    ToStringU64,
    ToStringF64,
    Stoi,
    Stod,
    // std::vector<T>
    VecNew(CppType),
    VecPushBack(CppType),
    VecPopBack(CppType),
    VecSize(CppType),
    VecEmpty(CppType),
    VecCapacity(CppType),
    VecReserve(CppType),
    VecResize(CppType),
    VecClear(CppType),
    VecFront(CppType),
    VecBack(CppType),
    VecIndex(CppType),
    VecData(CppType),
    VecBegin(CppType),
    VecEnd(CppType),
    VecInsert(CppType),
    VecErase(CppType),
    // std::array<T, N>
    ArrSize(u64),
    ArrEmpty(u64),
    ArrIndex(CppType, u64),
    ArrFront(CppType, u64),
    ArrBack(CppType, u64),
    ArrFill(CppType, u64),
    ArrData(CppType, u64),
    ArrBegin(CppType, u64),
    ArrEnd(CppType, u64),
    // std::map<K, V> / std::unordered_map<K, V>
    MapNew(CppType, CppType),
    MapIndexGetOrInsert(CppType, CppType),
    MapAt(CppType, CppType),
    MapInsert(CppType, CppType),
    MapEmplace(CppType, CppType),
    MapContains(CppType, CppType),
    MapCount(CppType, CppType),
    MapErase(CppType, CppType),
    MapSize(CppType, CppType),
    MapEmpty(CppType, CppType),
    MapClear(CppType, CppType),
    MapFind(CppType, CppType),
    MapBegin(CppType, CppType),
    MapEnd(CppType, CppType),
    // std::pair<A, B>
    PairMake(CppType, CppType),
    // std::optional<T>
    OptNone(CppType),
    OptSome(CppType),
    OptHasValue(CppType),
    OptValue(CppType),
    OptValueOr(CppType),
    OptReset(CppType),
    // std::unique_ptr<T>
    UniqueNull(CppType),
    UniqueMake(CppType, Option<String>), // elem_ty, dtor_mangled
    UniqueGet(CppType),
    UniqueDeref(CppType), // operator* on unique_ptr: load the pointee value
    UniqueRelease(CppType),
    UniqueReset(CppType, Option<String>),
    UniqueBool(CppType),
    UniqueUpcast {
        from_elem: CppType,
        to_elem: CppType,
        base_field_path: Vec<usize>,
    },
    // std::shared_ptr<T> (ADR-017 Rc)
    SharedNull(CppType),
    SharedMake(CppType, Option<String>), // elem_ty, dtor_mangled
    SharedClone(CppType),
    SharedUseCount(CppType),
    SharedGet(CppType),
    SharedDeref(CppType), // operator* on shared_ptr: load the pointee value
    SharedReset(CppType),
    SharedBool(CppType),
    SharedUpcast {
        from_elem: CppType,
        to_elem: CppType,
        base_field_path: Vec<usize>,
    },
    // Iterators
    IterDeref(CppType),
    IterInc(CppType),
    IterDec(CppType),
    IterAdd(CppType),
    IterSub(CppType),
    IterEq(CppType),
    IterNe(CppType),
    IterLt(CppType),
    // <algorithm> & <numeric>
    AlgoSort(CppType),
    AlgoStableSort(CppType),
    AlgoReverse(CppType),
    AlgoFill(CppType),
    AlgoCopy(CppType),
    AlgoTransform(CppType),
    AlgoFind(CppType),
    AlgoFindIf(CppType),
    AlgoCount(CppType),
    AlgoCountIf(CppType),
    AlgoLowerBound(CppType),
    AlgoUpperBound(CppType),
    AlgoBinarySearch(CppType),
    AlgoAccumulate(CppType),
    AlgoMin(CppType),
    AlgoMax(CppType),
    AlgoClamp(CppType),
    AlgoSwap(CppType),
    // <iostream> & <sstream>
    StreamWrite {
        is_err: bool,
    },
    OStringStreamNew,
    OStringStreamWrite,
    OStringStreamStr,
    // <utility>
    BackInserter(CppType),
    BackInsertPush(CppType),
}

// --- sanitize_mangle_seg_fn ---
fn sanitize_mangle_seg(s: &str) -> String {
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

// --- value_cat ---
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
