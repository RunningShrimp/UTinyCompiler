//! Shared helpers for the 0.8 Phase 2 LIR tests (P2-3 PassManager, P2-4
//! c11-emit backend): build a C11 project with the real frontend, lower it to
//! LIR, run the utiny-vm64-v2 VM (the oracle) and the test-only LIR
//! interpreter, and inspect LIR functions.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::lir_interp::{InterpError, LirInterp, Val};
use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_lir::passes::LirPass;
use utiny_lir::{LirFunction, LirInst, LirTerminator, Reg, verify_lir_ssa};

pub const C11_MANIFEST: &str = "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}";

pub struct TempProject(pub PathBuf);

impl TempProject {
    pub fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-lir-p23-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    pub fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Builds `src` as the single `main.c` of a C11 project.
pub fn build_c11(p: &TempProject, src: &str) -> BuildOutcome {
    p.write("main.c", src);
    p.write("project.json", C11_MANIFEST);
    build_manifest(p)
}

pub fn build_manifest(p: &TempProject) -> BuildOutcome {
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect("c11 frontend build must succeed")
}

pub fn verified_v2(outcome: &BuildOutcome) -> &utiny_compiler::ir::v2::VerifiedIrV2 {
    match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    }
}

pub fn lower_all(outcome: &BuildOutcome) -> Vec<LirFunction> {
    let funcs = utiny_lir::lower::lower_program_to_lir(verified_v2(outcome))
        .expect("C-family core program must lower to LIR");
    assert!(!funcs.is_empty(), "lowering produced no functions");
    verify_all(&funcs);
    funcs
}

/// Every function must satisfy `verify_lir_ssa` (ADR-018 pillar 2).
pub fn verify_all(funcs: &[LirFunction]) {
    for f in funcs {
        verify_lir_ssa(f)
            .unwrap_or_else(|e| panic!("function {} must be valid SSA: {e:?}", f.name));
    }
}

pub fn vm_exit_and_stdout(outcome: &BuildOutcome) -> (i32, Vec<u8>) {
    let exec = execute_v2_with_output(verified_v2(outcome), RunLimitsV2::default())
        .expect("VM execution must succeed");
    (exit_of(&exec.values), exec.stdout)
}

pub fn lir_exit_and_stdout(funcs: &[LirFunction]) -> (i32, Vec<u8>) {
    let out = LirInterp::new(funcs)
        .run("main", Vec::new())
        .expect("LIR interpreter must run main");
    let exit = match out.values.first() {
        Some(Val { bits, .. }) => *bits as i64 as i32,
        None => 0,
    };
    (exit, out.stdout)
}

fn exit_of(values: &[VmValue]) -> i32 {
    match values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    }
}

/// What the VM (the oracle) produced for a program: a normal exit or a fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VmOutcome {
    Exit(i32, Vec<u8>),
    Trap(String),
}

pub fn vm_outcome(outcome: &BuildOutcome) -> VmOutcome {
    match execute_v2_with_output(verified_v2(outcome), RunLimitsV2::default()) {
        Ok(exec) => VmOutcome::Exit(exit_of(&exec.values), exec.stdout),
        Err(diag) => VmOutcome::Trap(diag.code),
    }
}

pub fn lir_outcome(funcs: &[LirFunction]) -> Result<(i32, Vec<u8>), InterpError> {
    let out = LirInterp::new(funcs).run("main", Vec::new())?;
    let exit = match out.values.first() {
        Some(Val { bits, .. }) => *bits as i64 as i32,
        None => 0,
    };
    Ok((exit, out.stdout))
}

/// ADR-018 pillar 2: the (optimized) LIR must mean exactly what the VM says -
/// same exit status and stdout bytes, or the same runtime fault code.
pub fn assert_matches_vm(outcome: &BuildOutcome, funcs: &[LirFunction], tag: &str) {
    let vm = vm_outcome(outcome);
    let lir = lir_outcome(funcs);
    match (&vm, &lir) {
        (VmOutcome::Exit(ve, vo), Ok((le, lo))) => assert_eq!(
            (*ve, vo),
            (*le, lo),
            "VM and LIR disagree for {tag}: vm=({ve}, {:?}) lir=({le}, {:?})",
            String::from_utf8_lossy(vo),
            String::from_utf8_lossy(lo)
        ),
        (VmOutcome::Trap(code), Err(InterpError::Trap(lcode))) => assert_eq!(
            lcode, code,
            "LIR trap code must be the VM fault code for {tag}"
        ),
        (VmOutcome::Trap(code), other) => {
            panic!("VM faulted with {code} for {tag} but the LIR gave {other:?}")
        }
        (other, Err(err)) => panic!("VM gave {other:?} for {tag} but the LIR gave {err:?}"),
    }
}

/// Runs one pass through the `PassManager` verification (SSA before + after)
/// and returns whether the pass changed anything.
pub fn run_pass(module: &mut Vec<LirFunction>, mut pass: impl LirPass + 'static) -> bool {
    utiny_lir::passes::run_pass_checked(&mut pass, module)
        .unwrap_or_else(|e| panic!("pass must keep SSA: {e:?}"))
        .changed
}

