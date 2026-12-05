use super::*;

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
