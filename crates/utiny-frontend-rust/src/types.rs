//! Semantic type system, symbol tables, and resolved HIR shared by `sema`, `borrowck`, and `lower`.

use super::ast::{Block, Expr, FnItem, Generics, Pattern, TypeExpr, Visibility};
use super::lexer::MacroOrigin;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};

// --- attach_macro_origin_fn ---
pub fn attach_macro_origin(diag: &mut Diagnostic, origin: &Option<Arc<MacroOrigin>>) {
    if let Some(orig) = origin {
        if !diag
            .related
            .iter()
            .any(|r| r.kind.as_deref() == Some("macro_expansion"))
        {
            diag.related.push(
                RelatedSpan::new(
                    orig.def_span.file.clone(),
                    orig.def_span.start,
                    orig.def_span.end,
                    format!("in expansion of macro `{}`", orig.macro_name),
                )
                .with_kind("macro_expansion"),
            );
        }
    }
}

pub fn is_visible_from(def_mod: &[String], vis: &Visibility, access_mod: &[String]) -> bool {
    match vis {
        Visibility::Pub => true,
        Visibility::PubCrate => def_mod.first() == access_mod.first(),
        Visibility::PubSuper => {
            let parent = if def_mod.len() > 1 {
                &def_mod[..def_mod.len() - 1]
            } else {
                def_mod
            };
            access_mod.starts_with(parent)
        }
        Visibility::Private | Visibility::PubSelf => access_mod.starts_with(def_mod),
        Visibility::PubIn(scope) => access_mod.starts_with(scope.as_slice()),
    }
}

// --- checked_crate ---
/// Complete checked program produced by `sema.rs` and consumed by `borrowck.rs` and `lower.rs`.
#[derive(Debug, Clone, Default)]
pub struct CheckedCrate {
    pub modules: BTreeMap<ModPath, ModuleScope>,
    pub structs: Vec<StructDef>,
    pub enums: Vec<EnumDef>,
    pub traits: Vec<TraitDef>,
    pub impls: Vec<ImplDef>,
    pub fns: Vec<FnDef>,
    pub consts: Vec<ConstDef>,
    pub main_fn: Option<FnId>,
    /// Resolved types keyed by `(file, start, end)` for expressions (for borrowck & lower).
    pub expr_types: BTreeMap<(String, usize, usize), Ty>,
    /// Resolved callee for every call / method-call / ctor expression span.
    pub calls: BTreeMap<(String, usize, usize), Callee>,
    /// Resolved types of pattern bindings keyed by pattern span.
    pub bind_types: BTreeMap<(String, usize, usize), Ty>,
    /// Implicit conversions to apply after evaluating the expression at this span
    /// (deref coercion `&String -> &str` or unsizing `&Rect -> &dyn Shape`).
    pub coercions: BTreeMap<(String, usize, usize), (Ty, Ty)>,
    /// Concrete monomorphized function instantiations `(FnId, Vec<Ty>)` in deterministic order.
    pub mono_requests: BTreeSet<(FnId, Vec<Ty>)>,
    /// `(TraitId, concrete_ty)` pairs coerced to `dyn Trait` requiring `ITableDef`.
    pub dyn_coercions: BTreeSet<(TraitId, Ty)>,
    /// Known `Drop` impls: `StructId/EnumId -> FnId` of `Drop::drop`.
    pub drop_impls_struct: BTreeMap<StructId, FnId>,
    pub drop_impls_enum: BTreeMap<EnumId, FnId>,
    /// Known `Display` impls: `StructId/EnumId -> FnId` of `Display::fmt`.
    pub display_impls_struct: BTreeMap<StructId, FnId>,
    pub display_impls_enum: BTreeMap<EnumId, FnId>,
}

