use super::*;

#[derive(Debug, Clone)]
pub struct TypeExpr {
    pub kind: TypeExprKind,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub enum TypeExprKind {
    Unit,
    Never,
    Infer,
    Path(TypePath),
    Ref {
        lifetime: Option<String>,
        mutable: bool,
        inner: Box<TypeExpr>,
    },
    RawPtr {
        mutable: bool,
        inner: Box<TypeExpr>,
    },
    Slice(Box<TypeExpr>),
    Array {
        elem: Box<TypeExpr>,
        len: Box<Expr>,
    },
    Tuple(Vec<TypeExpr>),
    DynTrait(Vec<TypeBound>),
    ImplTrait(Vec<TypeBound>),
    FnPtr {
        params: Vec<TypeExpr>,
        ret: Option<Box<TypeExpr>>,
    },
    QualifiedAssoc {
        self_ty: Box<TypeExpr>,
        trait_path: TypePath,
        assoc_name: String,
    },
}

#[derive(Debug, Clone)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub enum PatternKind {
    Wildcard,
    Rest,
    Binding {
        by_ref: bool,
        mutable: bool,
        mut_span: Option<SourceSpan>,
        name: String,
        subpat: Option<Box<Pattern>>,
    },
    Lit(LitExpr),
    Range {
        start: Option<LitExpr>,
        end: Option<LitExpr>,
        inclusive: bool,
    },
    Ref {
        mutable: bool,
        inner: Box<Pattern>,
    },
    Tuple(Vec<Pattern>),
    Slice(Vec<Pattern>),
    Path(Vec<String>),
    TupleStruct {
        path: Vec<String>,
        fields: Vec<Pattern>,
    },
    Struct {
        path: Vec<String>,
        fields: Vec<FieldPattern>,
        has_rest: bool,
    },
    Or(Vec<Pattern>),
}

#[derive(Debug, Clone)]
pub struct FieldPattern {
    pub name: String,
    pub pat: Pattern,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum StmtKind {
    Let {
        pat: Pattern,
        ty: Option<TypeExpr>,
        init: Option<Expr>,
        else_block: Option<Block>,
    },
    Item(Box<Item>),
    Expr {
        expr: Expr,
        has_semi: bool,
    },
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: SourceSpan,
    pub origin: Option<Arc<MacroOrigin>>,
}

#[derive(Debug, Clone)]
pub enum LitExpr {
    Bool(bool),
    Int { value: i128, suffix: Option<String> },
    Float { bits: u64, suffix: Option<String> },
    Char(char),
    Byte(u8),
    Str(String),
    ByteStr(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    And,
    Or,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    Deref,
}
