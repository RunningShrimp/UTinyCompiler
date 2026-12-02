use serde_json::{Value, json};
use utiny_compiler::ir::artifact::{Artifact, MAX_ARTIFACT_BYTES};
use utiny_compiler::ir::{
    BlockIr, FunctionIr, I32Op, Instruction, Overflow, ProgramIr, Terminator, ValueType, verify_ir,
    verify_ir_go0,
};
use utiny_compiler::source::digest_bytes;
use utiny_compiler::vm::{RunLimits, RunOutcome, execute};

fn program() -> ProgramIr {
    ProgramIr {
        target: "utiny-vm32-v1".to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        functions: vec![FunctionIr {
            name: "main".to_owned(),
            params: Vec::new(),
            return_type: ValueType::I32,
            entry: 0,
            blocks: vec![BlockIr {
                instructions: vec![Instruction::ConstI32(6)],
                terminator: Terminator::Return,
            }],
        }],
    }
}

#[test]
fn test_artifact_01_round_trips_verified_ir_with_digest() {
    let verified = verify_ir(program()).expect("fixture must be valid");
    let artifact =
        Artifact::from_verified("c0-safe/0.1", &verified).expect("artifact must be created");
    let bytes = artifact.encode().expect("artifact must encode");
    let decoded = Artifact::decode_and_verify(&bytes).expect("artifact must verify");

    assert_eq!(decoded.target(), "utiny-vm32-v1");
    assert_eq!(decoded.snapshot_id(), "sha256:test");
    assert_eq!(decoded.language_profile(), "c0-safe/0.1");
    assert_eq!(decoded.compiler_build_id(), None);
    assert_eq!(decoded.manifest_digest(), None);
}

#[test]
fn test_artifact_02_tampered_payload_is_rejected() {
    let verified = verify_ir(program()).expect("fixture must be valid");
    let artifact =
        Artifact::from_verified("c0-safe/0.1", &verified).expect("artifact must be created");
    let mut bytes = artifact.encode().expect("artifact must encode");
    let marker = b"\"value\": 6";
    let start = bytes
        .windows(marker.len())
        .position(|window| window == marker)
        .expect("encoded constant must be present");
    bytes[start + marker.len() - 1] = b'7';

    let diagnostic = Artifact::decode_and_verify(&bytes).expect_err("tampering must fail");
    assert_eq!(diagnostic.code, "E-ARTIFACT-DIGEST");
}

// TEST-IR-02: Faulting arithmetic in an artifact needs an original source location.
#[test]
fn test_artifact_02_rejects_arithmetic_without_a_source_span() {
    let mut program = program();
    program.functions[0].blocks[0].instructions.extend([
        Instruction::ConstI32(0),
        Instruction::I32Op {
            op: I32Op::Div,
            overflow: Overflow::Checked,
        },
    ]);
    let verified = verify_ir(program.clone()).expect("handwritten IR can verify for VM tests");
    let error = Artifact::from_verified("c0-safe/0.1", &verified)
        .expect_err("source-free arithmetic cannot be published");
    assert_eq!(error.code, "E-IR-SOURCE-SPAN");

    let mut document: serde_json::Value =
        serde_json::from_slice(&artifact_with_profile("c0-safe/0.1")).unwrap();
    document["payload_digest"] =
        utiny_compiler::source::digest_bytes(&serde_json::to_vec(&program).unwrap()).into();
    document["program"] = serde_json::to_value(&program).unwrap();
    let error = Artifact::decode_and_verify(&serde_json::to_vec(&document).unwrap())
        .expect_err("source-free arithmetic cannot be imported");
    assert_eq!(error.code, "E-IR-SOURCE-SPAN");
}

#[test]
fn test_artifact_04_unknown_profile_is_rejected() {
    let bytes = artifact_with_profile("future/0.1");

    let diagnostic = Artifact::decode_and_verify(&bytes).expect_err("unknown profile must fail");
    assert_eq!(diagnostic.code, "E-ARTIFACT-PROFILE");
}

#[test]
fn test_artifact_04_swapped_profile_cannot_change_the_entry_contract() {
    let bytes = artifact_with_profile("go0/0.1");

    let diagnostic =
        Artifact::decode_and_verify(&bytes).expect_err("C0 main is incompatible with Go0");
    assert_eq!(diagnostic.code, "E-ARTIFACT-PROFILE");
}

#[test]
fn test_artifact_05_oversized_input_is_rejected_before_decode() {
    let bytes = vec![b' '; 16 * 1024 * 1024 + 1];

    let diagnostic = Artifact::decode_and_verify(&bytes).expect_err("oversized input must fail");
    assert_eq!(diagnostic.code, "E-ARTIFACT-SIZE");
}

#[test]
fn test_artifact_03_build_provenance_round_trips() {
    let verified = verify_ir(program()).expect("fixture must be valid");
    let manifest_digest = format!("sha256:{}", "a".repeat(64));
    let artifact = Artifact::from_build("c0-safe/0.1", &verified, "utiny-test", &manifest_digest)
        .expect("artifact must be created");
    let bytes = artifact.encode().expect("artifact must encode");

    let decoded = Artifact::decode_and_verify_for_profile(&bytes, "c0-safe/0.1")
        .expect("matching profile must verify");
    assert_eq!(decoded.compiler_build_id(), Some("utiny-test"));
    assert_eq!(decoded.manifest_digest(), Some(manifest_digest.as_str()));

    let profile_error = Artifact::decode_and_verify_for_profile(&bytes, "go0/0.1")
        .expect_err("different expected profile must fail");
    assert_eq!(profile_error.code, "E-ARTIFACT-PROFILE");
}

