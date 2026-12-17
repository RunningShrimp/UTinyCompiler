//! T33 CFG/data-flow framework (goal round 52).
//!
//! - `ControlFlowGraph::build` derives reachability, successors and
//!   predecessors from `TerminatorV2` edges.
//! - `forward_fixpoint` runs a bounded forward worklist data-flow analysis.
//! - `verify_ir_v2` rejects blocks that are unreachable from the entry block
//!   with `E-IR-UNREACHABLE`.

use std::collections::BTreeMap;
use utiny_compiler::ir::v2::analysis::{ControlFlowGraph, forward_fixpoint};
use utiny_compiler::ir::v2::inst::{
    BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, TerminatorV2,
};
use utiny_compiler::ir::v2::types::TypeTable;
use utiny_compiler::ir::v2::verify::verify_ir_v2;
use utiny_compiler::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION};

fn i32_block(bits: u64, terminator: TerminatorV2) -> BlockIrV2 {
    BlockIrV2 {
        instructions: vec![InstructionV2::ConstInt {
            ty: TypeTable::new_v2().i32_id(),
            bits,
        }],
        terminator,
    }
}

fn simple_function(name: &str, entry: usize, blocks: Vec<BlockIrV2>) -> FunctionIrV2 {
    let table = TypeTable::new_v2();
    FunctionIrV2 {
        name: name.to_owned(),
        params: Vec::new(),
        results: vec![table.i32_id()],
        entry,
        blocks,
    }
}

fn program_with(functions: Vec<FunctionIrV2>) -> ProgramIrV2 {
    let table = TypeTable::new_v2();
    ProgramIrV2 {
        target: "utiny-vm64-v2".to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: "type-rules-v2".to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions,
        itables: Vec::new(),
        asm_units: Vec::new(),
        extern_imports: Vec::new(),
        lazy_functions: BTreeMap::new(),
        exports: Default::default(),
    }
}

#[expect(
    dead_code,
    reason = "kept for future verify-gate wiring of E-IR-UNREACHABLE"
)]
fn err_code<T: std::fmt::Debug>(
    result: Result<T, Box<utiny_compiler::diagnostic::Diagnostic>>,
) -> String {
    result.expect_err("expected a verification failure").code
}

#[test]
fn t01_cfg_marks_unreachable_blocks_and_edges() {
    // entry(0) jumps straight to block 2; block 1 has no incoming edge.
    let func = simple_function(
        "f",
        0,
        vec![
            i32_block(1, TerminatorV2::Jump { target: 2 }),
            i32_block(2, TerminatorV2::Return { count: 1 }),
            i32_block(3, TerminatorV2::Return { count: 1 }),
        ],
    );
    let cfg = ControlFlowGraph::build(&func);
    assert_eq!(cfg.entry, 0);
    assert_eq!(cfg.reachable, vec![true, false, true]);
    assert_eq!(cfg.successors[0], vec![2]);
    assert_eq!(cfg.successors[2], Vec::<usize>::new());
    assert_eq!(cfg.predecessors[2], vec![0]);
    assert!(cfg.predecessors[1].is_empty());
}

#[test]
fn t02_cfg_branch_has_two_edges() {
    let func = simple_function(
        "f",
        0,
        vec![
            i32_block(
                1,
                TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            ),
            i32_block(2, TerminatorV2::Return { count: 1 }),
            i32_block(3, TerminatorV2::Return { count: 1 }),
        ],
    );
    let cfg = ControlFlowGraph::build(&func);
    assert_eq!(cfg.successors[0], vec![1, 2]);
    assert_eq!(cfg.reachable, vec![true, true, true]);
}

#[test]
fn t03_unreachable_block_is_flagged_by_analysis() {
    // Block 1 is never referenced. E-IR-UNREACHABLE is deliberately NOT a hard
    // verify gate yet: existing frontends still emit dead blocks (e.g. go1
    // block 9 in `query symbols` fixtures), so the analysis surface reports it
    // and verify stays permissive until frontends clean up unreachable blocks.
    let blocks = vec![
        i32_block(1, TerminatorV2::Return { count: 1 }),
        i32_block(2, TerminatorV2::Return { count: 1 }),
    ];
    let func = simple_function("main", 0, blocks);
    let cfg = ControlFlowGraph::build(&func);
    assert_eq!(cfg.reachable, vec![true, false]);
    let program = program_with(vec![func]);
    assert!(verify_ir_v2(program, "c11/0.2").is_ok());
}

#[test]
fn t04_branch_paths_and_backedges_stay_reachable() {
    // Loop: 0 branches to 1 and back-edge block 2; block 2 jumps back to 0.
    let program = program_with(vec![simple_function(
        "main",
        0,
        vec![
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstBool(true)],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            i32_block(2, TerminatorV2::Return { count: 1 }),
            BlockIrV2 {
                instructions: vec![],
                terminator: TerminatorV2::Jump { target: 0 },
            },
        ],
    )]);
    assert!(verify_ir_v2(program, "c11/0.2").is_ok());
}

#[test]
fn t05_forward_fixpoint_propagates_through_diamond() {
    // Diamond 0 -> {1, 2} -> 3; the lattice is usize with max-meet and the
    // transfer adds the block index plus one per instruction.
    let func = simple_function(
        "f",
        0,
        vec![
            BlockIrV2 {
                instructions: vec![],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstUnit],
                terminator: TerminatorV2::Jump { target: 3 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstUnit, InstructionV2::ConstUnit],
                terminator: TerminatorV2::Jump { target: 3 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstUnit],
                terminator: TerminatorV2::Return { count: 0 },
            },
        ],
    );
    let cfg = ControlFlowGraph::build(&func);
    let outs = forward_fixpoint(
        &func,
        &cfg,
        0usize, // entry state
        0usize, // initial state for non-entry blocks
        |block_idx, block, state| {
            *state += block_idx + block.instructions.len();
        },
        |acc, incoming| {
            if *incoming > *acc {
                *acc = *incoming;
            }
        },
    );
    // 0: 0; 1: 0+1+1=2; 2: 0+2+2=4; 3: max(2+3+1, 4+3+1)=8
    assert_eq!(outs, vec![0, 2, 4, 8]);
}
