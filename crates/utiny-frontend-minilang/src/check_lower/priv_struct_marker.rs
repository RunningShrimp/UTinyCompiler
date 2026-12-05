use super::*;

pub(super) const PRIV_STRUCT_MARKER: &str = "(priv)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum MiniType {
    I32,
    I64,
    F64,
    Bool,
    Struct(usize),
    Error,
}

impl MiniType {
    pub(super) fn is_numeric(self) -> bool {
        matches!(self, Self::I32 | Self::I64 | Self::F64)
    }

    pub(super) fn is_integer(self) -> bool {
        matches!(self, Self::I32 | Self::I64)
    }
}

#[derive(Debug, Clone)]
pub(super) struct StructFieldInfo {
    pub(super) name: String,
    pub(super) ty: MiniType,
}

#[derive(Debug, Clone)]
pub(super) struct StructInfo {
    pub(super) display_name: String,
    pub(super) fields: Vec<StructFieldInfo>,
    pub(super) ir_id: Option<TypeId>,
}

#[derive(Debug, Clone)]
pub(super) struct LocalFnInfo {
    pub(super) name: String,
    pub(super) canonical_name: String,
    pub(super) is_pub: bool,
    pub(super) file: String,
    pub(super) name_span: Range<usize>,
    pub(super) param_names: Vec<String>,
    pub(super) param_spans: Vec<Range<usize>>,
    pub(super) params: Vec<MiniType>,
    pub(super) ret_ty: MiniType,
    pub(super) local_fn_idx: usize,
}

#[derive(Debug, Clone)]
pub(super) struct ImportedFnInfo {
    pub(super) symbol: String,
    pub(super) is_public: bool,
    pub(super) params: Vec<MiniType>,
    pub(super) ret_ty: MiniType,
}

#[derive(Debug, Clone)]
pub(super) struct LocalVar {
    pub(super) slot: usize,
    pub(super) ty: MiniType,
    pub(super) decl_file: String,
    pub(super) decl_span: Range<usize>,
    pub(super) poison_root: Option<String>,
    pub(super) is_param: bool,
    pub(super) read_count: usize,
    pub(super) write_count: usize,
    pub(super) last_write_span: Option<Range<usize>>,
}

#[derive(Debug, Clone)]
pub(super) struct ExprResult {
    pub(super) ty: MiniType,
    pub(super) poison_root: Option<String>,
    pub(super) cascade_recorded: bool,
    pub(super) decl_info: Option<(String, Range<usize>, String)>,
}

impl ExprResult {
    pub(super) fn ok(ty: MiniType) -> Self {
        Self {
            ty,
            poison_root: None,
            cascade_recorded: false,
            decl_info: None,
        }
    }

    pub(super) fn ok_ident(ty: MiniType, file: String, span: Range<usize>, name: String) -> Self {
        Self {
            ty,
            poison_root: None,
            cascade_recorded: false,
            decl_info: Some((file, span, name)),
        }
    }

    pub(super) fn error(poison_root: Option<String>, cascade_recorded: bool) -> Self {
        Self {
            ty: MiniType::Error,
            poison_root,
            cascade_recorded,
            decl_info: None,
        }
    }
}

pub(super) struct ModuleEnv<'a> {
    pub(super) module_id: String,
    pub(super) sources: BTreeMap<String, &'a str>,
    pub(super) table: TypeTable,
    pub(super) structs: Vec<StructInfo>,
    pub(super) local_struct_by_name: BTreeMap<String, usize>,
    pub(super) imported_struct_by_key: BTreeMap<(String, String), usize>,
    pub(super) private_imported_structs: BTreeSet<(String, String)>,
    pub(super) local_fns: Vec<LocalFnInfo>,
    pub(super) local_fn_by_name: BTreeMap<String, usize>,
    pub(super) imported_modules: BTreeSet<String>,
    pub(super) imported_fns: BTreeMap<(String, String), ImportedFnInfo>,
    pub(super) imports_ir: Vec<ImportFunc>,
    pub(super) import_idx_by_sym: BTreeMap<String, usize>,
    pub(super) facts: AnalysisFacts,
    pub(super) collect_facts: bool,
    pub(super) bag: DiagnosticBag,
}
