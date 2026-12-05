use super::*;

impl Ty {
    pub fn display_in(&self, prog: &CheckedCrate) -> String {
        match self {
            Self::Unit => "()".to_owned(),
            Self::Never => "!".to_owned(),
            Self::Bool => "bool".to_owned(),
            Self::Char => "char".to_owned(),
            Self::Int(k) => k.as_str().to_owned(),
            Self::IntVar => "{integer}".to_owned(),
            Self::Float(k) => k.as_str().to_owned(),
            Self::FloatVar => "{float}".to_owned(),
            Self::Str => "str".to_owned(),
            Self::String => "String".to_owned(),
            Self::Ref {
                mutable,
                lifetime,
                inner,
            } => {
                let lt = lifetime
                    .as_deref()
                    .map(|l| format!("'{l} "))
                    .unwrap_or_default();
                let m = if *mutable { "mut " } else { "" };
                format!("&{lt}{m}{}", inner.display_in(prog))
            }
            Self::Array { elem, len } => format!("[{}; {len}]", elem.display_in(prog)),
            Self::Slice(e) => format!("[{}]", e.display_in(prog)),
            Self::Tuple(es) => {
                let parts: Vec<String> = es.iter().map(|t| t.display_in(prog)).collect();
                format!("({})", parts.join(", "))
            }
            Self::Struct { id, args } => {
                let name = prog.structs.get(*id).map_or("struct", |s| s.name.as_str());
                format_generic_name(name, args, prog)
            }
            Self::Enum { id, args } => {
                let name = prog.enums.get(*id).map_or("enum", |e| e.name.as_str());
                format_generic_name(name, args, prog)
            }
            Self::Box(t) => format!("Box<{}>", t.display_in(prog)),
            Self::Rc(t) => format!("Rc<{}>", t.display_in(prog)),
            Self::RefCell(t) => format!("RefCell<{}>", t.display_in(prog)),
            Self::RefGuard { mutable, elem } => {
                let kind = if *mutable { "RefMut" } else { "Ref" };
                format!("{kind}<{}>", elem.display_in(prog))
            }
            Self::Vec(t) => format!("Vec<{}>", t.display_in(prog)),
            Self::BTreeMap(k, v) => {
                format!("BTreeMap<{}, {}>", k.display_in(prog), v.display_in(prog))
            }
            Self::HashMap(k, v) => {
                format!("HashMap<{}, {}>", k.display_in(prog), v.display_in(prog))
            }
            Self::MapEntry { key, val, .. } => {
                format!("Entry<{}, {}>", key.display_in(prog), val.display_in(prog))
            }
            Self::Option(t) => format!("Option<{}>", t.display_in(prog)),
            Self::Result(t, e) => {
                format!("Result<{}, {}>", t.display_in(prog), e.display_in(prog))
            }
            Self::Range { elem, inclusive } => {
                let op = if *inclusive {
                    "RangeInclusive"
                } else {
                    "Range"
                };
                format!("{op}<{}>", elem.display_in(prog))
            }
            Self::DynTrait { trait_id, args } => {
                let name = prog
                    .traits
                    .get(*trait_id)
                    .map_or("Trait", |t| t.name.as_str());
                format!("dyn {}", format_generic_name(name, args, prog))
            }
            Self::FnPtr { params, ret } => {
                let ps: Vec<String> = params.iter().map(|t| t.display_in(prog)).collect();
                format!("fn({}) -> {}", ps.join(", "), ret.display_in(prog))
            }
            Self::Closure { params, ret, .. } => {
                let ps: Vec<String> = params.iter().map(|t| t.display_in(prog)).collect();
                format!("|{}| -> {}", ps.join(", "), ret.display_in(prog))
            }
            Self::Iter { item, .. } => format!("Iterator<Item = {}>", item.display_in(prog)),
            Self::Formatter => "fmt::Formatter".to_owned(),
            Self::TypeParam(n) => n.clone(),
            Self::AssocType { base, name } => format!("{}::{name}", base.display_in(prog)),
            Self::Infer => "_".to_owned(),
            Self::Error => "{error}".to_owned(),
        }
    }
}

pub(super) fn format_generic_name(name: &str, args: &[Ty], prog: &CheckedCrate) -> String {
    if args.is_empty() {
        name.to_owned()
    } else {
        let a: Vec<String> = args.iter().map(|t| t.display_in(prog)).collect();
        format!("{name}<{}>", a.join(", "))
    }
}

