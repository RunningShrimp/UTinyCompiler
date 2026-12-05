use super::*;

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
