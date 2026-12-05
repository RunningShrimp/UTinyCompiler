use super::*;

pub(super) const BUILTINS_MODULE: &str = "builtins";

// ============================================================================
// Program-level plans
// ============================================================================

pub struct LowerModule<'a> {
    pub id: String,
    pub file: String,
    pub is_pkg: bool,
    pub ast: &'a PyModule,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ParamLayout {
    pub(super) posonly: usize,
    pub(super) pos_names: Vec<String>,
    pub(super) n_defaults: usize,
    pub(super) kwonly_names: Vec<String>,
    pub(super) has_vararg: bool,
    pub(super) has_kwarg: bool,
    pub(super) has_defaults: bool,
    pub(super) has_kw_defaults: bool,
    pub(super) canonical: Vec<String>,
    pub(super) simple: bool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ScopeInfo {
    pub(super) captured: Vec<String>,
    pub(super) cell_index: BTreeMap<String, usize>,
    pub(super) n_cells: usize,
    pub(super) globals: BTreeSet<String>,
    pub(super) params: ParamLayout,
}

#[derive(Debug)]
pub(super) enum FnBody<'a> {
    Def(&'a FunctionDef),
    Lambda(&'a Arguments, &'a Expr),
    GenExp(&'a Expr, &'a [Comprehension]),
}

#[derive(Debug)]
pub(super) struct FnSite<'a> {
    pub(super) ir_name: String,
    pub(super) module_idx: usize,
    pub(super) parent: Option<usize>,
    pub(super) body: FnBody<'a>,
    pub(super) is_generator: bool,
    pub(super) span: Span,
    pub(super) enclosing_class: Option<String>,
    pub(super) scope: ScopeInfo,
    pub(super) fn_index: usize,
    pub(super) step_index: usize,
}

#[derive(Debug)]
pub(super) struct ClassSite {
    pub(super) cid: u32,
    pub(super) alloc_index: usize,
}

/// Read-only program view shared across per-function emitters.
pub(super) struct ProgView {
    pub(super) types: PyIrTypes,
    pub(super) ptr_ptr_dyn: TypeId,
    pub(super) packet_ty: TypeId,
    pub(super) env3_ptr_ty: TypeId,
    pub(super) intrinsics: IntrinsicTable,
    /// (parent_site|-1, module_idx, name, span_start) -> site idx for `def` statements.
    pub(super) def_site: BTreeMap<(i64, usize, String, usize), usize>,
    /// (parent_site|-1, module_idx, span_start, kind 0=lambda/1=genexp) -> site idx.
    pub(super) anon_site: BTreeMap<(i64, usize, usize, u8), usize>,
    pub(super) site_env: Vec<(usize, usize, usize, bool)>, // (fn_index, step_index, n_cells, is_generator)
    pub(super) site_env_ptr_ty: Vec<TypeId>,
    pub(super) site_captured: Vec<Vec<String>>,
    pub(super) site_param_flags: Vec<(bool, bool)>, // (has_defaults, has_kw_defaults)
    pub(super) site_cells: Vec<BTreeMap<String, usize>>,
    pub(super) site_params: Vec<ParamLayout>,
    pub(super) class_alloc: BTreeMap<(usize, usize), (u32, usize)>,
    pub(super) module_ids: Vec<String>,
    pub(super) module_is_pkg: Vec<bool>,
}

impl ProgView {
    pub(super) fn site_cell_index(&self, site_idx: usize, name: &str) -> usize {
        self.site_cells[site_idx][name]
    }

    pub(super) fn site_params(&self, site_idx: usize) -> &ParamLayout {
        &self.site_params[site_idx]
    }
}

// ============================================================================
// Scope analysis helpers
// ============================================================================

pub(super) fn collect_target_names(e: &Expr, out: &mut BTreeSet<String>) {
    match &e.kind {
        ExprKind::Name(n) => {
            out.insert(n.clone());
        }
        ExprKind::Tuple(elts) | ExprKind::List(elts) => {
            for x in elts {
                collect_target_names(x, out);
            }
        }
        ExprKind::Starred(inner) => collect_target_names(inner, out),
        _ => {}
    }
}

pub(super) struct FuncFacts {
    pub(super) assigned: BTreeSet<String>,
    pub(super) reads: BTreeSet<String>,
    pub(super) globals: BTreeSet<String>,
    pub(super) nonlocals: BTreeSet<String>,
}

impl FuncFacts {
    pub(super) fn new() -> Self {
        Self {
            assigned: BTreeSet::new(),
            reads: BTreeSet::new(),
            globals: BTreeSet::new(),
            nonlocals: BTreeSet::new(),
        }
    }
}
