use super::*;

pub const MAX_TEMPLATE_DEPTH: usize = 64;

pub(super) const MAX_CONSTEXPR_STEPS: usize = 2048;

#[derive(Debug, Clone)]
pub enum TemplateArgVal {
    Type(CppType),
    Int(i64),
}

impl TemplateArgVal {
    pub fn display(&self) -> String {
        match self {
            Self::Type(t) => t.display(),
            Self::Int(v) => v.to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct InstFrame {
    pub label: String,
    pub call_span: Span,
    pub def_span: Span,
}

#[derive(Debug, Clone)]
pub struct ClassTemplateDef {
    pub namespace: Vec<String>,
    pub decl: ClassDecl,
}

#[derive(Debug, Clone)]
pub struct FuncTemplateDef {
    pub namespace: Vec<String>,
    pub owner_class: Option<String>,
    pub decl: FuncDecl,
}

#[derive(Debug, Clone)]
pub struct AliasTemplateDef {
    pub namespace: Vec<String>,
    pub name: String,
    pub params: Vec<TemplateParam>,
    pub target: TypeExpr,
}

/// A queued free-function body: (qualified name, overload idx, namespace, template subst).
pub type PendingFreeBody = (String, usize, Vec<String>, BTreeMap<String, TemplateArgVal>);

/// A generic (auto-parameter) lambda whose body is re-checked per call-site
/// with concrete argument types (monomorphized like a template).
#[derive(Debug, Clone)]
pub struct GenericLambdaDef {
    pub captures: Vec<(String, CppType, bool)>,
    pub params: Vec<super::super::ast::ParamDecl>,
    pub ret_type: Option<TypeExpr>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FreeFuncInfo {
    pub qualified_name: String,
    pub simple_name: String,
    pub namespace: Vec<String>,
    pub op_kind: Option<OpKind>,
    pub params: Vec<CppType>,
    pub param_names: Vec<Option<String>>,
    pub param_maybe_unused: Vec<bool>,
    pub param_spans: Vec<Span>,
    pub min_args: usize,
    pub default_args: Vec<Option<Expr>>,
    pub ret_type: CppType,
    pub mangled: String,
    pub display_sig: String,
    pub is_defined: bool,
    pub is_inline: bool,
    pub is_static: bool,
    pub is_constexpr: bool,
    pub is_deleted: bool,
    pub is_extern_c: bool,
    pub is_public: bool,
    pub body_ast: Option<FuncDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct GlobalVarInfo {
    pub qualified_name: String,
    pub ty: CppType,
    pub raw_init: Option<crate::ast::VarInit>,
    pub init_expr: Option<crate::types::CheckedExpr>,
    pub is_const: bool,
    pub is_constexpr: bool,
    pub const_val: Option<ConstVal>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConstVal {
    Int(i64),
    UInt(u64),
    Float(f64),
    Bool(bool),
}

impl ConstVal {
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Self::Int(v) => Some(v),
            Self::UInt(v) => Some(v as i64),
            Self::Bool(b) => Some(i64::from(b)),
            Self::Float(_) => None,
        }
    }

    pub fn as_bool(&self) -> bool {
        match *self {
            Self::Bool(b) => b,
            Self::Int(v) => v != 0,
            Self::UInt(v) => v != 0,
            Self::Float(f) => f != 0.0,
        }
    }
}

pub struct PendingMethodBody {
    pub class_name: String,
    pub method_idx: usize,
    pub decl: FuncDecl,
    pub namespace: Vec<String>,
    pub tsubst: BTreeMap<String, TemplateArgVal>,
}

pub struct Sema<'a> {
    pub file: &'a str,
    pub bag: &'a mut DiagnosticBag,
    pub classes: BTreeMap<String, ClassInfo>,
    pub enums: BTreeMap<String, EnumInfo>,
    pub enum_consts: BTreeMap<String, (String, i64)>, // qualified or unscoped -> (enum_name, val)
    pub type_aliases: BTreeMap<String, CppType>,
    pub class_member_aliases: BTreeMap<String, CppType>, // "Class::alias" -> resolved type
    pub alias_templates: BTreeMap<String, AliasTemplateDef>,
    pub class_templates: BTreeMap<String, Vec<ClassTemplateDef>>, // primary + partial + full specs
    pub func_templates: BTreeMap<String, Vec<FuncTemplateDef>>,
    pub free_funcs: BTreeMap<String, Vec<FreeFuncInfo>>, // qualified_name -> overloads
    pub free_funcs_by_mangled: BTreeMap<String, (String, usize)>,
    pub global_vars: BTreeMap<String, GlobalVarInfo>,
    pub static_class_consts: BTreeMap<(String, String), ConstVal>,
    pub using_namespaces: Vec<Vec<String>>,
    pub using_decls: BTreeMap<String, String>, // short_name -> qualified_name
    pub checked_funcs: Vec<CheckedFunc>,
    pub checked_func_mangled: BTreeSet<String>,
    pub checked_lambdas: Vec<CheckedLambda>,
    pub pending_method_bodies: Vec<PendingMethodBody>,
    pub pending_free_bodies: Vec<PendingFreeBody>,
    pub current_ns: Vec<String>,
    pub current_class: Option<String>,
    pub current_tsubst: BTreeMap<String, TemplateArgVal>,
    pub inst_stack: Vec<InstFrame>,
    pub template_depth_hit: bool, // set once E-CPP-TEMPLATE-DEPTH fires; suppresses unwind cascade
    pub instantiated_classes: BTreeSet<String>,
    /// [temp.local] injected-class-name memo: one Class resolution per
    /// (bare name, current specialization) pair — keeps the body re-check
    /// fixpoint from re-entering resolve cycles on the same pair.
    pub icn_memo: BTreeSet<(String, String)>,
    pub instantiated_fn_templates: BTreeMap<String, String>, // key -> mangled
    pub generic_lambdas: BTreeMap<usize, GenericLambdaDef>,
    pub generic_lambda_inst: BTreeMap<String, usize>, // "id:t1,t2" -> instantiated lambda id
    pub next_lambda_id: usize,
    pub next_anon_ns_id: usize,
    pub in_anon_ns: bool,
    pub active_ns_stack: Vec<Vec<String>>,
    /// R2-01/R2-02 gates fire only during the single top-level item walk:
    /// Stmt::LocalItem replays collect_item on function-local items whose
    /// trailing variables arrive as Item::GlobalVar, and that replay must
    /// not re-trigger the file-scope verdicts.
    pub collecting_toplevel: bool,
}

pub fn check_unit(file: &str, tu: &TranslationUnit, bag: &mut DiagnosticBag) -> CheckedUnit {
    let mut sema = Sema::new(file, bag);
    sema.register_builtin_stl();
    sema.collecting_toplevel = true;
    sema.collect_items(&tu.items);
    sema.collecting_toplevel = false;
    super::super::check::check_all_bodies(&mut sema);
    super::super::check::check_global_inits(&mut sema);
    sema.into_checked_unit()
}

impl<'a> Sema<'a> {
    fn new(file: &'a str, bag: &'a mut DiagnosticBag) -> Self {
        Self {
            file,
            bag,
            classes: BTreeMap::new(),
            enums: BTreeMap::new(),
            enum_consts: BTreeMap::new(),
            type_aliases: BTreeMap::new(),
            alias_templates: BTreeMap::new(),
            class_templates: BTreeMap::new(),
            func_templates: BTreeMap::new(),
            free_funcs: BTreeMap::new(),
            free_funcs_by_mangled: BTreeMap::new(),
            global_vars: BTreeMap::new(),
            static_class_consts: BTreeMap::new(),
            using_namespaces: Vec::new(),
            using_decls: BTreeMap::new(),
            checked_funcs: Vec::new(),
            checked_func_mangled: BTreeSet::new(),
            checked_lambdas: Vec::new(),
            pending_method_bodies: Vec::new(),
            pending_free_bodies: Vec::new(),
            current_ns: Vec::new(),
            current_class: None,
            current_tsubst: BTreeMap::new(),
            inst_stack: Vec::new(),
            template_depth_hit: false,
            instantiated_classes: BTreeSet::new(),
            icn_memo: BTreeSet::new(),
            class_member_aliases: BTreeMap::new(),
            instantiated_fn_templates: BTreeMap::new(),
            generic_lambdas: BTreeMap::new(),
            generic_lambda_inst: BTreeMap::new(),
            next_lambda_id: 0,
            next_anon_ns_id: 0,
            in_anon_ns: false,
            active_ns_stack: Vec::new(),
            collecting_toplevel: false,
        }
    }

    pub fn into_checked_unit(self) -> CheckedUnit {
        let mut extern_fns = BTreeMap::new();
        for overloads in self.free_funcs.values() {
            for f in overloads {
                extern_fns.insert(f.mangled.clone(), (f.params.clone(), f.ret_type.clone()));
            }
        }
        CheckedUnit {
            file: self.file.to_owned(),
            classes: self.classes,
            enums: self.enums,
            functions: self.checked_funcs,
            lambdas: self.checked_lambdas,
            // Namespace-scope globals for the lower lane's per-entry cell
            // materialization (see lower_function.rs). Initializers are None
            // for now: global init expressions need a checker pass of their
            // own before they can lower (layer 2 of N-37).
            static_vars: self
                .global_vars
                .iter()
                .map(|(n, gv)| (n.clone(), (gv.ty.clone(), gv.init_expr.clone())))
                .collect(),
            extern_fns,
        }
    }

    pub fn span_of(&self, sp: &Span) -> SourceSpan {
        SourceSpan {
            file: self.file.to_owned(),
            start: sp.start,
            end: sp.end,
        }
    }

    pub fn emit_error(
        &mut self,
        code: &str,
        span: Span,
        msg: impl Into<String>,
        help: impl Into<String>,
    ) {
        self.emit_error_with_related(code, span, msg, help, Vec::new());
    }
}
