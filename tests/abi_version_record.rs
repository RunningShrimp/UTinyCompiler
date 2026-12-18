//! ABI-VER-01/02/04/05: module and library artifacts record the ABI identity
//! they are built against and reject a mismatch at load time.

use serde_json::{Value, json};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::{
    BlockIrV2, ExportFunc, FunctionIrV2, LibraryArchive, ModuleArtifact, ModuleIrV2, TerminatorV2,
    TypeTable, VerifiedModuleIrV2, verify_module_ir_v2,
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

fn verified_module(module_id: &str, symbol: &str) -> VerifiedModuleIrV2 {
    register_minilang();
    let table = TypeTable::new_v2();
    let functions = vec![FunctionIrV2 {
        name: "f0".to_owned(),
        params: Vec::new(),
        results: Vec::new(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
    }];
    let exports = vec![ExportFunc {
        symbol: symbol.to_owned(),
        local_fn_idx: 0,
        params: Vec::new(),
        results: Vec::new(),
        is_public: true,
        is_hidden: false,
        source: None,
    }];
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

fn module_bytes(module_id: &str) -> Vec<u8> {
    ModuleArtifact::from_verified(&verified_module(module_id, "abi_export"))
        .encode()
        .expect("module artifact encodes")
}

fn mutate(bytes: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(bytes).expect("artifact JSON");
    edit(&mut value);
    serde_json::to_vec(&value).expect("mutated JSON")
}

fn expect_code<T>(result: DiagnosticResult<T>, code: &str) -> Diagnostic {
    let diagnostic = match result {
        Ok(_) => panic!("expected {code}, artifact was accepted"),
        Err(diagnostic) => diagnostic,
    };
    assert_eq!(
        diagnostic.code, code,
        "unexpected diagnostic: {diagnostic:?}"
    );
    assert_eq!(diagnostic.stage, "module_load");
    *diagnostic
}

#[test]
fn test_abi_ver_01_module_records_identity_and_round_trips() {
    let verified = verified_module("m_round", "abi_export");
    let expected_digest = verified.module().compute_abi_digest();
    let bytes = ModuleArtifact::from_verified(&verified)
        .encode()
        .expect("encode");
    let value: Value = serde_json::from_slice(&bytes).expect("artifact JSON");
    assert_eq!(value["abi_id"], json!("utiny.abi.v1"));
    assert_eq!(value["abi_version"], json!("1.0"));
    assert_eq!(value["abi_digest"], json!(expected_digest));
    let decoded = ModuleArtifact::decode_and_verify(&bytes).expect("decode agrees");
    assert_eq!(decoded.module().module_id, "m_round");
    assert_eq!(decoded.module().compute_abi_digest(), expected_digest);
}

#[test]
fn test_abi_ver_04_module_without_record_is_rejected() {
    let bytes = module_bytes("m_legacy");
    let mutated = mutate(&bytes, |value| {
        let object = value.as_object_mut().expect("envelope object");
        object.remove("abi_id");
        object.remove("abi_version");
        object.remove("abi_digest");
    });
    let diagnostic = expect_code(
        ModuleArtifact::decode_and_verify(&mutated),
        "E-ABI-VERSION-MISSING",
    );
    assert!(
        diagnostic.message.contains("ABI-VER-04"),
        "{}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("utiny.abi.v0"),
        "{}",
        diagnostic.message
    );
}

#[test]
fn test_abi_ver_01_module_abi_id_mismatch_is_rejected() {
    let mutated = mutate(&module_bytes("m_ident"), |value| {
        value["abi_id"] = json!("utiny.abi.v2");
    });
    let diagnostic = expect_code(
        ModuleArtifact::decode_and_verify(&mutated),
        "E-ABI-IDENT-MISMATCH",
    );
    assert!(
        diagnostic.message.contains("utiny.abi.v2"),
        "{}",
        diagnostic.message
    );
}

#[test]
fn test_abi_ver_01_module_version_mismatch_is_rejected() {
    let mutated = mutate(&module_bytes("m_version"), |value| {
        value["abi_version"] = json!("2.0");
    });
    let diagnostic = expect_code(
        ModuleArtifact::decode_and_verify(&mutated),
        "E-ABI-VERSION-MISMATCH",
    );
    assert!(
        diagnostic.message.contains("ABI-VER-01"),
        "{}",
        diagnostic.message
    );
}

#[test]
fn test_abi_ver_02_module_digest_mismatch_is_rejected() {
    let mutated = mutate(&module_bytes("m_digest"), |value| {
        value["abi_digest"] = json!("sha256:deadbeef");
    });
    let diagnostic = expect_code(
        ModuleArtifact::decode_and_verify(&mutated),
        "E-ABI-VERSION-MISMATCH",
    );
    assert!(
        diagnostic.message.contains("ABI-VER-02"),
        "{}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains(".utmod module"),
        "{}",
        diagnostic.message
    );
}

#[test]
fn test_abi_ver_05_library_records_identity_and_round_trips() {
    let modules = vec![
        verified_module("m_b", "abi_b"),
        verified_module("m_a", "abi_a"),
    ];
    let archive = LibraryArchive::from_modules("core", "1.0", modules).expect("archive");
    let bytes = archive.encode().expect("encode");
    let value: Value = serde_json::from_slice(&bytes).expect("archive JSON");
    assert_eq!(value["abi_id"], json!("utiny.abi.v1"));
    assert_eq!(value["abi_version"], json!("1.0"));
    assert!(value["abi_digest"].as_str().is_some_and(|d| !d.is_empty()));
    let decoded = LibraryArchive::decode_and_verify(&bytes).expect("decode agrees");
    assert_eq!(decoded.name, "core");
    assert_eq!(decoded.version, "1.0");
    let ids: Vec<&str> = decoded
        .modules
        .iter()
        .map(|m| m.module().module_id.as_str())
        .collect();
    assert_eq!(ids, vec!["m_a", "m_b"]);
}

#[test]
fn test_abi_ver_05_library_without_or_with_mismatched_record_is_rejected() {
    let modules = vec![verified_module("m_a", "abi_a")];
    let bytes = LibraryArchive::from_modules("core", "1.0", modules)
        .expect("archive")
        .encode()
        .expect("encode");
    let missing = mutate(&bytes, |value| {
        let object = value.as_object_mut().expect("envelope object");
        object.remove("abi_id");
        object.remove("abi_version");
        object.remove("abi_digest");
    });
    let diagnostic = expect_code(
        LibraryArchive::decode_and_verify(&missing),
        "E-ABI-VERSION-MISSING",
    );
    assert!(
        diagnostic.message.contains(".utlib archive"),
        "{}",
        diagnostic.message
    );
    let bad_version = mutate(&bytes, |value| {
        value["abi_version"] = json!("2.0");
    });
    expect_code(
        LibraryArchive::decode_and_verify(&bad_version),
        "E-ABI-VERSION-MISMATCH",
    );
    let bad_digest = mutate(&bytes, |value| {
        value["abi_digest"] = json!("sha256:deadbeef");
    });
    let diagnostic = expect_code(
        LibraryArchive::decode_and_verify(&bad_digest),
        "E-ABI-VERSION-MISMATCH",
    );
    assert!(
        diagnostic.message.contains("ABI-VER-02"),
        "{}",
        diagnostic.message
    );
}

#[test]
fn test_abi_ver_05_library_binds_member_module_identity() {
    let modules = vec![verified_module("m_a", "abi_a")];
    let bytes = LibraryArchive::from_modules("core", "1.0", modules)
        .expect("archive")
        .encode()
        .expect("encode");
    let mutated = mutate(&bytes, |value| {
        value["modules"][0]["module_id"] = json!("m_other");
    });
    let diagnostic = expect_code(
        LibraryArchive::decode_and_verify(&mutated),
        "E-ABI-VERSION-MISMATCH",
    );
    assert!(
        diagnostic.message.contains("ABI-VER-02"),
        "{}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains(".utlib archive"),
        "{}",
        diagnostic.message
    );
}
