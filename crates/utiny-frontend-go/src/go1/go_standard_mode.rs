use super::*;

/// Go language standard edition mode (`SPEC-STD-001`, `ADR-016`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GoStandardMode {
    #[default]
    Go1_22,
    Go1_27,
}

impl GoStandardMode {
    pub fn is_go127(self) -> bool {
        matches!(self, Self::Go1_27)
    }
}

pub type Go1Result<T> = DiagnosticResult<T>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum GoType {
    Unit,
    Bool,
    Int,
    Uint,
    Uintptr,
    Int8,
    Int16,
    Int32,
    Int64,
    Uint8,
    Uint16,
    Uint32,
    Uint64,
    Float32,
    Float64,
    Complex64,
    Complex128,
    String,
    Pointer(Box<GoType>),
    Slice(Box<GoType>),
    Array(Box<GoType>, u64),
    Map(Box<GoType>, Box<GoType>),
    Func {
        params: Vec<GoType>,
        results: Vec<GoType>,
    },
    Interface(usize),
    Chan(Box<GoType>, ChanDir),
    Struct(usize),
    Named(usize),
    /// Poison error type used during multi-error recovery to suppress cascading noise.
    Error,
}

#[derive(Debug, Clone)]
pub(crate) struct GenericTypeParam {
    pub(crate) name: String,
    pub(crate) constraint: String,
}

pub(crate) struct GenericTypeTemplate<'a> {
    pub(crate) file: &'a str,
    pub(crate) span: Range<usize>,
    pub(crate) type_params: Vec<GenericTypeParam>,
    pub(crate) is_alias: bool,
    pub(crate) rhs_tokens: &'a [Token<'a>],
}

pub(crate) struct GenericMethodTemplate<'a> {
    pub(crate) file: &'a str,
    pub(crate) recv_param_name: Option<&'a Token<'a>>,
    pub(crate) recv_is_ptr: bool,
    pub(crate) recv_type_params: Vec<String>,
    pub(crate) method_type_params: Vec<GenericTypeParam>,
    pub(crate) method_name: &'a Token<'a>,
    pub(crate) param_specs: Vec<(&'a Token<'a>, &'a [Token<'a>])>,
    pub(crate) result_specs: Vec<(Option<&'a Token<'a>>, &'a [Token<'a>])>,
    pub(crate) body: &'a [Token<'a>],
    pub(crate) variadic: bool,
}

pub(crate) struct GenericFuncTemplate<'a> {
    pub(crate) file: &'a str,
    pub(crate) type_params: Vec<GenericTypeParam>,
    pub(crate) param_specs: Vec<(&'a Token<'a>, &'a [Token<'a>])>,
    pub(crate) result_specs: Vec<(Option<&'a Token<'a>>, &'a [Token<'a>])>,
    pub(crate) body: &'a [Token<'a>],
    pub(crate) variadic: bool,
}

#[derive(Default)]
pub(crate) struct GenericTemplates<'a> {
    pub(crate) types: BTreeMap<String, GenericTypeTemplate<'a>>,
    pub(crate) methods: BTreeMap<String, Vec<GenericMethodTemplate<'a>>>,
    /// Go 1.27: generic methods declared on concrete receiver types `(base_type, method_name)`.
    pub(crate) generic_methods: BTreeMap<(String, String), GenericMethodTemplate<'a>>,
    pub(crate) funcs: BTreeMap<String, GenericFuncTemplate<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GoInterfaceMethod {
    pub(crate) name: String,
    pub(crate) params: Vec<GoType>,
    pub(crate) results: Vec<GoType>,
}

#[derive(Debug, Clone)]
pub(crate) struct GoInterfaceDef {
    pub(crate) name: Option<String>,
    pub(crate) decl_file: String,
    pub(crate) decl_span: Range<usize>,
    pub(crate) methods: Vec<GoInterfaceMethod>,
    pub(crate) type_terms: Vec<(bool, GoType)>,
    pub(crate) ir_id: TypeId,
    pub(crate) def_digest: String,
}