impl fmt::Display for IntKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct StructFieldInfo {
    pub name: String,
    pub vis: Visibility,
    pub ty: Ty,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub id: StructId,
    pub name: String,
    pub module: ModPath,
    pub vis: Visibility,
    pub type_params: Vec<String>,
    pub is_tuple: bool,
    pub is_unit: bool,
    pub fields: Vec<StructFieldInfo>,
    pub derives: BTreeSet<String>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct EnumVariantInfo {
    pub name: String,
    pub tag: u32,
    pub is_tuple: bool,
    pub is_struct: bool,
    pub fields: Vec<(String, Ty)>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub id: EnumId,
    pub name: String,
    pub module: ModPath,
    pub vis: Visibility,
    pub type_params: Vec<String>,
    pub variants: Vec<EnumVariantInfo>,
    pub derives: BTreeSet<String>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct TraitMethodSig {
    pub name: String,
    pub has_self: bool,
    pub self_mut: bool,
    pub self_by_value: bool,
    pub param_tys: Vec<Ty>, // excluding self
    pub ret_ty: Ty,
    pub default_body: Option<Block>,
    pub ast_fn: FnItem,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct TraitDef {
    pub id: TraitId,
    pub name: String,
    pub module: ModPath,
    pub vis: Visibility,
    pub type_params: Vec<String>,
    pub supertraits: Vec<(TraitId, SourceSpan)>,
    pub assoc_types: Vec<(String, SourceSpan)>,
    pub methods: Vec<TraitMethodSig>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct TraitBoundInfo {
    pub type_param: String,
    pub trait_name: String,
    pub trait_id: Option<TraitId>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct FnDef {
    pub id: FnId,
    pub name: String,
    pub qualified_name: String,
    pub module: ModPath,
    pub vis: Visibility,
    pub owner_impl: Option<ImplId>,
    pub owner_self_ty: Option<Ty>,
    pub owner_trait_id: Option<TraitId>,
    pub type_params: Vec<String>,
    pub lifetime_params: Vec<(String, Vec<String>, SourceSpan)>,
    pub trait_bounds: Vec<TraitBoundInfo>,
    pub has_self: bool,
    pub self_mut: bool,
    pub self_by_value: bool,
    pub param_names: Vec<String>,
    pub param_muts: Vec<bool>,
    pub param_tys: Vec<Ty>,
    pub param_spans: Vec<SourceSpan>,
    pub ret_ty: Ty,
    pub ret_span: Option<SourceSpan>,
    pub sig_span: SourceSpan,
    pub span: SourceSpan,
    pub body: Option<Block>,
    pub ast_params: Vec<Pattern>,
    pub generics: Generics,
}

#[derive(Debug, Clone)]
pub struct ImplDef {
    pub id: ImplId,
    pub module: ModPath,
    pub type_params: Vec<String>,
    pub trait_bounds: Vec<TraitBoundInfo>,
    pub trait_id: Option<TraitId>,
    pub trait_name: Option<String>,
    pub self_ty: Ty,
    pub assoc_types: BTreeMap<String, Ty>,
    pub methods: BTreeMap<String, FnId>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct ConstDef {
    pub name: String,
    pub module: ModPath,
    pub vis: Visibility,
    pub ty: Ty,
    pub expr: Option<Expr>,
    pub int_val: Option<i128>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct UseBinding {
    pub local_name: String,
    pub target_path: Vec<String>,
    pub is_pub: bool,
    pub is_glob: bool,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, Default)]
pub struct ModuleScope {
    pub path: ModPath,
    pub file: String,
    pub vis: Visibility,
    pub span: Option<SourceSpan>,
    pub children: BTreeMap<String, ModPath>,
    pub fns: BTreeMap<String, FnId>,
    pub structs: BTreeMap<String, StructId>,
    pub enums: BTreeMap<String, EnumId>,
    pub traits: BTreeMap<String, TraitId>,
    pub consts: BTreeMap<String, usize>,
    pub type_aliases: BTreeMap<String, (Visibility, TypeExpr, SourceSpan)>,
    pub uses: Vec<UseBinding>,
}
