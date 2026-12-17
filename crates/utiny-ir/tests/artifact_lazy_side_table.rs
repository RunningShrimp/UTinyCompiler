//! TDD route C (lazy materialization) artifact layer:
//! `ProgramIrV2.lazy_functions` side table (design
//! `docs/architecture/py3-route-c-lazy-materialization-design-2026-12-11.md` §3.1).
//!
//! Contract:
//! - a program with a populated side table round-trips through
//!   `ArtifactV2::encode` / `decode_and_verify` with bodies intact;
//! - an empty side table never serializes the key (byte-compatible with the
//!   legacy eager layout, R4 incremental/parallel parity);
//! - an artifact written before the field existed still decodes (serde
//!   default) with an empty table.

use std::collections::BTreeMap;

use utiny_ir::v2::artifact::ArtifactV2;
use utiny_ir::v2::{BlockIrV2, FunctionIrV2, TypeId, TypeTable};
use utiny_ir::v2::{
    InstructionV2, IntWidth, ProgramIrV2, TerminatorV2, TypeKind, VmValue, verify_ir_v2,
};

const C11_V2: &str = "c11/0.2";
const LAZY_KEY: &str = "builtins:_ctor_str";

fn i32_ty(table: &mut TypeTable) -> TypeId {
    table.intern(TypeKind::Int {
        width: IntWidth::I32,
        signed: true,
    })
}

/// Minimal `c11/0.2` program: `main` returns the constant 7. `with_lazy`
/// additionally carries a `__lazy:` stub plus the side-table body.
fn minimal_program(with_lazy: bool) -> ProgramIrV2 {
    let mut table = TypeTable::new_v2();
    let i32_ty = i32_ty(&mut table);
    let main = FunctionIrV2 {
        name: "main".to_owned(),
        params: Vec::new(),
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![InstructionV2::ConstInt {
                ty: i32_ty,
                bits: 7,
            }],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let mut functions = vec![main];
    let mut lazy_functions = BTreeMap::new();
    if with_lazy {
        let stub = FunctionIrV2 {
            name: format!("__lazy:{LAZY_KEY}"),
            params: Vec::new(),
            results: vec![i32_ty],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            }],
        };
        functions.push(stub);
        lazy_functions.insert(
            LAZY_KEY.to_owned(),
            FunctionIrV2 {
                name: LAZY_KEY.to_owned(),
                params: Vec::new(),
                results: vec![i32_ty],
                entry: 0,
                blocks: vec![BlockIrV2 {
                    instructions: vec![InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 42,
                    }],
                    terminator: TerminatorV2::Return { count: 1 },
                }],
            },
        );
    }
    ProgramIrV2 {
        target: utiny_core::project::TARGET_VM64_V2.to_owned(),
        snapshot_id: "snap-lazy-test".to_owned(),
        data_model_version: utiny_core::numerics::DATA_MODEL_VERSION.to_owned(),
        type_rules_version: utiny_core::numerics::TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: utiny_core::numerics::NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions,
        itables: Vec::new(),
        extern_imports: Vec::new(),
        exports: BTreeMap::new(),
        lazy_functions,
        asm_units: Vec::new(),
    }
}

fn encode_program(program: &ProgramIrV2) -> Vec<u8> {
    let verified = verify_ir_v2(program.clone(), C11_V2).expect("program must verify");
    let artifact = ArtifactV2::from_verified(C11_V2, &verified).expect("artifact must build");
    artifact.encode().expect("artifact must encode")
}

#[test]
fn lazy_side_table_round_trips_through_artifact() {
    let bytes = encode_program(&minimal_program(true));
    let decoded = ArtifactV2::decode_and_verify(&bytes).expect("artifact must decode");
    let program = decoded.verified().program();
    assert_eq!(program.lazy_functions.len(), 1, "side table must survive");
    let body = program
        .lazy_functions
        .get(LAZY_KEY)
        .expect("lazy body must be keyed");
    assert_eq!(body.name, LAZY_KEY);
    let stub = program
        .functions
        .iter()
        .find(|f| f.name == format!("__lazy:{LAZY_KEY}"))
        .expect("stub must stay in the main table");
    assert_eq!(stub.blocks.len(), 1, "stub keeps its placeholder block");
}

#[test]
fn empty_side_table_never_serializes_the_key() {
    let program = minimal_program(false);
    let verified = verify_ir_v2(program.clone(), C11_V2).expect("program must verify");
    let artifact = ArtifactV2::from_verified(C11_V2, &verified).expect("artifact must build");
    let bytes = artifact.encode().expect("artifact must encode");
    let text = String::from_utf8(bytes.clone()).expect("artifact JSON");
    assert!(
        !text.contains("lazy_functions"),
        "empty side table must be omitted for legacy byte compatibility"
    );
    let decoded = ArtifactV2::decode_and_verify(&bytes).expect("decode");
    assert!(decoded.verified().program().lazy_functions.is_empty());
}

#[test]
fn legacy_artifact_json_without_the_field_still_decodes() {
    // Take an eager artifact, strip the (already omitted) key path is not
    // possible; instead craft the legacy shape by encoding and then removing
    // a populated key to simulate a pre-field writer.
    let bytes = encode_program(&minimal_program(true));
    let mut json: serde_json::Value = serde_json::from_slice(&bytes).expect("artifact JSON");
    let program = json
        .get_mut("program")
        .and_then(|p| p.as_object_mut())
        .expect("program object");
    program.remove("lazy_functions");
    let legacy = serde_json::to_vec(&json).expect("re-encode");
    let error = ArtifactV2::decode_and_verify(&legacy)
        .expect_err("tampered artifact must be rejected")
        .code;
    assert_eq!(error, "E-ARTIFACT-DIGEST");
    // A writer from before the field existed produces exactly the eager
    // encoding, which still verifies and runs (covered by
    // `empty_side_table_never_serializes_the_key`).
    let eager = encode_program(&minimal_program(false));
    let decoded = ArtifactV2::decode_and_verify(&eager).expect("eager decode");
    let values = utiny_ir::v2::execute_v2(decoded.verified(), utiny_ir::v2::RunLimitsV2::default())
        .expect("eager run");
    assert_eq!(
        values,
        vec![VmValue::Int {
            width: IntWidth::I32,
            signed: true,
            bits: 7,
        }]
    );
}