#[test]
fn test_artifact_03_rejects_invalid_build_provenance() {
    let verified = verify_ir(program()).expect("fixture must be valid");

    let diagnostic = Artifact::from_build("c0-safe/0.1", &verified, "utiny-test", "invalid-digest")
        .expect_err("manifest digest must use canonical SHA-256 formatting");
    assert_eq!(diagnostic.code, "E-ARTIFACT-PROVENANCE");
}

#[test]
fn test_artifact_03_rejects_invalid_manifest_digest_on_decode() {
    let mut document = artifact_document();
    for digest in ["", "sha256:xyz", "not-a-digest"] {
        document["manifest_digest"] = json!(digest);
        let diagnostic = Artifact::decode_and_verify(&serde_json::to_vec(&document).unwrap())
            .expect_err("present manifest digest must use canonical SHA-256 formatting");
        assert_eq!(diagnostic.code, "E-ARTIFACT-PROVENANCE");
    }
}

#[test]
fn test_artifact_03_legacy_envelope_without_provenance_still_runs() {
    let mut document = artifact_document();
    let fields = document.as_object_mut().expect("artifact is an object");
    fields.remove("compiler_build_id");
    fields.remove("manifest_digest");

    let artifact = Artifact::decode_and_verify(&serde_json::to_vec(&document).unwrap())
        .expect("provenance is optional in v1");

    assert_eq!(artifact.compiler_build_id(), None);
    assert_eq!(artifact.manifest_digest(), None);
    assert_eq!(
        execute(artifact.verified(), RunLimits::default()).unwrap(),
        RunOutcome::I32(6)
    );
}

#[test]
fn test_artifact_04_envelope_format_and_context_are_checked() {
    for (field, value, code) in [
        ("format", json!("utiny.ir.v2"), "E-ARTIFACT-FORMAT"),
        ("target", json!("other-target"), "E-ARTIFACT-CONTEXT"),
        ("snapshot_id", json!("sha256:other"), "E-ARTIFACT-CONTEXT"),
        ("program", Value::Null, "E-ARTIFACT-DECODE"),
    ] {
        let mut document = artifact_document();
        document[field] = value;
        let error = Artifact::decode_and_verify(&serde_json::to_vec(&document).unwrap())
            .expect_err("modified artifact must fail");

        assert_eq!(error.code, code, "{field}");
        assert_eq!(error.category, "project_config", "{field}");
    }
}

#[test]
fn test_artifact_04_rejects_unsupported_profiles_at_the_api_boundary() {
    let verified = verify_ir(program()).expect("fixture must be valid");
    let error = Artifact::from_verified("future/0.1", &verified)
        .expect_err("cannot publish an unsupported profile");
    assert_eq!(error.code, "E-ARTIFACT-PROFILE");

    let bytes = artifact_with_profile("c0-safe/0.1");
    let error = Artifact::decode_and_verify_for_profile(&bytes, "future/0.1")
        .expect_err("cannot request an unsupported profile");
    assert_eq!(error.code, "E-ARTIFACT-PROFILE");
}

#[test]
fn test_artifact_04_go0_unit_entry_round_trips_and_executes() {
    let mut program = program();
    program.functions[0].return_type = ValueType::Unit;
    program.functions[0].blocks[0].instructions.clear();
    let verified = verify_ir_go0(program).expect("Go0 main has no return value");

    let artifact = Artifact::from_verified("go0/0.1", &verified).unwrap();
    let bytes = artifact.encode().unwrap();
    let decoded = Artifact::decode_and_verify_for_profile(&bytes, "go0/0.1").unwrap();

    assert_eq!(decoded.language_profile(), "go0/0.1");
    assert_eq!(
        execute(decoded.verified(), RunLimits::default()).unwrap(),
        RunOutcome::Unit
    );
}

#[test]
fn test_artifact_02_a_valid_digest_still_requires_verified_ir() {
    let mut program = program();
    program.functions[0].blocks[0].terminator = Terminator::Jump { target: 3 };
    program.functions[0].blocks[0].instructions.clear();
    let mut document = artifact_document();
    document["payload_digest"] = digest_bytes(&serde_json::to_vec(&program).unwrap()).into();
    document["program"] = serde_json::to_value(program).unwrap();

    let error = Artifact::decode_and_verify(&serde_json::to_vec(&document).unwrap())
        .expect_err("matching digest does not validate the control-flow graph");
    assert_eq!(error.code, "E-IR-JUMP");
}

#[test]
fn test_artifact_05_encoded_size_limit_prevents_publishing() {
    let verified = verify_ir(program()).expect("fixture must be valid");
    let provenance = "a".repeat(MAX_ARTIFACT_BYTES);
    let artifact = Artifact::from_build("c0-safe/0.1", &verified, &provenance, "").unwrap();

    let error = artifact
        .encode()
        .expect_err("large artifact cannot be encoded");
    assert_eq!(error.code, "E-ARTIFACT-SIZE");
}

fn artifact_with_profile(profile: &str) -> Vec<u8> {
    let mut document = artifact_document();
    document["language_profile"] = profile.into();
    serde_json::to_vec(&document).expect("fixture must encode")
}

fn artifact_document() -> Value {
    let verified = verify_ir(program()).expect("fixture must be valid");
    let artifact =
        Artifact::from_verified("c0-safe/0.1", &verified).expect("artifact must be created");
    let bytes = artifact.encode().expect("artifact must encode");
    serde_json::from_slice(&bytes).expect("valid JSON")
}
