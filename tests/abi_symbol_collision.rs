//! ABI-SYM-06: one public symbol exported more than once is a collision whose
//! diagnostic must name both modules and carry both declaration spans.

use utiny_backend::abi_header::{emit_abi_header, emit_abi_header_for_modules};
use utiny_backend::abi_manifest::emit_abi_manifest;
use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::{
    BlockIrV2, ExportFunc, FunctionIrV2, ModuleIrV2, TerminatorV2, TypeTable, VerifiedModuleIrV2,
    verify_module_ir_v2,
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

    fn private(mut self) -> Self {
        self.public = false;
        self
    }
}

fn build(module_id: &str, specs: &[ExportSpec]) -> VerifiedModuleIrV2 {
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
fn test_abi_sym_06_reports_both_module_spans() {
    let first = build(
        "m_first",
        &[export("abi_dup").with_source("a.mlang", 10, 20)],
    );
    let second = build(
        "m_second",
        &[export("abi_dup").with_source("b.mlang", 30, 40)],
    );

    let header = emit_abi_header_for_modules(&[first.clone(), second.clone()])
        .expect_err("cross-module duplicate export must be rejected");
    let manifest = emit_abi_manifest(&[first.clone(), second.clone()])
        .expect_err("cross-module duplicate export must be rejected");

    for error in [header, manifest] {
        assert_eq!(error.code, "E-ABI-SYMBOL-COLLISION");
        assert_eq!(error.category, "project_config");
        assert_eq!(error.stage, "link");
        assert!(error.message.contains("ABI-SYM-06"), "{}", error.message);
        assert!(error.message.contains("m_first"), "{}", error.message);
        assert!(error.message.contains("m_second"), "{}", error.message);
        assert_eq!(error.related.len(), 2, "{error:?}");
        assert_eq!(error.related[0].file, "a.mlang");
        assert_eq!((error.related[0].start, error.related[0].end), (10, 20));
        assert_eq!(error.related[1].file, "b.mlang");
        assert_eq!((error.related[1].start, error.related[1].end), (30, 40));
        assert!(error.related[0].label.contains("first"), "{error:?}");
        assert!(error.related[1].label.contains("second"), "{error:?}");
        let json = serde_json::to_value(&*error).expect("diagnostic must serialize");
        assert_eq!(json["related"].as_array().expect("related array").len(), 2);
    }

    // A single module with no duplicate still renders.
    let header = emit_abi_header(&first).expect("single module header");
    assert!(header.contains("abi_dup"), "{header}");
}

#[test]
fn test_abi_sym_06_hidden_and_private_are_exempt() {
    let visible = build("m_visible", &[export("abi_dup")]);
    let hidden = build("m_hidden", &[export("abi_dup").hidden()]);
    let private = build("m_private", &[export("abi_dup").private()]);

    emit_abi_header_for_modules(&[visible.clone(), hidden.clone(), private.clone()])
        .expect("hidden and private exports do not collide on the C ABI surface");
    emit_abi_manifest(&[visible, hidden, private]).expect("manifest ignores hidden and private");
}

#[test]
fn test_abi_sym_06_within_one_module_reports_both_spans() {
    let module = build(
        "m_same",
        &[
            export("abi_dup").with_source("same.mlang", 5, 9),
            export("abi_dup").with_source("same.mlang", 20, 24),
        ],
    );

    let error = emit_abi_header_for_modules(std::slice::from_ref(&module))
        .expect_err("duplicate export in one module must be rejected");
    assert_eq!(error.code, "E-ABI-SYMBOL-COLLISION");
    assert!(error.message.contains("m_same"), "{}", error.message);
    assert_eq!(error.related.len(), 2, "{error:?}");
    assert_eq!(error.related[0].file, "same.mlang");
    assert_eq!(error.related[0].start, 5);
    assert_eq!(error.related[1].file, "same.mlang");
    assert_eq!(error.related[1].start, 20);

    let manifest = emit_abi_manifest(&[module]).expect_err("manifest must reject it too");
    assert_eq!(manifest.code, "E-ABI-SYMBOL-COLLISION");
}

#[test]
fn test_abi_sym_06_distinct_symbols_pass() {
    let left = build("m_left", &[export("abi_left")]);
    let right = build("m_right", &[export("abi_right")]);

    let header = emit_abi_header_for_modules(&[left.clone(), right.clone()])
        .expect("distinct symbols must merge");
    assert!(header.contains("abi_left"), "{header}");
    assert!(header.contains("abi_right"), "{header}");

    let manifest = emit_abi_manifest(&[left, right]).expect("distinct symbols must merge");
    assert!(manifest.contains("abi_left"), "{manifest}");
    assert!(manifest.contains("abi_right"), "{manifest}");
}
