//! Rust 2024 Abstract Syntax Tree (`rust2024/0.1`).

use super::lexer::{MacroOrigin, Token};
use std::sync::Arc;
use utiny_base::diagnostic::SourceSpan;

// --- crate_file ---
#[derive(Debug, Clone)]
pub struct CrateFile {
    pub file: String,
    pub inner_attrs: Vec<Attr>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub struct Attr {
    pub name: String,
    pub args: Vec<String>,
    pub raw_tokens: Vec<Token>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Visibility {
    #[default]
    Private,
    Pub,
    PubCrate,
    PubSuper,
    PubSelf,
    PubIn(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct GenericParam {
    pub kind: GenericParamKind,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub enum GenericParamKind {
    Lifetime {
        name: String,
        bounds: Vec<String>,
    },
    Type {
        name: String,
        bounds: Vec<TypeBound>,
        default: Option<TypeExpr>,
    },
    Const {
        name: String,
        ty: TypeExpr,
    },
}

#[derive(Debug, Clone)]
pub struct TypeBound {
    pub is_hrtb: bool,
    pub path: TypePath,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct WherePredicate {
    pub target_ty: TypeExpr,
    pub bounds: Vec<TypeBound>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct Generics {
    pub params: Vec<GenericParam>,
    pub where_clause: Vec<WherePredicate>,
}

impl Generics {
    pub fn empty() -> Self {
        Self {
            params: Vec::new(),
            where_clause: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub attrs: Vec<Attr>,
    pub vis: Visibility,
    pub kind: ItemKind,
    pub span: SourceSpan,
    pub origin: Option<Arc<MacroOrigin>>,
}

#[derive(Debug, Clone)]
pub enum ItemKind {
    Mod {
        name: String,
        items: Option<Vec<Item>>, // None = external file `mod foo;`
    },
    Use(UseTree),
    ExternCrate {
        name: String,
        alias: Option<String>,
    },
    Fn(FnItem),
    Struct(StructItem),
    Enum(EnumItem),
    Trait(TraitItem),
    Impl(ImplItem),
    TypeAlias {
        name: String,
        generics: Generics,
        ty: Option<TypeExpr>,
    },
    Const {
        name: String,
        ty: TypeExpr,
        expr: Option<Expr>,
    },
    Static {
        is_mut: bool,
        name: String,
        ty: TypeExpr,
        expr: Expr,
    },
    Unsupported {
        reason: String,
    },
}

#[derive(Debug, Clone)]
pub struct UseTree {
    pub prefix: Vec<String>,
    pub kind: UseTreeKind,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub enum UseTreeKind {
    Simple(Option<String>), // optional `as alias`
    Glob,
    Group(Vec<UseTree>),
}

#[derive(Debug, Clone)]
pub struct FnItem {
    pub name: String,
    pub is_const: bool,
    pub is_async: bool,
    pub is_unsafe: bool,
    pub is_extern: bool,
    pub generics: Generics,
    pub params: Vec<FnParam>,
    pub ret_ty: Option<TypeExpr>,
    pub body: Option<Block>,
    pub sig_span: SourceSpan,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct FnParam {
    pub pat: Pattern,
    pub ty: TypeExpr,
    pub is_self: bool,
    pub self_kind: Option<SelfKind>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfKind {
    Value { is_mut: bool },
    Ref { is_mut: bool },
}

#[derive(Debug, Clone)]
pub struct StructItem {
    pub name: String,
    pub generics: Generics,
    pub kind: StructKind,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub enum StructKind {
    Named(Vec<FieldDef>),
    Tuple(Vec<TupleFieldDef>),
    Unit,
}

#[derive(Debug, Clone)]
pub struct FieldDef {
    pub vis: Visibility,
    pub name: String,
    pub ty: TypeExpr,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct TupleFieldDef {
    pub vis: Visibility,
    pub ty: TypeExpr,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct EnumItem {
    pub name: String,
    pub generics: Generics,
    pub variants: Vec<VariantDef>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct VariantDef {
    pub name: String,
    pub kind: VariantKind,
    pub discriminant: Option<Expr>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub enum VariantKind {
    Unit,
    Tuple(Vec<TypeExpr>),
    Struct(Vec<FieldDef>),
}

#[derive(Debug, Clone)]
pub struct TraitItem {
    pub name: String,
    pub generics: Generics,
    pub supertraits: Vec<TypeBound>,
    pub assoc_types: Vec<AssocTypeDecl>,
    pub methods: Vec<FnItem>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct AssocTypeDecl {
    pub name: String,
    pub bounds: Vec<TypeBound>,
    pub default: Option<TypeExpr>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct ImplItem {
    pub generics: Generics,
    pub trait_ref: Option<TypePath>,
    pub self_ty: TypeExpr,
    pub items: Vec<ImplAssocItem>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub enum ImplAssocItem {
    Fn(FnItem, Visibility),
    TypeAlias {
        name: String,
        ty: TypeExpr,
        span: SourceSpan,
    },
    Const {
        name: String,
        ty: TypeExpr,
        expr: Expr,
        span: SourceSpan,
    },
}

#[derive(Debug, Clone)]
pub struct TypePath {
    pub segments: Vec<PathSegment>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct PathSegment {
    pub name: String,
    pub args: Vec<GenericArg>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub enum GenericArg {
    Lifetime(String),
    Type(TypeExpr),
    AssocBinding { name: String, ty: TypeExpr },
    Const(Expr),
}

// --- expr_kind ---
#[derive(Debug, Clone)]
pub enum ExprKind {
    Lit(LitExpr),
    Path {
        segments: Vec<PathSegment>,
    },
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    ArrayRepeat {
        elem: Box<Expr>,
        len: Box<Expr>,
    },
    StructLit {
        path: Vec<String>,
        fields: Vec<(String, Expr, SourceSpan)>,
        base: Option<Box<Expr>>,
    },
    Block {
        label: Option<String>,
        block: Block,
    },
    UnsafeBlock(Block),
    AsyncBlock(Block),
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Ref {
        mutable: bool,
        expr: Box<Expr>,
    },
    Assign {
        op: Option<BinOp>,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Cast {
        expr: Box<Expr>,
        ty: TypeExpr,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    MethodCall {
        receiver: Box<Expr>,
        method: String,
        turbofish: Vec<GenericArg>,
        args: Vec<Expr>,
        method_span: SourceSpan,
    },
    Field {
        receiver: Box<Expr>,
        field: String,
    },
    TupleIndex {
        receiver: Box<Expr>,
        index: usize,
    },
    Index {
        receiver: Box<Expr>,
        index: Box<Expr>,
    },
    Range {
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
        inclusive: bool,
    },
    Try(Box<Expr>),
    Await(Box<Expr>),
    If {
        cond: Box<Expr>,
        then_block: Block,
        else_branch: Option<Box<Expr>>,
    },
    IfLet {
        pat: Pattern,
        scrutinee: Box<Expr>,
        then_block: Block,
        else_branch: Option<Box<Expr>>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Loop {
        label: Option<String>,
        body: Block,
    },
    While {
        label: Option<String>,
        cond: Box<Expr>,
        body: Block,
    },
    WhileLet {
        label: Option<String>,
        pat: Pattern,
        scrutinee: Box<Expr>,
        body: Block,
    },
    For {
        label: Option<String>,
        pat: Pattern,
        iter: Box<Expr>,
        body: Block,
    },
    Break {
        label: Option<String>,
        value: Option<Box<Expr>>,
    },
    Continue {
        label: Option<String>,
    },
    Return(Option<Box<Expr>>),
    Closure {
        is_move: bool,
        params: Vec<(Pattern, Option<TypeExpr>, SourceSpan)>,
        ret_ty: Option<TypeExpr>,
        body: Box<Expr>,
    },
    MacroCall {
        name: String,
        args: Vec<Token>,
    },
    Error,
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pat: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: SourceSpan,
}

// --- type_expr ---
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
