//! ISO C++20/23 Abstract Syntax Tree (`SPEC-CPP-001`).

use super::lexer::{IntSuffix, Span};

// --- expr_kind ---
#[derive(Debug, Clone)]
pub enum ExprKind {
    IntLit {
        value: u128,
        suffix: IntSuffix,
    },
    FloatLit {
        value: f64,
        is_f32: bool,
    },
    BoolLit(bool),
    CharLit(i8),
    StrLit(Vec<u8>),
    Nullptr,
    This,
    Ident(QualifiedName),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    PostIncDec {
        is_inc: bool,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Assign {
        op: AssignOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Member {
        base: Box<Expr>,
        is_arrow: bool,
        name: String,
        template_args: Vec<TemplateArg>,
        member_span: Span,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    Cast {
        kind: CastKind,
        target: TypeExpr,
        expr: Box<Expr>,
    },
    Construct {
        ty: TypeExpr,
        args: Vec<Expr>,
        is_brace: bool,
    },
    InitList(Vec<Expr>),
    New {
        ty: TypeExpr,
        args: Vec<Expr>,
        is_array: bool,
        array_len: Option<Box<Expr>>,
    },
    Delete {
        expr: Box<Expr>,
        is_array: bool,
    },
    SizeofType(TypeExpr),
    SizeofExpr(Box<Expr>),
    Lambda {
        capture_default: CaptureDefault,
        captures: Vec<LambdaCapture>,
        params: Vec<ParamDecl>,
        ret_type: Option<TypeExpr>,
        body: Vec<Stmt>,
    },
    ThrowExpr(Option<Box<Expr>>),
}

// --- item ---
#[derive(Debug, Clone)]
pub enum Item {
    Namespace {
        name: Option<String>,
        /// C++ [namespace.def] `inline namespace`: its name is transparent
        /// for qualified lookup, so sema does NOT push it onto the
        /// namespace path (fixture case: libfmt's `inline namespace v11`).
        is_inline: bool,
        items: Vec<Item>,
        span: Span,
    },
    UsingNamespace {
        path: Vec<String>,
        span: Span,
    },
    UsingDecl {
        path: Vec<String>,
        span: Span,
    },
    UsingAlias {
        name: String,
        template_params: Vec<TemplateParam>,
        target: TypeExpr,
        span: Span,
    },
    Typedef {
        name: String,
        target: TypeExpr,
        span: Span,
    },
    Enum {
        name: String,
        is_class: bool,
        underlying: Option<TypeExpr>,
        variants: Vec<EnumVariant>,
        span: Span,
    },
    Class(ClassDecl),
    Function(FuncDecl),
    GlobalVar(Vec<VarDecl>),
    StaticAssert {
        cond: Expr,
        msg: Option<String>,
        span: Span,
    },
    ExternBlock {
        abi: String,
        items: Vec<Item>,
        span: Span,
    },
    Unsupported {
        feature: String,
        msg: String,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub struct RangeForDecl {
    pub ty: TypeExpr,
    pub names: Vec<(String, Span)>, // 1 for normal var, 2+ for structured binding
    pub is_structured: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct SwitchCase {
    pub label: Option<Expr>, // None = default
    pub stmts: Vec<Stmt>,
    pub has_fallthrough: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CatchClause {
    pub param: Option<(TypeExpr, Option<String>)>, // None = catch (...)
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Block(Vec<Stmt>, Span),
    VarDecl(Vec<VarDecl>, Span),
    StructuredBinding {
        is_const: bool,
        is_ref: bool,
        is_rval_ref: bool,
        names: Vec<(String, Span)>,
        init: Expr,
        span: Span,
    },
    Expr(Expr, Span),
    Return(Option<Expr>, Span),
    If {
        is_constexpr: bool,
        init: Option<Box<Stmt>>,
        cond: Expr,
        then_branch: Box<Stmt>,
        else_branch: Option<Box<Stmt>>,
        span: Span,
    },
    While {
        cond: Expr,
        body: Box<Stmt>,
        span: Span,
    },
    DoWhile {
        body: Box<Stmt>,
        cond: Expr,
        span: Span,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Box<Stmt>,
        span: Span,
    },
    RangeFor {
        decl: RangeForDecl,
        range: Expr,
        body: Box<Stmt>,
        span: Span,
    },
    Switch {
        cond: Expr,
        cases: Vec<SwitchCase>,
        span: Span,
    },
    Break(Span),
    Continue(Span),
    Try {
        try_body: Vec<Stmt>,
        catches: Vec<CatchClause>,
        span: Span,
    },
    Throw(Option<Expr>, Span),
    StaticAssert {
        cond: Expr,
        msg: Option<String>,
        span: Span,
    },
    LocalItem(Box<Item>),
    Fallthrough(Span),
    Unsupported {
        feature: String,
        msg: String,
        span: Span,
    },
    Empty(Span),
}

impl Stmt {
    pub fn span(&self) -> &Span {
        match self {
            Self::Block(_, s)
            | Self::VarDecl(_, s)
            | Self::StructuredBinding { span: s, .. }
            | Self::Expr(_, s)
            | Self::Return(_, s)
            | Self::If { span: s, .. }
            | Self::While { span: s, .. }
            | Self::DoWhile { span: s, .. }
            | Self::For { span: s, .. }
            | Self::RangeFor { span: s, .. }
            | Self::Switch { span: s, .. }
            | Self::Break(s)
            | Self::Continue(s)
            | Self::Try { span: s, .. }
            | Self::Throw(_, s)
            | Self::StaticAssert { span: s, .. }
            | Self::Fallthrough(s)
            | Self::Unsupported { span: s, .. }
            | Self::Empty(s) => s,
            Self::LocalItem(item) => item.span(),
        }
    }
}

impl Item {
    pub fn span(&self) -> &Span {
        match self {
            Self::Namespace { span, .. }
            | Self::UsingNamespace { span, .. }
            | Self::UsingDecl { span, .. }
            | Self::UsingAlias { span, .. }
            | Self::Typedef { span, .. }
            | Self::Enum { span, .. }
            | Self::StaticAssert { span, .. }
            | Self::ExternBlock { span, .. }
            | Self::Unsupported { span, .. } => span,
            Self::Class(c) => &c.span,
            Self::Function(f) => &f.span,
            Self::GlobalVar(vs) => vs.first().map(|v| &v.span).unwrap_or(&(0..0)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Pos,
    LogNot,
    BitNot,
    Deref,
    AddrOf,
    PreInc,
    PreDec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Shl,
    Shr,
    BitAnd,
    BitOr,
    BitXor,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    LogAnd,
    LogOr,
    Comma,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
    BitAndAssign,
    BitOrAssign,
    BitXorAssign,
    ShlAssign,
    ShrAssign,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastKind {
    Static,
    Const,
    Dynamic,
    Reinterpret,
    CStyle,
    Functional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureDefault {
    None,
    ByValue,
    ByRef,
}

#[derive(Debug, Clone)]
pub struct LambdaCapture {
    pub name: String,
    pub by_ref: bool,
    pub init: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

// --- translation_unit ---
#[derive(Debug, Clone)]
pub struct TranslationUnit {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Public,
    Protected,
    Private,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassKind {
    Class,
    Struct,
    Union,
}

#[derive(Debug, Clone)]
pub enum TemplateParam {
    Type {
        name: String,
        default: Option<TypeExpr>,
        span: Span,
    },
    NonType {
        ty: TypeExpr,
        name: String,
        default: Option<Expr>,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub enum TemplateArg {
    Type(TypeExpr),
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub struct QualifiedSeg {
    pub name: String,
    pub template_args: Vec<TemplateArg>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct QualifiedName {
    pub global: bool,
    pub segments: Vec<QualifiedSeg>,
    pub span: Span,
}

impl QualifiedName {
    pub fn simple(name: String, span: Span) -> Self {
        Self {
            global: false,
            segments: vec![QualifiedSeg {
                name,
                template_args: Vec::new(),
                span: span.clone(),
            }],
            span,
        }
    }

    pub fn last_name(&self) -> &str {
        self.segments.last().map(|s| s.name.as_str()).unwrap_or("")
    }
}

#[derive(Debug, Clone)]
pub enum TypeExprKind {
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
    Auto,
    Decltype(Box<Expr>),
    Named(QualifiedName),
    Pointer {
        pointee: Box<TypeExpr>,
    },
    LValueRef(Box<TypeExpr>),
    RValueRef(Box<TypeExpr>),
    Array {
        elem: Box<TypeExpr>,
        len: Option<Box<Expr>>,
    },
    FuncPtr {
        ret: Box<TypeExpr>,
        params: Vec<TypeExpr>,
    },
}

#[derive(Debug, Clone)]
pub struct TypeExpr {
    pub kind: TypeExprKind,
    pub is_const: bool,
    pub is_volatile: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub value: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct BaseSpec {
    pub access: Access,
    pub is_virtual: bool,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Subscript,
    Call,
    Arrow,
    Deref,
    Inc,
    Dec,
    Shl,
    Shr,
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
    ShlAssign,
    ShrAssign,
    BitAndAssign,
    BitOrAssign,
    BitXorAssign,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    LogNot,
    LogAnd,
    LogOr,
}

#[derive(Debug, Clone)]
pub enum FuncName {
    Ident(String),
    Constructor(String),
    Destructor(String),
    Operator(OpKind),
    Conversion(TypeExpr),
}

#[derive(Debug, Clone)]
pub struct ParamDecl {
    pub ty: TypeExpr,
    pub name: Option<String>,
    pub default: Option<Expr>,
    pub is_maybe_unused: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MemberInit {
    pub name: String,
    pub template_args: Vec<TemplateArg>,
    pub args: Vec<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum FuncBody {
    Block(Vec<Stmt>),
    DeclOnly,
    Defaulted,
    Deleted,
}

#[derive(Debug, Clone)]
pub struct FuncDecl {
    pub template_params: Vec<TemplateParam>,
    pub qualifier_path: Vec<QualifiedSeg>,
    pub name: FuncName,
    pub return_type: Option<TypeExpr>,
    pub params: Vec<ParamDecl>,
    pub is_const: bool,
    pub is_virtual: bool,
    pub is_override: bool,
    pub is_final: bool,
    pub is_pure_virtual: bool,
    pub is_static: bool,
    pub is_inline: bool,
    pub is_constexpr: bool,
    pub is_explicit: bool,
    pub is_noexcept: bool,
    pub is_extern_c: bool,
    pub ctor_inits: Vec<MemberInit>,
    pub body: FuncBody,
    pub name_span: Span,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VarDecl {
    pub ty: TypeExpr,
    pub name: String,
    pub init: Option<VarInit>,
    pub is_static: bool,
    pub is_extern: bool,
    pub is_constexpr: bool,
    pub is_mutable: bool,
    pub is_maybe_unused: bool,
    pub span: Span,
    pub name_span: Span,
}

#[derive(Debug, Clone)]
pub enum VarInit {
    Assign(Expr),
    Direct(Vec<Expr>),
    Brace(Vec<Expr>),
}

#[derive(Debug, Clone)]
pub enum ClassMember {
    Field {
        decl: VarDecl,
        access: Access,
    },
    Method {
        func: FuncDecl,
        access: Access,
    },
    NestedItem {
        item: Box<Item>,
        access: Access,
    },
    Friend {
        class_name: String,
        span: Span,
    },
    /// `friend RTy name(params);` inside a class body ([namespace.memdef]p3).
    /// Parsed as a real declaration and registered in the enclosing namespace
    /// so later unqualified calls resolve (early-visibility approximation).
    FriendFunction {
        func: FuncDecl,
        access: Access,
    },
}

#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub kind: ClassKind,
    pub name: String,
    pub template_params: Vec<TemplateParam>,
    pub partial_spec_args: Option<Vec<TemplateArg>>,
    pub is_final: bool,
    pub bases: Vec<BaseSpec>,
    pub members: Vec<ClassMember>,
    pub is_forward_decl: bool,
    pub span: Span,
    pub name_span: Span,
}
