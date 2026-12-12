use super::*;

#[derive(Debug, Clone)]
pub struct ParsedModule {
    pub module_id: String,
    pub file: String,
    pub is_pkg_init: bool,
    pub ast: PyModule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PyType {
    Any,
    None,
    Bool,
    Int,
    Float,
    Complex,
    Str,
    Bytes,
    List(Box<PyType>),
    Dict(Box<PyType>, Box<PyType>),
    Set(Box<PyType>),
    Tuple(Vec<PyType>, bool),
    Callable,
    Union(Vec<PyType>),
    Class(String),
    Error,
}

impl PyType {
    pub fn display(&self) -> String {
        match self {
            Self::Any => "Any".to_owned(),
            Self::None => "None".to_owned(),
            Self::Bool => "bool".to_owned(),
            Self::Int => "int".to_owned(),
            Self::Float => "float".to_owned(),
            Self::Complex => "complex".to_owned(),
            Self::Str => "str".to_owned(),
            Self::Bytes => "bytes".to_owned(),
            Self::List(t) => format!("list[{}]", t.display()),
            Self::Dict(k, v) => format!("dict[{}, {}]", k.display(), v.display()),
            Self::Set(t) => format!("set[{}]", t.display()),
            Self::Tuple(ts, variadic) => {
                if ts.is_empty() {
                    "tuple[()]".to_owned()
                } else if *variadic && ts.len() == 1 {
                    format!("tuple[{}, ...]", ts[0].display())
                } else {
                    let s: Vec<String> = ts.iter().map(Self::display).collect();
                    format!("tuple[{}]", s.join(", "))
                }
            }
            Self::Callable => "Callable".to_owned(),
            Self::Union(ms) => {
                let s: Vec<String> = ms.iter().map(Self::display).collect();
                s.join(" | ")
            }
            Self::Class(name) => name.clone(),
            Self::Error => "<error>".to_owned(),
        }
    }

    pub fn allows_none(&self) -> bool {
        match self {
            Self::Any | Self::None | Self::Error => true,
            Self::Union(ms) => ms.iter().any(Self::allows_none),
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FuncSig {
    pub name: String,
    pub file: String,
    pub span: Span,
    pub posonly_count: usize,
    pub pos_params: Vec<(String, PyType, bool)>, // (name, ann_ty, has_default)
    pub kwonly_params: Vec<(String, PyType, bool)>,
    pub has_vararg: bool,
    pub has_kwarg: bool,
    pub return_type: PyType,
    pub is_decorated: bool,
    pub is_generator: bool,
}

#[derive(Debug, Clone)]
pub struct ClassMeta {
    pub qualname: String,
    pub module_id: String,
    pub file: String,
    pub span: Span,
    pub bases: Vec<String>,
    pub mro: Vec<String>,
    pub fields: BTreeMap<String, PyType>,
    pub methods: BTreeMap<String, FuncSig>,
    pub is_protocol: bool,
}

#[derive(Debug, Clone)]
pub struct CheckOutput {
    pub import_order: Vec<String>,
    pub needed_stdlib: BTreeSet<String>,
    pub classes: BTreeMap<String, ClassMeta>,
    pub resolved_imports: BTreeMap<String, BTreeMap<String, String>>, // mod_id -> local_alias -> target_mod
}

#[derive(Debug, Clone)]
pub(super) struct VarBinding {
    pub(super) ty: PyType,
    pub(super) annotated: bool,
    pub(super) decl_span: Span,
    pub(super) ann_span: Option<Span>,
    pub(super) reads: usize,
    pub(super) is_param: bool,
    pub(super) is_import: bool,
    pub(super) const_seq_len: Option<(usize, Span)>,
    pub(super) mutated: bool,
}

#[derive(Debug, Clone)]
pub(super) struct Scope {
    pub(super) kind: ScopeKind,
    pub(super) bindings: BTreeMap<String, VarBinding>,
    pub(super) globals: BTreeSet<String>,
    pub(super) nonlocals: BTreeSet<String>,
    pub(super) all_assigned: BTreeSet<String>,
    pub(super) type_params: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScopeKind {
    Module,
    Class,
    Function,
}

#[derive(Debug, Clone)]
pub(super) struct FuncContext {
    pub(super) return_type: PyType,
    pub(super) return_span: Option<Span>,
    pub(super) is_generator: bool,
    pub(super) in_try_catches: Vec<BTreeSet<String>>,
}

pub(super) const UNSUPPORTED_BUILTINS: &[&str] = &["eval", "exec", "compile", "__import__", "open"];
