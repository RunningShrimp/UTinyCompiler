use super::*;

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
