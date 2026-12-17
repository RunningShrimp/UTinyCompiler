//! Phase 2 P2-2 red tests: `HIR → LIR` lowering — stack-based `utiny.ir.v2`
//! functions lowered to valid SSA `utiny_lir::LirFunction` (`ADR-018` Phase 2
//! pillar 1, `tests/lir_p2_2_hir_lower.rs`).
//!
//! Strict TDD (AGENTS.md R2): must FAIL before the lowering exists and PASS
//! after. Every lowered function must satisfy `verify_lir_ssa`.

use std::collections::BTreeMap;
use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::TARGET_VM64_V2;
use utiny_ir::v2::types::{TypeId, TypeTable};
use utiny_ir::v2::{
    BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, TerminatorV2, verify_ir_v2,
};
use utiny_ir::v2::{IntOp, OverflowMode};
use utiny_lir::verify_lir_ssa;

fn span() -> SourceSpan {
    SourceSpan {
        file: "m.mlang".to_owned(),
        start: 0,
        end: 1,
    }
}

fn i32_ty() -> TypeId {
    TypeId(6)
}

fn make_program(fn_name: &str, insts: Vec<InstructionV2>, term: TerminatorV2) -> ProgramIrV2 {
    let table = TypeTable::new_v2();
    let i32 = i32_ty();
    ProgramIrV2 {
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![FunctionIrV2 {
            name: fn_name.to_owned(),
            params: vec![],
            results: vec![i32],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: insts,
                terminator: term,
            }],
        }],
        itables: vec![],
        asm_units: Vec::new(),
        extern_imports: vec![],
        lazy_functions: BTreeMap::new(),
        exports: Default::default(),
    }
}

fn ensure_minilang() {
    use utiny_core::project::{
        EntrySignaturePolicy, IrVersion, ProfileDescriptor, register_profile_descriptor,
    };
    register_profile_descriptor(ProfileDescriptor {
        profile: "minilang/0.1".to_owned(),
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

// P2-2-01: `const + const + add -> return` lowers to a valid SSA function.
#[test]
fn test_lir_p2_2_01_const_add_return() {
    ensure_minilang();
    let prog = make_program(
        "main",
        vec![
            InstructionV2::ConstInt {
                ty: i32_ty(),
                bits: 40,
            },
            InstructionV2::ConstInt {
                ty: i32_ty(),
                bits: 2,
            },
            InstructionV2::IntOpAt {
                ty: i32_ty(),
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: span(),
            },
        ],
        TerminatorV2::Return { count: 1 },
    );
    let verified = verify_ir_v2(prog, "minilang/0.1").expect("valid ir");
    let lir = utiny_lir::lower::lower_program_to_lir(&verified).expect("lower to lir");
    let main = lir.iter().find(|f| f.name == "main").expect("main fn");
    verify_lir_ssa(main).expect("lowered main must be valid SSA");
    // 2 consts + 1 add = at least 3 instructions before the return.
    assert!(
        main.blocks[0].insts.len() >= 3,
        "expected >=3 insts, got {}",
        main.blocks[0].insts.len()
    );
}

// P2-2-02: compare + branch lowers to a two-successor CFG with a bool cmp.
#[test]
fn test_lir_p2_2_02_compare_branch_cfg() {
    ensure_minilang();
    // entry: a=1, b=2, c = (a < b); branch c -> then/else ; then: return 10 ; else: return 20
    let i32 = i32_ty();
    let entry = BlockIrV2 {
        instructions: vec![
            InstructionV2::ConstInt { ty: i32, bits: 1 },
            InstructionV2::ConstInt { ty: i32, bits: 2 },
            InstructionV2::CompareAt {
                ty: i32,
                op: utiny_ir::v2::inst::CompareOpV2::Lt,
                source: span(),
            },
        ],
        terminator: TerminatorV2::Branch {
            if_true: 1,
            if_false: 2,
        },
    };
    let then_b = BlockIrV2 {
        instructions: vec![InstructionV2::ConstInt { ty: i32, bits: 10 }],
        terminator: TerminatorV2::Return { count: 1 },
    };
    let else_b = BlockIrV2 {
        instructions: vec![InstructionV2::ConstInt { ty: i32, bits: 20 }],
        terminator: TerminatorV2::Return { count: 1 },
    };
    let table = TypeTable::new_v2();
    let prog = ProgramIrV2 {
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:t2".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: vec![],
            results: vec![i32],
            entry: 0,
            blocks: vec![entry, then_b, else_b],
        }],
        itables: vec![],
        asm_units: Vec::new(),
        extern_imports: vec![],
        lazy_functions: BTreeMap::new(),
        exports: Default::default(),
    };
    let verified = verify_ir_v2(prog, "minilang/0.1").expect("valid ir");
    let lir = utiny_lir::lower::lower_program_to_lir(&verified).expect("lower to lir");
    let main = lir.iter().find(|f| f.name == "main").expect("main fn");
    verify_lir_ssa(main).expect("lowered main must be valid SSA");
    // Entry must end in a Branch on a bool cmp value.
    assert!(matches!(
        main.blocks[0].terminator,
        utiny_lir::LirTerminator::Branch { .. }
    ));
}

// P2-2-03: type mapping — i32 constants map to LirType::I32.
#[test]
fn test_lir_p2_2_03_int_type_mapping() {
    ensure_minilang();
    let prog = make_program(
        "main",
        vec![InstructionV2::ConstInt {
            ty: i32_ty(),
            bits: 7,
        }],
        TerminatorV2::Return { count: 1 },
    );
    let verified = verify_ir_v2(prog, "minilang/0.1").expect("valid ir");
    let lir = utiny_lir::lower::lower_program_to_lir(&verified).expect("lower to lir");
    let main = &lir[0];
    let has_i32_const = main.blocks[0].insts.iter().any(|i| {
        matches!(
            i,
            utiny_lir::LirInst::ConstInt {
                ty: utiny_lir::LirType::I32,
                ..
            }
        )
    });
    assert!(has_i32_const, "expected an I32 ConstInt in lowered LIR");
}
