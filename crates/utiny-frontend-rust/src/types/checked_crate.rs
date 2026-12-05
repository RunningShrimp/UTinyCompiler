use super::*;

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
