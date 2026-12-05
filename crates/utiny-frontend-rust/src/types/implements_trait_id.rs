use super::*;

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

    pub(super) fn has_explicit_trait_impl(&self, ty: &Ty, trait_name: &str) -> bool {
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
