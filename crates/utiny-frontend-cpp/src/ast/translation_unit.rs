use super::*;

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
