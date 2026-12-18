//! utiny.abi.v1 export symbol naming (SPEC-ABI-001 ABI-SYM-01/02).
//!
//! ABI-SYM-01: a public export symbol is a C identifier of at most 255 bytes.
//! ABI-SYM-02: utiny_, utiny_rt_ and llvm. prefixes are reserved for compiler
//! and runtime helpers. Compiler helpers stay exported inside utiny but hidden
//! from the C ABI surface, so they are exempt and skipped by the header and
//! manifest emitters (SPEC-ABI-001 6.4).

use std::sync::Once;

use utiny_backend::abi_header::emit_abi_header;
use utiny_backend::abi_manifest::emit_abi_manifest;
use utiny_core::abi::{MAX_SYMBOL_LEN, is_valid_c_symbol, reserved_export_prefix};
use utiny_core::diagnostic::DiagnosticResult;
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
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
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
    });
}

#[derive(Clone)]
struct Spec {
    symbol: String,
    public: bool,
    hidden: bool,
}

fn spec(symbol: impl Into<String>, public: bool, hidden: bool) -> Spec {
    Spec {
        symbol: symbol.into(),
        public,
        hidden,
    }
}

fn build(table: TypeTable, specs: &[Spec]) -> DiagnosticResult<VerifiedModuleIrV2> {
    register_minilang();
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
            symbol: spec.symbol.clone(),
            local_fn_idx: index,
            params: Vec::new(),
            results: Vec::new(),
            is_public: spec.public,
            is_hidden: spec.hidden,
            source: None,
        })
        .collect();
    let mut module = ModuleIrV2 {
        module_id: "abi".to_owned(),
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
    verify_module_ir_v2(module)
}

fn expect_ok(symbol: &str, public: bool, hidden: bool) {
    let result = build(TypeTable::new_v2(), &[spec(symbol, public, hidden)]);
    assert!(
        result.is_ok(),
        "symbol {symbol:?} (public={public}, hidden={hidden}) must verify, got {:?}",
        result.err()
    );
}

fn expect_code(symbol: &str, public: bool, hidden: bool, code: &str) {
    let err = match build(TypeTable::new_v2(), &[spec(symbol, public, hidden)]) {
        Ok(_) => panic!(
            "symbol {symbol:?} (public={public}, hidden={hidden}) must be rejected with {code}"
        ),
        Err(err) => err,
    };
    assert_eq!(err.code, code, "symbol {symbol:?} produced {err:?}");
}

#[test]
fn test_abi_sym_01_accepts_valid_public_identifiers() {
    let longest = "a".repeat(MAX_SYMBOL_LEN);
    for symbol in ["main", "_", "a", "A_9", "utiny", "llvm", longest.as_str()] {
        expect_ok(symbol, true, false);
    }
}

#[test]
fn test_abi_sym_01_rejects_invalid_public_identifiers() {
    for symbol in [
        "",
        "9bad",
        "-bad",
        "bad-name",
        "bad.name",
        "with space",
        "unicode_ü",
    ] {
        expect_code(symbol, true, false, "E-ABI-SYMBOL-INVALID");
    }
    let longest = "a".repeat(MAX_SYMBOL_LEN + 1);
    expect_code(&longest, true, false, "E-ABI-SYMBOL-INVALID");
    // Internal symbols are not C ABI names, so the grammar does not apply.
    expect_ok("bad-name", false, false);
}

#[test]
fn test_abi_sym_02_rejects_reserved_public_prefixes() {
    for symbol in ["utiny_x", "utiny_isnan", "utiny_rt_alloc", "llvm.intr"] {
        expect_code(symbol, true, false, "E-ABI-SYMBOL-RESERVED");
    }
    // Compiler helpers stay exported inside utiny but hidden from the C ABI.
    expect_ok("utiny_isnan", true, true);
    expect_ok("utiny_rt_alloc", true, true);
    // A private reserved-named function never reaches the ABI surface.
    expect_ok("utiny_isnan", false, false);
}

#[test]
fn test_abi_sym_01_core_grammar_matches_contract() {
    assert_eq!(MAX_SYMBOL_LEN, 255);
    let longest = "a".repeat(MAX_SYMBOL_LEN);
    for symbol in ["_", "a", "A_9", longest.as_str()] {
        assert!(
            is_valid_c_symbol(symbol),
            "{symbol:?} must be a valid C symbol"
        );
    }
    let too_long = "a".repeat(MAX_SYMBOL_LEN + 1);
    for symbol in ["", "9a", "a-b", "a.b", "unicode_ü", too_long.as_str()] {
        assert!(!is_valid_c_symbol(symbol), "{symbol:?} must be rejected");
    }
    assert_eq!(reserved_export_prefix("utiny_rt_alloc"), Some("utiny_rt_"));
    assert_eq!(reserved_export_prefix("utiny_isnan"), Some("utiny_"));
    assert_eq!(reserved_export_prefix("llvm.intr"), Some("llvm."));
    for symbol in ["utiny", "llvm", "ordinary", "utiny-x"] {
        assert_eq!(
            reserved_export_prefix(symbol),
            None,
            "{symbol:?} is not reserved"
        );
    }
}

#[test]
fn test_abi_sym_02_hidden_helpers_skip_the_c_abi_surface() {
    let module = build(
        TypeTable::new_v2(),
        &[
            spec("abi_visible", true, false),
            spec("utiny_isnan", true, true),
        ],
    )
    .expect("compiler-helper module must verify");
    let header = emit_abi_header(&module).expect("utiny_abi.h must render");
    let manifest = emit_abi_manifest(std::slice::from_ref(&module)).expect("manifest must render");
    assert!(
        header.contains("abi_visible"),
        "visible export missing from header"
    );
    assert!(
        !header.contains("utiny_isnan"),
        "hidden helper leaked into utiny_abi.h"
    );
    assert!(
        manifest.contains("\"abi_visible\""),
        "visible export missing from manifest"
    );
    assert!(
        !manifest.contains("utiny_isnan"),
        "hidden helper leaked into the manifest"
    );
}