#[derive(Debug, Clone)]
pub(crate) struct MethodSigInfo {
    pub(crate) canonical_name: String,
    pub(crate) is_ptr_recv: bool,
    pub(crate) recv_ty: GoType,
    pub(crate) params: Vec<GoType>,
    pub(crate) results: Vec<GoType>,
    pub(crate) fn_index: usize,
    pub(crate) variadic: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct GoStructField {
    pub(crate) name: String,
    pub(crate) ty: GoType,
    pub(crate) embedded: bool,
    #[allow(dead_code)]
    pub(crate) byte_offset: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct GoStructDef {
    pub(crate) name: String,
    #[allow(dead_code)]
    pub(crate) file: String,
    #[allow(dead_code)]
    pub(crate) span: Range<usize>,
    pub(crate) fields: Vec<GoStructField>,
    pub(crate) size: u64,
    pub(crate) align: u64,
    pub(crate) ir_id: TypeId,
    pub(crate) def_digest: String,
}

#[derive(Debug, Clone)]
pub(crate) struct GoNamedDef {
    pub(crate) name: String,
    #[allow(dead_code)]
    pub(crate) file: String,
    #[allow(dead_code)]
    pub(crate) span: Range<usize>,
    pub(crate) underlying: GoType,
    pub(crate) ir_id: TypeId,
    pub(crate) def_digest: String,
}

#[derive(Debug, Clone)]
pub(crate) struct GoTypeEnv {
    #[allow(dead_code)]
    pub(crate) mode: GoStandardMode,
    pub(crate) table: TypeTable,
    pub(crate) structs: Vec<GoStructDef>,
    pub(crate) named: Vec<GoNamedDef>,
    pub(crate) interfaces: Vec<GoInterfaceDef>,
    pub(crate) by_name: BTreeMap<String, GoType>,
    pub(crate) methods: BTreeMap<(String, String), MethodSigInfo>,
    pub(crate) itables: Vec<ITableDef>,
    pub(crate) extra_functions: Vec<FunctionIrV2>,
    pub(crate) base_fn_count: usize,
    pub(crate) instantiated_types: BTreeMap<String, GoType>,
    pub(crate) instantiated_funcs: BTreeMap<String, (usize, Vec<GoType>, Vec<GoType>)>,
}

impl GoTypeEnv {
    #[allow(dead_code)]
    pub(crate) fn new() -> Self {
        Self::new_with_mode(GoStandardMode::Go1_22)
    }

    pub(crate) fn new_with_mode(mode: GoStandardMode) -> Self {
        let mut table = TypeTable::new_v2();
        let any_ir = table.intern(TypeKind::Interface {
            nominal_id: None,
            methods: Vec::new(),
        });
        let any_def = GoInterfaceDef {
            name: Some("any".to_owned()),
            decl_file: String::new(),
            decl_span: 0..0,
            methods: Vec::new(),
            type_terms: Vec::new(),
            ir_id: any_ir,
            def_digest: digest_bytes(b"go1.interface:any"),
        };
        let str_id = table.string_id();
        let err_ir = table.intern(TypeKind::Interface {
            nominal_id: None,
            methods: vec![InterfaceMethodSig {
                name: "Error".to_owned(),
                params: Vec::new(),
                results: vec![str_id],
            }],
        });
        let err_def = GoInterfaceDef {
            name: Some("error".to_owned()),
            decl_file: String::new(),
            decl_span: 0..0,
            methods: vec![GoInterfaceMethod {
                name: "Error".to_owned(),
                params: Vec::new(),
                results: vec![GoType::String],
            }],
            type_terms: Vec::new(),
            ir_id: err_ir,
            def_digest: digest_bytes(b"go1.interface:error"),
        };
        let mut by_name = BTreeMap::new();
        by_name.insert("any".to_owned(), GoType::Interface(0));
        by_name.insert("error".to_owned(), GoType::Interface(1));
        Self {
            mode,
            table,
            structs: Vec::new(),
            named: Vec::new(),
            interfaces: vec![any_def, err_def],
            by_name,
            methods: BTreeMap::new(),
            itables: Vec::new(),
            extra_functions: Vec::new(),
            base_fn_count: 0,
            instantiated_types: BTreeMap::new(),
            instantiated_funcs: BTreeMap::new(),
        }
    }

    pub(crate) fn alloc_extra_fn(&mut self, func: FunctionIrV2) -> usize {
        let idx = self.base_fn_count + self.extra_functions.len();
        self.extra_functions.push(func);
        idx
    }

    pub(crate) fn reserve_extra_fn(&mut self) -> usize {
        let idx = self.base_fn_count + self.extra_functions.len();
        self.extra_functions.push(FunctionIrV2 {
            name: format!("__reserved_{idx}"),
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks: Vec::new(),
        });
        idx
    }

    pub(crate) fn set_extra_fn(&mut self, fn_idx: usize, func: FunctionIrV2) {
        let pos = fn_idx - self.base_fn_count;
        self.extra_functions[pos] = func;
    }
}