pub fn dst_of(inst: &LirInst) -> Option<u32> {
    match inst {
        LirInst::ConstInt { dst, .. }
        | LirInst::ConstBool { dst, .. }
        | LirInst::ConstFloat { dst, .. }
        | LirInst::ConstDyn { dst, .. }
        | LirInst::ConstFunc { dst, .. }
        | LirInst::MakeClosure { dst, .. }
        | LirInst::Alloca { dst, .. }
        | LirInst::CellAddr { dst, .. }
        | LirInst::BinOp { dst, .. }
        | LirInst::UnOp { dst, .. }
        | LirInst::Cmp { dst, .. }
        | LirInst::Cast { dst, .. }
        | LirInst::Gep { dst, .. }
        | LirInst::PtrDiff { dst, .. }
        | LirInst::Load { dst, .. }
        | LirInst::Phi { dst, .. }
        | LirInst::DynBox { dst, .. }
        | LirInst::DynUnbox { dst, .. }
        | LirInst::DynUnary { dst, .. }
        | LirInst::DynBinary { dst, .. }
        | LirInst::Select { dst, .. }
        | LirInst::Str { dst, .. }
        | LirInst::VaArg { dst, .. }
        | LirInst::FrameAddr { dst, .. }
        | LirInst::ReturnAddr { dst, .. } => Some(dst.0),
        LirInst::Call { dst, .. }
        | LirInst::CallIndirect { dst, .. }
        | LirInst::DynContainer { dst, .. }
        | LirInst::Slice { dst, .. }
        | LirInst::Map { dst, .. }
        | LirInst::Interface { dst, .. }
        | LirInst::Chan { dst, .. }
        | LirInst::Exception { dst, .. } => dst.map(|d| d.0),
        LirInst::Store { .. }
        | LirInst::Asm { .. }
        | LirInst::Spawn { .. }
        | LirInst::DeferPush { .. }
        | LirInst::DeferRun
        | LirInst::MarkVariadic
        | LirInst::VaStart { .. }
        | LirInst::VaEnd { .. }
        | LirInst::VaCopy { .. } => None,
    }
}

/// Registers defined by the instructions of block `block` (in order).
pub fn defs_in(f: &LirFunction, block: usize) -> Vec<u32> {
    f.blocks
        .iter()
        .find(|b| b.id == block)
        .unwrap_or_else(|| panic!("function {} has no block {block}", f.name))
        .insts
        .iter()
        .filter_map(dst_of)
        .collect()
}

pub fn def_block(f: &LirFunction, reg: u32) -> Option<usize> {
    f.blocks
        .iter()
        .find(|b| b.insts.iter().any(|i| dst_of(i) == Some(reg)))
        .map(|b| b.id)
}

pub fn count_insts(funcs: &[LirFunction], pred: impl Fn(&LirInst) -> bool) -> usize {
    funcs
        .iter()
        .map(|f| {
            f.blocks
                .iter()
                .map(|b| b.insts.iter().filter(|i| pred(i)).count())
                .sum::<usize>()
        })
        .sum()
}

pub fn count_calls(funcs: &[LirFunction], callee: &str) -> usize {
    count_insts(
        funcs,
        |i| matches!(i, LirInst::Call { callee: c, .. } if c == callee),
    )
}

/// A user function by its source name: `add` matches `__m0_add` and `add`.
pub fn function_named<'a>(funcs: &'a [LirFunction], short: &str) -> &'a LirFunction {
    funcs
        .iter()
        .find(|f| f.name == short || f.name.ends_with(&format!("_{short}")))
        .unwrap_or_else(|| {
            panic!(
                "no function named {short} in {:?}",
                funcs.iter().map(|f| f.name.as_str()).collect::<Vec<_>>()
            )
        })
}

/// Block ids reachable from `start` following terminator edges.
pub fn reachable_from(f: &LirFunction, start: usize) -> BTreeSet<usize> {
    let mut seen = BTreeSet::new();
    let mut work = vec![start];
    while let Some(id) = work.pop() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(b) = f.blocks.iter().find(|b| b.id == id) {
            work.extend(terminator_targets(&b.terminator));
        }
    }
    seen
}

pub fn terminator_targets(t: &LirTerminator) -> Vec<usize> {
    match t {
        LirTerminator::Jump(t) => vec![*t],
        LirTerminator::Branch {
            if_true, if_false, ..
        } => vec![*if_true, *if_false],
        LirTerminator::AsmGoto {
            targets,
            fallthrough,
            ..
        } => {
            let mut out = targets.clone();
            out.push(*fallthrough);
            out
        }
        LirTerminator::Return(_) | LirTerminator::Trap { .. } | LirTerminator::Unreachable => {
            Vec::new()
        }
    }
}

/// Every runtime fault code a function can still trap with.
pub fn trap_codes(f: &LirFunction) -> Vec<String> {
    f.blocks
        .iter()
        .filter_map(|b| match &b.terminator {
            LirTerminator::Trap { code } => Some(code.clone()),
            _ => None,
        })
        .collect()
}

pub fn reg(n: u32) -> Reg {
    Reg(n)
}
