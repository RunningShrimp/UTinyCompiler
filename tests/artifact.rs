use std::collections::BTreeMap;

use serde_json::{Value, json};
use utiny_compiler::ir::MAX_ARTIFACT_BYTES;
use utiny_compiler::ir::v2::artifact::{ARTIFACT_FORMAT_V2, AnyVerifiedArtifact, ArtifactV2};
use utiny_compiler::ir::v2::types::{IntWidth, TypeKind, TypeTable};
use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2};
use utiny_compiler::ir::v2::{
    BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, TerminatorV2, verify_ir_v2,
};
use utiny_compiler::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_compiler::source::digest_bytes;

fn program_i32(value: i32) -> ProgramIrV2 {
    let mut table = TypeTable::new_v2();
    let i32_id = table.intern(TypeKind::Int {
        signed: true,
        width: IntWidth::I32,
    });
    ProgramIrV2 {
        target: "utiny-vm64-v2".to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: Vec::new(),
            results: vec![i32_id],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: value as i64 as u64,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        itables: Vec::new(),
        extern_imports: Vec::new(),
        lazy_functions: BTreeMap::new(),
        exports: Default::default(),
    }
}

fn program_unit() -> ProgramIrV2 {
    let table = TypeTable::new_v2();
    ProgramIrV2 {
        target: "utiny-vm64-v2".to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            }],
        }],
        itables: Vec::new(),
        extern_imports: Vec::new(),
        lazy_functions: BTreeMap::new(),
        exports: Default::default(),
    }
}

#[test]
fn test_artifact_01_round_trips_verified_ir_with_digest() {
    let verified = verify_ir_v2(program_i32(6), "c11/0.3").expect("fixture must be valid");
    let artifact =
        ArtifactV2::from_verified("c11/0.3", &verified).expect("artifact must be created");
    let bytes = artifact.encode().expect("artifact must encode");
    let decoded = ArtifactV2::decode_and_verify(&bytes).expect("artifact must verify");

    assert_eq!(decoded.target(), "utiny-vm64-v2");
    assert_eq!(decoded.snapshot_id(), "sha256:test");
    assert_eq!(decoded.language_profile(), "c11/0.3");
    assert_eq!(decoded.compiler_build_id(), None);
    assert_eq!(decoded.manifest_digest(), None);
}

#[test]
fn test_artifact_02_tampered_payload_is_rejected() {
    let verified = verify_ir_v2(program_i32(6), "c11/0.3").expect("fixture must be valid");
    let artifact =
        ArtifactV2::from_verified("c11/0.3", &verified).expect("artifact must be created");
    let mut bytes = artifact.encode().expect("artifact must encode");
    let marker = b"\"bits\":6";
    let start = bytes
        .windows(marker.len())
        .position(|window| window == marker)
        .expect("encoded constant must be present");
    bytes[start + marker.len() - 1] = b'7';

    let diagnostic = ArtifactV2::decode_and_verify(&bytes).expect_err("tampering must fail");
    assert_eq!(diagnostic.code, "E-ARTIFACT-DIGEST");
}

#[test]
fn test_artifact_04_unknown_profile_is_rejected() {
    let bytes = artifact_with_profile("future/0.1");

    let diagnostic = ArtifactV2::decode_and_verify(&bytes).expect_err("unknown profile must fail");
    assert_eq!(diagnostic.code, "E-ARTIFACT-PROFILE");
}

#[test]
fn test_artifact_04_v1_format_is_rejected() {
    let mut document = artifact_document();
    document["format"] = json!("utiny.ir.v1");
    let bytes = serde_json::to_vec(&document).unwrap();
    let diagnostic =
        AnyVerifiedArtifact::decode_and_verify(&bytes).expect_err("v1 format must be rejected");
    assert_eq!(diagnostic.code, "E-ARTIFACT-FORMAT");
}

#[test]
fn test_artifact_04_swapped_profile_cannot_change_the_entry_contract() {
    let bytes = artifact_with_profile("go1/0.3");

    let diagnostic =
        ArtifactV2::decode_and_verify(&bytes).expect_err("C11 main is incompatible with Go1");
    assert_eq!(diagnostic.code, "E-IR-ENTRY");
}

#[test]
fn test_artifact_05_oversized_input_is_rejected_before_decode() {
    let bytes = vec![b' '; MAX_ARTIFACT_BYTES + 1];

    let diagnostic = ArtifactV2::decode_and_verify(&bytes).expect_err("oversized input must fail");
    assert_eq!(diagnostic.code, "E-ARTIFACT-SIZE");
}

#[test]
fn test_artifact_03_build_provenance_round_trips() {
    let verified = verify_ir_v2(program_i32(6), "c11/0.3").expect("fixture must be valid");
    let manifest_digest = format!("sha256:{}", "a".repeat(64));
    let artifact = ArtifactV2::from_build("c11/0.3", &verified, "utiny-test", &manifest_digest)
        .expect("artifact must be created");
    let bytes = artifact.encode().expect("artifact must encode");

    let decoded = ArtifactV2::decode_and_verify_for_profile(&bytes, "c11/0.3")
        .expect("matching profile must verify");
    assert_eq!(decoded.compiler_build_id(), Some("utiny-test"));
    assert_eq!(decoded.manifest_digest(), Some(manifest_digest.as_str()));

    let profile_error = ArtifactV2::decode_and_verify_for_profile(&bytes, "go1/0.3")
        .expect_err("different expected profile must fail");
    assert_eq!(profile_error.code, "E-ARTIFACT-PROFILE");
}

