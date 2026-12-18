//! ABI-SYM-06 on the codegen face: emit_module must reject a module whose
//! public export surface declares the same C symbol twice, instead of
//! silently emitting duplicate wrapper and .utiny_internal definitions.

use utiny_backend::codegen::emit_module;
use utiny_backend::spi::CodegenOptions;
use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::{
    BlockIrV2, ExportFunc, FunctionIrV2, ModuleIrV2, TerminatorV2, TypeTable, verify_module_ir_v2,
};

const PROFILE: &str = "minilang/0.1";

fn register_minilang() {
    register_profile_descriptor(ProfileDescriptor {
        profile: PROFILE.to_owned(),
        language_family: "minilang".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        ir_version: IrVersion::V2,
        supports_workspace_manifest: true,
        allow_inserted_lex_spans: false,
        header_extensions: Vec::new(),
        source_extensions: vec![".mlang".to_owned()],
        entry_policy: EntrySignaturePolicy::I32Return,
        supports_stdlib: false,
        supports_parallel_modules: true,
        supports_multi_error_recovery: true,
    });
}

struct ExportSpec {
    symbol: &'static str,
    public: bool,
    hidden: bool,
    source: Option<(&'static str, usize, usize)>,
}

fn export(symbol: &'static str) -> ExportSpec {
    ExportSpec {
        symbol,
        public: true,
        hidden: false,
        source: None,
    }
}

impl ExportSpec {
    fn with_source(mut self, file: &'static str, start: usize, end: usize) -> Self {
        self.source = Some((file, start, end));
        self
    }

    fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }
}

fn build(module_id: &str, specs: &[ExportSpec]) -> utiny_ir::v2::VerifiedModuleIrV2 {
    register_minilang();
    let table = TypeTable::new_v2();
    let functions = specs
        .iter()
        .enumerate()
        .map(|(index, _)| FunctionIrV2 {
            name: format!("f{index}"),
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            }],
        })
        .collect();
    let exports = specs
        .iter()
        .enumerate()
        .map(|(index, spec)| ExportFunc {
            symbol: spec.symbol.to_owned(),
            local_fn_idx: index,
            params: Vec::new(),
            results: Vec::new(),
            is_public: spec.public,
            is_hidden: spec.hidden,
            source: spec.source.map(|(file, start, end)| SourceSpan {
                file: file.to_owned(),
                start,
                end,
            }),
        })
        .collect();
    let mut module = ModuleIrV2 {
        module_id: module_id.to_owned(),
        language_profile: PROFILE.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:abi".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports,
        imports: Vec::new(),
        functions,
        init_functions: Vec::new(),
        itables: Vec::new(),
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    verify_module_ir_v2(module).expect("fixture module must verify")
}

#[test]
fn test_abi_sym_06_emit_module_rejects_duplicate_public_symbol() {
    let module = build(
        "m_emit",
        &[
            export("abi_dup").with_source("emit.mlang", 5, 9),
            export("abi_dup").with_source("emit.mlang", 20, 24),
        ],
    );

    let error = emit_module(&module, &CodegenOptions::default())
        .expect_err("duplicate public export must be rejected before codegen");
    assert_eq!(error.code, "E-ABI-SYMBOL-COLLISION");
    assert_eq!(error.category, "project_config");
    assert_eq!(error.stage, "link");
    assert!(error.message.contains("ABI-SYM-06"), "{}", error.message);
    assert!(error.message.contains("m_emit"), "{}", error.message);
    assert_eq!(error.related.len(), 2, "{error:?}");
    assert_eq!(error.related[0].file, "emit.mlang");
    assert_eq!((error.related[0].start, error.related[0].end), (5, 9));
    assert_eq!((error.related[1].start, error.related[1].end), (20, 24));
}

#[test]
fn test_abi_sym_06_emit_module_allows_unique_public_symbols() {
    let module = build("m_unique", &[export("abi_only_a"), export("abi_only_b")]);
    let ll = emit_module(&module, &CodegenOptions::default()).expect("unique exports must emit");
    assert!(ll.contains("abi_only_a"), "{ll}");
    assert!(ll.contains("abi_only_b"), "{ll}");
}

#[test]
fn test_abi_sym_06_emit_module_hidden_duplicate_is_exempt() {
    let module = build(
        "m_hidden",
        &[export("abi_once"), export("abi_once").hidden()],
    );
    emit_module(&module, &CodegenOptions::default())
        .expect("a hidden duplicate does not collide on the C ABI surface");
}