impl CheckedCrate {
    pub fn is_copy(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Unit
            | Ty::Never
            | Ty::Bool
            | Ty::Char
            | Ty::Int(_)
            | Ty::IntVar
            | Ty::Float(_)
            | Ty::FloatVar
            | Ty::FnPtr { .. }
            | Ty::Error
            | Ty::Infer => true,
            Ty::Ref { mutable: false, .. } => true,
            Ty::Ref { mutable: true, .. } => false,
            Ty::Tuple(ts) => ts.iter().all(|t| self.is_copy(t)),
            Ty::Array { elem, .. } => self.is_copy(elem),
            Ty::Option(t) => self.is_copy(t),
            Ty::Result(t, e) => self.is_copy(t) && self.is_copy(e),
            Ty::Struct { id, .. } => {
                if self.drop_impls_struct.contains_key(id) {
                    return false;
                }
                if let Some(s) = self.structs.get(*id) {
                    if s.derives.contains("Copy") {
                        return true;
                    }
                    // Also check explicit `impl Copy for S`
                    self.impls.iter().any(|imp| {
                        imp.trait_name.as_deref() == Some("Copy")
                            && matches!(imp.self_ty, Ty::Struct { id: sid, .. } if sid == *id)
                    })
                } else {
                    false
                }
            }
            Ty::Enum { id, .. } => {
                if self.drop_impls_enum.contains_key(id) {
                    return false;
                }
                if let Some(e) = self.enums.get(*id) {
                    if e.derives.contains("Copy") {
                        return true;
                    }
                    self.impls.iter().any(|imp| {
                        imp.trait_name.as_deref() == Some("Copy")
                            && matches!(imp.self_ty, Ty::Enum { id: eid, .. } if eid == *id)
                    })
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    pub fn is_cloneable(&self, ty: &Ty) -> bool {
        if self.is_copy(ty) {
            return true;
        }
        match ty {
            Ty::String
            | Ty::Vec(_)
            | Ty::Box(_)
            | Ty::Rc(_)
            | Ty::BTreeMap(_, _)
            | Ty::HashMap(_, _) => true,
            Ty::Option(t) => self.is_cloneable(t),
            Ty::Result(t, e) => self.is_cloneable(t) && self.is_cloneable(e),
            Ty::Tuple(ts) => ts.iter().all(|t| self.is_cloneable(t)),
            Ty::Struct { id, .. } => self.structs.get(*id).is_some_and(|s| {
                s.derives.contains("Clone")
                    || self.impls.iter().any(|imp| {
                        imp.trait_name.as_deref() == Some("Clone")
                            && matches!(imp.self_ty, Ty::Struct { id: sid, .. } if sid == *id)
                    })
            }),
            Ty::Enum { id, .. } => self.enums.get(*id).is_some_and(|e| {
                e.derives.contains("Clone")
                    || self.impls.iter().any(|imp| {
                        imp.trait_name.as_deref() == Some("Clone")
                            && matches!(imp.self_ty, Ty::Enum { id: eid, .. } if eid == *id)
                    })
            }),
            _ => false,
        }
    }

    pub fn needs_drop(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Box(_) | Ty::Rc(_) | Ty::RefGuard { .. } => true,
            Ty::Struct { id, args } => {
                if self.drop_impls_struct.contains_key(id) {
                    return true;
                }
                if let Some(s) = self.structs.get(*id) {
                    let subst = make_subst(&s.type_params, args);
                    s.fields
                        .iter()
                        .any(|f| self.needs_drop(&f.ty.subst(&subst)))
                } else {
                    false
                }
            }
            Ty::Enum { id, args } => {
                if self.drop_impls_enum.contains_key(id) {
                    return true;
                }
                if let Some(e) = self.enums.get(*id) {
                    let subst = make_subst(&e.type_params, args);
                    e.variants.iter().any(|v| {
                        v.fields
                            .iter()
                            .any(|(_, ft)| self.needs_drop(&ft.subst(&subst)))
                    })
                } else {
                    false
                }
            }
            Ty::Tuple(ts) => ts.iter().any(|t| self.needs_drop(t)),
            Ty::Option(t) => self.needs_drop(t),
            Ty::Result(t, e) => self.needs_drop(t) || self.needs_drop(e),
            _ => false,
        }
    }

    pub fn implements_trait_name(&self, ty: &Ty, trait_name: &str) -> bool {
        let base = ty.resolve_defaults().strip_lifetimes();
        match trait_name {
            "Copy" => self.is_copy(&base),
            "Clone" => self.is_cloneable(&base),
            "Default" => match &base {
                Ty::Unit
                | Ty::Bool
                | Ty::Char
                | Ty::Int(_)
                | Ty::IntVar
                | Ty::Float(_)
                | Ty::FloatVar
                | Ty::String
                | Ty::Vec(_)
                | Ty::Option(_)
                | Ty::BTreeMap(_, _)
                | Ty::HashMap(_, _) => true,
                Ty::Tuple(ts) => ts.iter().all(|t| self.implements_trait_name(t, "Default")),
                Ty::Struct { id, .. } => self.structs.get(*id).is_some_and(|s| {
                    s.derives.contains("Default") || self.has_explicit_trait_impl(&base, "Default")
                }),
                _ => self.has_explicit_trait_impl(&base, "Default"),
            },
            "PartialEq" | "Eq" => match &base {
                Ty::Unit | Ty::Bool | Ty::Char | Ty::Int(_) | Ty::IntVar | Ty::Str | Ty::String => {
                    true
                }
                Ty::Float(_) | Ty::FloatVar => trait_name == "PartialEq",
                Ty::Ref { inner, .. } => self.implements_trait_name(inner, trait_name),
                Ty::Vec(t) | Ty::Slice(t) | Ty::Option(t) | Ty::Box(t) | Ty::Rc(t) => {
                    self.implements_trait_name(t, trait_name)
                }
                Ty::Result(t, e) => {
                    self.implements_trait_name(t, trait_name)
                        && self.implements_trait_name(e, trait_name)
                }
                Ty::Tuple(ts) => ts.iter().all(|t| self.implements_trait_name(t, trait_name)),
                Ty::Struct { id, .. } => self.structs.get(*id).is_some_and(|s| {
                    s.derives.contains(trait_name)
                        || (trait_name == "PartialEq" && s.derives.contains("Eq"))
                        || self.has_explicit_trait_impl(&base, trait_name)
                }),
                Ty::Enum { id, .. } => self.enums.get(*id).is_some_and(|e| {
                    e.derives.contains(trait_name)
                        || (trait_name == "PartialEq" && e.derives.contains("Eq"))
                        || self.has_explicit_trait_impl(&base, trait_name)
                }),
                _ => self.has_explicit_trait_impl(&base, trait_name),
            },
            "PartialOrd" | "Ord" => match &base {
                Ty::Unit | Ty::Bool | Ty::Char | Ty::Int(_) | Ty::IntVar | Ty::Str | Ty::String => {
                    true
                }
                Ty::Float(_) | Ty::FloatVar => trait_name == "PartialOrd",
                Ty::Ref { inner, .. } => self.implements_trait_name(inner, trait_name),
                Ty::Tuple(ts) => ts.iter().all(|t| self.implements_trait_name(t, trait_name)),
                Ty::Struct { id, .. } => self.structs.get(*id).is_some_and(|s| {
                    s.derives.contains(trait_name)
                        || (trait_name == "PartialOrd" && s.derives.contains("Ord"))
                        || self.has_explicit_trait_impl(&base, trait_name)
                }),
                Ty::Enum { id, .. } => self.enums.get(*id).is_some_and(|e| {
                    e.derives.contains(trait_name)
                        || (trait_name == "PartialOrd" && e.derives.contains("Ord"))
                        || self.has_explicit_trait_impl(&base, trait_name)
                }),
                _ => self.has_explicit_trait_impl(&base, trait_name),
            },
            "Debug" => match &base {
                Ty::Unit
                | Ty::Bool
                | Ty::Char
                | Ty::Int(_)
                | Ty::IntVar
                | Ty::Float(_)
                | Ty::FloatVar
                | Ty::Str
                | Ty::String
                | Ty::Vec(_)
                | Ty::Slice(_)
                | Ty::Array { .. }
                | Ty::Option(_)
                | Ty::Result(_, _)
                | Ty::BTreeMap(_, _)
                | Ty::HashMap(_, _)
                | Ty::Box(_)
                | Ty::Rc(_)
                | Ty::RefCell(_)
                | Ty::Tuple(_) => true,
                Ty::Ref { inner, .. } => self.implements_trait_name(inner, "Debug"),
                Ty::Struct { id, .. } => self.structs.get(*id).is_some_and(|s| {
                    s.derives.contains("Debug") || self.has_explicit_trait_impl(&base, "Debug")
                }),
                Ty::Enum { id, .. } => self.enums.get(*id).is_some_and(|e| {
                    e.derives.contains("Debug") || self.has_explicit_trait_impl(&base, "Debug")
                }),
                _ => self.has_explicit_trait_impl(&base, "Debug"),
            },
            "Display" => match &base {
                Ty::Bool
                | Ty::Char
                | Ty::Int(_)
                | Ty::IntVar
                | Ty::Float(_)
                | Ty::FloatVar
                | Ty::Str
                | Ty::String => true,
                Ty::Ref { inner, .. } => self.implements_trait_name(inner, "Display"),
                _ => self.has_explicit_trait_impl(&base, "Display"),
            },
            "Iterator" => {
                matches!(base, Ty::Iter { .. }) || self.has_explicit_trait_impl(&base, "Iterator")
            }
            "Send" | "Sync" | "Sized" => true,
            _ => self.has_explicit_trait_impl(&base, trait_name),
        }
    }
}

// --- display_in ---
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

fn format_generic_name(name: &str, args: &[Ty], prog: &CheckedCrate) -> String {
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

// --- implements_trait_id ---
impl CheckedCrate {
    pub fn implements_trait_id(&self, ty: &Ty, trait_id: TraitId) -> bool {
        let base = ty.resolve_defaults().strip_lifetimes();
        if let Ty::DynTrait { trait_id: dt, .. } = base {
            if dt == trait_id {
                return true;
            }
            if let Some(tdef) = self.traits.get(dt) {
                return tdef.supertraits.iter().any(|(st, _)| *st == trait_id);
            }
        }
        if let Ty::Ref { inner, .. } | Ty::Box(inner) = &base {
            if let Ty::DynTrait { trait_id: dt, .. } = inner.as_ref() {
                if *dt == trait_id {
                    return true;
                }
            }
        }
        self.impls.iter().any(|imp| {
            imp.trait_id == Some(trait_id)
                && ty_matches_impl_self(&base, &imp.self_ty, &imp.type_params)
        })
    }

    fn has_explicit_trait_impl(&self, ty: &Ty, trait_name: &str) -> bool {
        self.impls.iter().any(|imp| {
            imp.trait_name.as_deref() == Some(trait_name)
                && ty_matches_impl_self(ty, &imp.self_ty, &imp.type_params)
        })
    }

    pub fn lookup_assoc_type(&self, ty: &Ty, assoc_name: &str) -> Option<Ty> {
        let base = ty.resolve_defaults().strip_lifetimes();
        for imp in &self.impls {
            if ty_matches_impl_self(&base, &imp.self_ty, &imp.type_params) {
                if let Some(at) = imp.assoc_types.get(assoc_name) {
                    let mut subst = BTreeMap::new();
                    collect_type_bindings(&imp.self_ty, &base, &imp.type_params, &mut subst);
                    return Some(at.subst(&subst));
                }
            }
        }
        if let Ty::Iter { item, .. } = &base {
            if assoc_name == "Item" {
                return Some((**item).clone());
            }
        }
        None
    }

    pub fn find_trait_impl(&self, ty: &Ty, trait_id: TraitId) -> Option<&ImplDef> {
        let base = ty.resolve_defaults().strip_lifetimes();
        self.impls.iter().find(|imp| {
            imp.trait_id == Some(trait_id)
                && ty_matches_impl_self(&base, &imp.self_ty, &imp.type_params)
        })
    }

    pub fn record_expr_type(&mut self, span: &SourceSpan, ty: Ty) {
        self.expr_types
            .insert((span.file.clone(), span.start, span.end), ty);
    }

    pub fn get_expr_type(&self, span: &SourceSpan) -> Option<&Ty> {
        self.expr_types
            .get(&(span.file.clone(), span.start, span.end))
    }
}

/// Resolved callee for a call-like expression (function call, method call, assoc-fn, variant ctor).
#[derive(Debug, Clone)]
pub enum Callee {
    /// User function (possibly generic; `args` are the inferred type arguments).
    Fn { id: FnId, args: Vec<Ty> },
    /// Static trait-impl method call; resolved to the concrete impl fn during lowering
    /// (post monomorphization substitution of `recv`).
    TraitMethod {
        trait_id: TraitId,
        method: String,
        recv: Ty,
    },
    /// Dynamic dispatch through a `dyn Trait` receiver (`ITableDef`/`CallInterfaceAt`).
    DynDispatch { trait_id: TraitId, method: String },
    /// Indirect call through a closure-typed value (`CallIndirectAt`).
    Closure { ty: Ty },
    /// Built-in virtual-stdlib operation lowered natively.
    Builtin(BuiltinMethod),
    /// Algebraic enum variant constructor (`Enum::Variant` / `Some` / `Ok` / `Err`).
    VariantCtor { enum_id: EnumId, variant_idx: usize },
    /// Tuple-struct constructor.
    StructCtor { struct_id: StructId },
}

/// Built-in virtual `core`/`std` methods & associated functions lowered natively by `lower.rs`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum BuiltinMethod {
    VecPush,
    VecPop,
    VecLen,
    VecGet,
    VecAsSlice,
    VecIter,
    SliceLen,
    SliceGet,
    SliceIter,
    SliceSwap,
    SliceGetMut,
    MapNew,
    MapInsert,
    MapGet,
    MapRemove,
    MapContainsKey,
    MapLen,
    MapIsEmpty,
    MapIter,
    MapEntry,
    EntryOrInsert,
    StrLen,
    StrIsEmpty,
    StrPush,
    StrPushStr,
    StrBytes,
    StrAsBytes,
    StrParse,
    StrCharAt,
    OptionUnwrap,
    OptionUnwrapOr,
    OptionIsSome,
    OptionIsNone,
    OptionAsRef,
    ResultUnwrap,
    ResultExpect,
    ResultIsOk,
    ResultIsErr,
    ResultAsRef,
    RcNew,
    RcClone,
    RcStrongCount,
    RefCellNew,
    RefCellBorrow,
    RefCellBorrowMut,
    BoxNew,
    MemDrop,
    CloneVal,
    RangeIter,
    StrNew,
    StrFrom,
    VecNew,
    VecWithCapacity,
    DefaultCtor,
    SomeCtor,
    NoneCtor,
    OkCtor,
    ErrCtor,
    StrChars,
    StrSplit,
    OptionMap,
    OptionAndThen,
    OptionUnwrapOrElse,
    OptionOkOr,
    OptionExpect,
    ResultMap,
    ResultMapErr,
    ResultAndThen,
    IterNext,
    IterMap,
    IterFilter,
    IterFilterMap,
    IterEnumerate,
    IterZip,
    IterTake,
    IterSkip,
    IterRev,
    IterCopied,
    IterFold,
    IterSum,
    IterProduct,
    IterAny,
    IterAll,
    IterFind,
    IterPosition,
    IterCount,
    IterCollect,
    CloneMethod,
    ToStringMethod,
    VecExtend,
    StrAsStr,
    SliceIsEmpty,
    MapKeys,
    MapValues,
}

pub fn make_subst(params: &[String], args: &[Ty]) -> BTreeMap<String, Ty> {
    let mut m = BTreeMap::new();
    for (p, a) in params.iter().zip(args) {
        m.insert(p.clone(), a.clone());
    }
    m
}

pub fn ty_matches_impl_self(concrete: &Ty, pattern: &Ty, type_params: &[String]) -> bool {
    let mut bindings = BTreeMap::new();
    collect_type_bindings(pattern, concrete, type_params, &mut bindings)
}

pub fn collect_type_bindings(
    pattern: &Ty,
    concrete: &Ty,
    type_params: &[String],
    out: &mut BTreeMap<String, Ty>,
) -> bool {
    match (pattern, concrete) {
        (Ty::TypeParam(name), c) if type_params.iter().any(|p| p == name) => {
            if let Some(existing) = out.get(name) {
                existing.strip_lifetimes() == c.strip_lifetimes()
            } else {
                out.insert(name.clone(), c.clone());
                true
            }
        }
        (Ty::Struct { id: id1, args: a1 }, Ty::Struct { id: id2, args: a2 }) => {
            id1 == id2
                && a1.len() == a2.len()
                && a1
                    .iter()
                    .zip(a2)
                    .all(|(p, c)| collect_type_bindings(p, c, type_params, out))
        }
        (Ty::Enum { id: id1, args: a1 }, Ty::Enum { id: id2, args: a2 }) => {
            id1 == id2
                && a1.len() == a2.len()
                && a1
                    .iter()
                    .zip(a2)
                    .all(|(p, c)| collect_type_bindings(p, c, type_params, out))
        }
        (Ty::Vec(p), Ty::Vec(c))
        | (Ty::Box(p), Ty::Box(c))
        | (Ty::Rc(p), Ty::Rc(c))
        | (Ty::RefCell(p), Ty::RefCell(c))
        | (Ty::Option(p), Ty::Option(c))
        | (Ty::Slice(p), Ty::Slice(c)) => collect_type_bindings(p, c, type_params, out),
        (Ty::Result(p1, p2), Ty::Result(c1, c2))
        | (Ty::BTreeMap(p1, p2), Ty::BTreeMap(c1, c2))
        | (Ty::HashMap(p1, p2), Ty::HashMap(c1, c2)) => {
            collect_type_bindings(p1, c1, type_params, out)
                && collect_type_bindings(p2, c2, type_params, out)
        }
        (
            Ty::Ref {
                mutable: m1,
                inner: i1,
                ..
            },
            Ty::Ref {
                mutable: m2,
                inner: i2,
                ..
            },
        ) => m1 == m2 && collect_type_bindings(i1, i2, type_params, out),
        (Ty::Tuple(p), Ty::Tuple(c)) => {
            p.len() == c.len()
                && p.iter()
                    .zip(c)
                    .all(|(a, b)| collect_type_bindings(a, b, type_params, out))
        }
        (a, b) => a.strip_lifetimes() == b.strip_lifetimes(),
    }
}

// --- mod_path ---
pub type ModPath = Vec<String>;

pub type StructId = usize;

pub type EnumId = usize;

pub type TraitId = usize;

pub type FnId = usize;

pub type ImplId = usize;

pub type VarId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IntKind {
    I8,
    I16,
    I32,
    I64,
    Isize,
    U8,
    U16,
    U32,
    U64,
    Usize,
}

impl IntKind {
    pub fn is_signed(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::Isize
        )
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "i8" => Self::I8,
            "i16" => Self::I16,
            "i32" => Self::I32,
            "i64" => Self::I64,
            "isize" => Self::Isize,
            "u8" => Self::U8,
            "u16" => Self::U16,
            "u32" => Self::U32,
            "u64" => Self::U64,
            "usize" => Self::Usize,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::Isize => "isize",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::Usize => "usize",
        }
    }