#[test]
fn test_artifact_03_rejects_invalid_build_provenance() {
    let verified = verify_ir_v2(program_i32(6), "c11/0.3").expect("fixture must be valid");

    let diagnostic = ArtifactV2::from_build("c11/0.3", &verified, "utiny-test", "invalid-digest")
        .expect_err("manifest digest must use canonical SHA-256 formatting");
    assert_eq!(diagnostic.code, "E-ARTIFACT-PROVENANCE");
}

#[test]
fn test_artifact_03_rejects_invalid_manifest_digest_on_decode() {
    let mut document = artifact_document();
    for digest in ["", "sha256:xyz", "not-a-digest"] {
        document["manifest_digest"] = json!(digest);
        let diagnostic = ArtifactV2::decode_and_verify(&serde_json::to_vec(&document).unwrap())
            .expect_err("present manifest digest must use canonical SHA-256 formatting");
        assert_eq!(diagnostic.code, "E-ARTIFACT-PROVENANCE");
    }
}

#[test]
fn test_artifact_03_envelope_without_provenance_still_runs() {
    let mut document = artifact_document();
    let fields = document.as_object_mut().expect("artifact is an object");
    fields.remove("compiler_build_id");
    fields.remove("manifest_digest");

    let artifact = ArtifactV2::decode_and_verify(&serde_json::to_vec(&document).unwrap())
        .expect("provenance is optional");

    assert_eq!(artifact.compiler_build_id(), None);
    assert_eq!(artifact.manifest_digest(), None);
    assert_eq!(
        execute_v2(artifact.verified(), RunLimitsV2::default()).unwrap(),
        vec![VmValue::Int {
            signed: true,
            width: IntWidth::I32,
            bits: 6,
        }]
    );
}

#[test]
fn test_artifact_04_envelope_format_and_context_are_checked() {
    for (field, value, code) in [
        ("format", json!("utiny.ir.v99"), "E-ARTIFACT-FORMAT"),
        ("target", json!("other-target"), "E-ARTIFACT-CONTEXT"),
        ("snapshot_id", json!("sha256:other"), "E-ARTIFACT-CONTEXT"),
        ("program", Value::Null, "E-ARTIFACT-DECODE"),
    ] {
        let mut document = artifact_document();
        document[field] = value;
        let error = ArtifactV2::decode_and_verify(&serde_json::to_vec(&document).unwrap())
            .expect_err("modified artifact must fail");

        assert_eq!(error.code, code, "{field}");
        assert_eq!(error.category, "project_config", "{field}");
    }
}

#[test]
fn test_artifact_04_rejects_unsupported_profiles_at_the_api_boundary() {
    let verified = verify_ir_v2(program_i32(6), "c11/0.3").expect("fixture must be valid");
    let error = ArtifactV2::from_verified("future/0.1", &verified)
        .expect_err("cannot publish an unsupported profile");
    assert_eq!(error.code, "E-ARTIFACT-PROFILE");

    let bytes = artifact_with_profile("c11/0.3");
    let error = ArtifactV2::decode_and_verify_for_profile(&bytes, "future/0.1")
        .expect_err("cannot request an unsupported profile");
    assert_eq!(error.code, "E-ARTIFACT-PROFILE");
}

#[test]
fn test_artifact_04_go1_unit_entry_round_trips_and_executes() {
    let verified = verify_ir_v2(program_unit(), "go1/0.3").expect("Go1 main has no return value");

    let artifact = ArtifactV2::from_verified("go1/0.3", &verified).unwrap();
    let bytes = artifact.encode().unwrap();
    let decoded = ArtifactV2::decode_and_verify_for_profile(&bytes, "go1/0.3").unwrap();

    assert_eq!(decoded.language_profile(), "go1/0.3");
    assert!(
        execute_v2(decoded.verified(), RunLimitsV2::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn test_artifact_02_a_valid_digest_still_requires_verified_ir() {
    let mut program = program_i32(6);
    program.functions[0].blocks[0].terminator = TerminatorV2::Jump { target: 3 };
    program.functions[0].blocks[0].instructions.clear();
    let mut document = artifact_document();
    document["payload_digest"] = digest_bytes(&serde_json::to_vec(&program).unwrap()).into();
    document["program"] = serde_json::to_value(program).unwrap();

    let error = ArtifactV2::decode_and_verify(&serde_json::to_vec(&document).unwrap())
        .expect_err("matching digest does not validate the control-flow graph");
    assert_eq!(error.code, "E-IR-JUMP");
}

#[test]
fn test_artifact_05_encoded_size_limit_prevents_publishing() {
    let verified = verify_ir_v2(program_i32(6), "c11/0.3").expect("fixture must be valid");
    let provenance = "a".repeat(MAX_ARTIFACT_BYTES);
    let artifact = ArtifactV2::from_build("c11/0.3", &verified, &provenance, "").unwrap();

    let error = artifact
        .encode()
        .expect_err("large artifact cannot be encoded");
    assert_eq!(error.code, "E-ARTIFACT-SIZE");
}

fn artifact_with_profile(profile: &str) -> Vec<u8> {
    let mut document = artifact_document();
    document["format"] = json!(ARTIFACT_FORMAT_V2);
    document["language_profile"] = profile.into();
    serde_json::to_vec(&document).expect("fixture must encode")
}

fn artifact_document() -> Value {
    let verified = verify_ir_v2(program_i32(6), "c11/0.3").expect("fixture must be valid");
    let artifact =
        ArtifactV2::from_verified("c11/0.3", &verified).expect("artifact must be created");
    let bytes = artifact.encode().expect("artifact must encode");
    serde_json::from_slice(&bytes).expect("valid JSON")
}