    pub fn min_value(self) -> i128 {
        match self {
            Self::I8 => i128::from(i8::MIN),
            Self::I16 => i128::from(i16::MIN),
            Self::I32 => i128::from(i32::MIN),
            Self::I64 | Self::Isize => i128::from(i64::MIN),
            Self::U8 | Self::U16 | Self::U32 | Self::U64 | Self::Usize => 0,
        }
    }

    pub fn max_value(self) -> i128 {
        match self {
            Self::I8 => i128::from(i8::MAX),
            Self::I16 => i128::from(i16::MAX),
            Self::I32 => i128::from(i32::MAX),
            Self::I64 | Self::Isize => i128::from(i64::MAX),
            Self::U8 => i128::from(u8::MAX),
            Self::U16 => i128::from(u16::MAX),
            Self::U32 => i128::from(u32::MAX),
            Self::U64 | Self::Usize => i128::from(u64::MAX),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FloatKind {
    F32,
    F64,
}

impl FloatKind {
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "f32" => Some(Self::F32),
            "f64" => Some(Self::F64),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ty {
    Unit,
    Never,
    Bool,
    Char,
    Int(IntKind),
    IntVar,
    Float(FloatKind),
    FloatVar,
    Str,
    String,
    Ref {
        mutable: bool,
        lifetime: Option<String>,
        inner: Box<Ty>,
    },
    Array {
        elem: Box<Ty>,
        len: usize,
    },
    Slice(Box<Ty>),
    Tuple(Vec<Ty>),
    Struct {
        id: StructId,
        args: Vec<Ty>,
    },
    Enum {
        id: EnumId,
        args: Vec<Ty>,
    },
    Box(Box<Ty>),
    Rc(Box<Ty>),
    RefCell(Box<Ty>),
    RefGuard {
        mutable: bool,
        elem: Box<Ty>,
    },
    Vec(Box<Ty>),
    BTreeMap(Box<Ty>, Box<Ty>),
    HashMap(Box<Ty>, Box<Ty>),
    MapEntry {
        is_btree: bool,
        key: Box<Ty>,
        val: Box<Ty>,
    },
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    Range {
        elem: Box<Ty>,
        inclusive: bool,
    },
    DynTrait {
        trait_id: TraitId,
        args: Vec<Ty>,
    },
    FnPtr {
        params: Vec<Ty>,
        ret: Box<Ty>,
    },
    Closure {
        params: Vec<Ty>,
        ret: Box<Ty>,
        is_move: bool,
    },
    Iter {
        item: Box<Ty>,
        kind: IterKind,
    },
    Formatter,
    TypeParam(String),
    AssocType {
        base: Box<Ty>,
        name: String,
    },
    Infer,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IterKind {
    SliceRef,
    SliceMut,
    VecOwned,
    StrChars,
    StrBytes,
    StrSplit,
    Range,
    MapEntries,
    MapKeys,
    MapValues,
    Peekable(Box<IterKind>),
    Adapter,
    Custom(StructId, Vec<Ty>),
}

// --- resolve_defaults ---
impl Ty {
    pub fn resolve_defaults(&self) -> Self {
        match self {
            Self::IntVar => Self::Int(IntKind::I32),
            Self::FloatVar => Self::Float(FloatKind::F64),
            Self::Ref {
                mutable,
                lifetime,
                inner,
            } => Self::Ref {
                mutable: *mutable,
                lifetime: lifetime.clone(),
                inner: Box::new(inner.resolve_defaults()),
            },
            Self::Array { elem, len } => Self::Array {
                elem: Box::new(elem.resolve_defaults()),
                len: *len,
            },
            Self::Slice(e) => Self::Slice(Box::new(e.resolve_defaults())),
            Self::Tuple(es) => Self::Tuple(es.iter().map(Self::resolve_defaults).collect()),
            Self::Struct { id, args } => Self::Struct {
                id: *id,
                args: args.iter().map(Self::resolve_defaults).collect(),
            },
            Self::Enum { id, args } => Self::Enum {
                id: *id,
                args: args.iter().map(Self::resolve_defaults).collect(),
            },
            Self::Box(t) => Self::Box(Box::new(t.resolve_defaults())),
            Self::Rc(t) => Self::Rc(Box::new(t.resolve_defaults())),
            Self::RefCell(t) => Self::RefCell(Box::new(t.resolve_defaults())),
            Self::RefGuard { mutable, elem } => Self::RefGuard {
                mutable: *mutable,
                elem: Box::new(elem.resolve_defaults()),
            },
            Self::Vec(t) => Self::Vec(Box::new(t.resolve_defaults())),
            Self::BTreeMap(k, v) => Self::BTreeMap(
                Box::new(k.resolve_defaults()),
                Box::new(v.resolve_defaults()),
            ),
            Self::HashMap(k, v) => Self::HashMap(
                Box::new(k.resolve_defaults()),
                Box::new(v.resolve_defaults()),
            ),
            Self::MapEntry { is_btree, key, val } => Self::MapEntry {
                is_btree: *is_btree,
                key: Box::new(key.resolve_defaults()),
                val: Box::new(val.resolve_defaults()),
            },
            Self::Option(t) => Self::Option(Box::new(t.resolve_defaults())),
            Self::Result(t, e) => Self::Result(
                Box::new(t.resolve_defaults()),
                Box::new(e.resolve_defaults()),
            ),
            Self::Range { elem, inclusive } => Self::Range {
                elem: Box::new(elem.resolve_defaults()),
                inclusive: *inclusive,
            },
            Self::DynTrait { trait_id, args } => Self::DynTrait {
                trait_id: *trait_id,
                args: args.iter().map(Self::resolve_defaults).collect(),
            },
            Self::FnPtr { params, ret } => Self::FnPtr {
                params: params.iter().map(Self::resolve_defaults).collect(),
                ret: Box::new(ret.resolve_defaults()),
            },
            Self::Closure {
                params,
                ret,
                is_move,
            } => Self::Closure {
                params: params.iter().map(Self::resolve_defaults).collect(),
                ret: Box::new(ret.resolve_defaults()),
                is_move: *is_move,
            },
            Self::Iter { item, kind } => Self::Iter {
                item: Box::new(item.resolve_defaults()),
                kind: kind.clone(),
            },
            other => other.clone(),
        }
    }

    pub fn strip_lifetimes(&self) -> Self {
        match self {
            Self::Ref { mutable, inner, .. } => Self::Ref {
                mutable: *mutable,
                lifetime: None,
                inner: Box::new(inner.strip_lifetimes()),
            },
            Self::Array { elem, len } => Self::Array {
                elem: Box::new(elem.strip_lifetimes()),
                len: *len,
            },
            Self::Slice(e) => Self::Slice(Box::new(e.strip_lifetimes())),
            Self::Tuple(es) => Self::Tuple(es.iter().map(Self::strip_lifetimes).collect()),
            Self::Struct { id, args } => Self::Struct {
                id: *id,
                args: args.iter().map(Self::strip_lifetimes).collect(),
            },
            Self::Enum { id, args } => Self::Enum {
                id: *id,
                args: args.iter().map(Self::strip_lifetimes).collect(),
            },
            Self::Box(t) => Self::Box(Box::new(t.strip_lifetimes())),
            Self::Rc(t) => Self::Rc(Box::new(t.strip_lifetimes())),
            Self::RefCell(t) => Self::RefCell(Box::new(t.strip_lifetimes())),
            Self::RefGuard { mutable, elem } => Self::RefGuard {
                mutable: *mutable,
                elem: Box::new(elem.strip_lifetimes()),
            },
            Self::Vec(t) => Self::Vec(Box::new(t.strip_lifetimes())),
            Self::BTreeMap(k, v) => {
                Self::BTreeMap(Box::new(k.strip_lifetimes()), Box::new(v.strip_lifetimes()))
            }
            Self::HashMap(k, v) => {
                Self::HashMap(Box::new(k.strip_lifetimes()), Box::new(v.strip_lifetimes()))
            }
            Self::Option(t) => Self::Option(Box::new(t.strip_lifetimes())),
            Self::Result(t, e) => {
                Self::Result(Box::new(t.strip_lifetimes()), Box::new(e.strip_lifetimes()))
            }
            Self::DynTrait { trait_id, args } => Self::DynTrait {
                trait_id: *trait_id,
                args: args.iter().map(Self::strip_lifetimes).collect(),
            },
            Self::FnPtr { params, ret } => Self::FnPtr {
                params: params.iter().map(Self::strip_lifetimes).collect(),
                ret: Box::new(ret.strip_lifetimes()),
            },
            Self::Closure {
                params,
                ret,
                is_move,
            } => Self::Closure {
                params: params.iter().map(Self::strip_lifetimes).collect(),
                ret: Box::new(ret.strip_lifetimes()),
                is_move: *is_move,
            },
            other => other.clone(),
        }
    }

    pub fn subst(&self, map: &BTreeMap<String, Ty>) -> Self {
        if map.is_empty() {
            return self.clone();
        }
        match self {
            Self::TypeParam(name) => map.get(name).cloned().unwrap_or_else(|| self.clone()),
            Self::Ref {
                mutable,
                lifetime,
                inner,
            } => Self::Ref {
                mutable: *mutable,
                lifetime: lifetime.clone(),
                inner: Box::new(inner.subst(map)),
            },
            Self::Array { elem, len } => Self::Array {
                elem: Box::new(elem.subst(map)),
                len: *len,
            },
            Self::Slice(e) => Self::Slice(Box::new(e.subst(map))),
            Self::Tuple(es) => Self::Tuple(es.iter().map(|t| t.subst(map)).collect()),
            Self::Struct { id, args } => Self::Struct {
                id: *id,
                args: args.iter().map(|t| t.subst(map)).collect(),
            },
            Self::Enum { id, args } => Self::Enum {
                id: *id,
                args: args.iter().map(|t| t.subst(map)).collect(),
            },
            Self::Box(t) => Self::Box(Box::new(t.subst(map))),
            Self::Rc(t) => Self::Rc(Box::new(t.subst(map))),
            Self::RefCell(t) => Self::RefCell(Box::new(t.subst(map))),
            Self::RefGuard { mutable, elem } => Self::RefGuard {
                mutable: *mutable,
                elem: Box::new(elem.subst(map)),
            },
            Self::Vec(t) => Self::Vec(Box::new(t.subst(map))),
            Self::BTreeMap(k, v) => Self::BTreeMap(Box::new(k.subst(map)), Box::new(v.subst(map))),
            Self::HashMap(k, v) => Self::HashMap(Box::new(k.subst(map)), Box::new(v.subst(map))),
            Self::Option(t) => Self::Option(Box::new(t.subst(map))),
            Self::Result(t, e) => Self::Result(Box::new(t.subst(map)), Box::new(e.subst(map))),
            Self::Range { elem, inclusive } => Self::Range {
                elem: Box::new(elem.subst(map)),
                inclusive: *inclusive,
            },
            Self::DynTrait { trait_id, args } => Self::DynTrait {
                trait_id: *trait_id,
                args: args.iter().map(|t| t.subst(map)).collect(),
            },
            Self::FnPtr { params, ret } => Self::FnPtr {
                params: params.iter().map(|t| t.subst(map)).collect(),
                ret: Box::new(ret.subst(map)),
            },
            Self::Closure {
                params,
                ret,
                is_move,
            } => Self::Closure {
                params: params.iter().map(|t| t.subst(map)).collect(),
                ret: Box::new(ret.subst(map)),
                is_move: *is_move,
            },
            Self::AssocType { base, name } => Self::AssocType {
                base: Box::new(base.subst(map)),
                name: name.clone(),
            },
            Self::Iter { item, kind } => Self::Iter {
                item: Box::new(item.subst(map)),
                kind: kind.clone(),
            },
            other => other.clone(),
        }
    }

    pub fn is_int(&self) -> bool {
        matches!(self, Self::Int(_) | Self::IntVar)
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Self::Float(_) | Self::FloatVar)
    }

    pub fn is_numeric(&self) -> bool {
        self.is_int() || self.is_float()
    }

    pub fn is_str_ref(&self) -> bool {
        matches!(self, Self::Ref { inner, .. } if matches!(inner.as_ref(), Self::Str))
    }

    pub fn is_ref(&self) -> bool {
        matches!(self, Self::Ref { .. })
    }

    pub fn contains_ref(&self) -> bool {
        match self {
            Self::Ref { .. } => true,
            Self::Tuple(ts) => ts.iter().any(Self::contains_ref),
            Self::Option(t) | Self::Box(t) | Self::Vec(t) | Self::Slice(t) => t.contains_ref(),
            Self::Result(t, e) => t.contains_ref() || e.contains_ref(),
            Self::Struct { args, .. } | Self::Enum { args, .. } => {
                args.iter().any(Self::contains_ref)
            }
            _ => false,
        }
    }
}
