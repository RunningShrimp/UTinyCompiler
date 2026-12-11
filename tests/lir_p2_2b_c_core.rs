//! Phase 2 P2-2b red tests: HIR to LIR lowering for the C-family core of
//! utiny.ir.v2 - calls, pointer memory, aggregates, floats, real casts and real
//! alloca local slots (ADR-018 Phase 2 pillar 1).
//!
//! Strict TDD (AGENTS.md R2): this suite must FAIL before the P2-2b lowering
//! exists and PASS after. Every lowered function must satisfy verify_lir_ssa,
//! and the utiny-vm64-v2 VM must agree with the test-only LIR interpreter.

mod common;

use std::fs;
use std::path::PathBuf;

use common::lir_interp::{InterpError, LirInterp, Val};
use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_core::project::{CPP20_PROFILE, TARGET_VM64_V2};
use utiny_lir::{
    BinOpKind, CastKind, LirBlock, LirFunction, LirInst, LirTerminator, LirType, Reg,
    verify_lir_ssa,
};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-lir-p22b-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_c11(p: &TempProject, files: &[&str]) -> BuildOutcome {
    let list = files
        .iter()
        .map(|f| format!("\"{f}\""))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[{list}],\"stdlib\":true}}"
        ),
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect("c11 frontend build must succeed")
}

fn verified_v2(outcome: &BuildOutcome) -> &utiny_compiler::ir::v2::VerifiedIrV2 {
    match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    }
}

fn lower_all(outcome: &BuildOutcome) -> Vec<utiny_lir::LirFunction> {
    let funcs = utiny_lir::lower::lower_program_to_lir(verified_v2(outcome))
        .expect("C-family core program must lower to LIR");
    assert!(!funcs.is_empty(), "lowering produced no functions");
    for f in &funcs {
        verify_lir_ssa(f)
            .unwrap_or_else(|e| panic!("lowered function {} must be valid SSA: {e:?}", f.name));
    }
    funcs
}

fn vm_exit_and_stdout(outcome: &BuildOutcome) -> (i32, Vec<u8>) {
    let exec = execute_v2_with_output(verified_v2(outcome), RunLimitsV2::default())
        .expect("VM execution must succeed");
    let exit = match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    };
    (exit, exec.stdout)
}

fn lir_exit_and_stdout(funcs: &[utiny_lir::LirFunction]) -> (i32, Vec<u8>) {
    let mut interp = LirInterp::new(funcs);
    let out = interp
        .run("main", Vec::new())
        .expect("LIR interpreter must run main");
    let exit = match out.values.first() {
        Some(Val { bits, .. }) => *bits as i64 as i32,
        None => 0,
    };
    (exit, out.stdout)
}

const SCALAR_SRC: &str = "int sum_to(int limit) { int sum = 0; int i = 0; while (i < limit) { sum = sum + i; i = i + 1; } return sum; }\nint main(void) { return sum_to(6); }\n";

const POINTER_SRC: &str = r#"#include <stdio.h>
struct P { int x; unsigned char y; };
static int add(int a, int b) { return a + b; }
int main(void) {
    unsigned char buf[8];
    struct P p;
    p.x = 3; p.y = 7;
    for (int i = 0; i < 8; i++) { buf[i] = (unsigned char)(i + p.x); }
    unsigned char *q = buf + 2;
    *q = 42;
    int diff = (int)(q - buf);
    puts("hello");
    printf("%d\n", add(p.x, diff));
    return (int)buf[2] + p.y;
}
"#;

const CAST_SRC: &str = r#"int main(void) {
    int i = 7;
    long l = (long)i;
    short s = (short)l;
    unsigned u = (unsigned)s;
    double d = (double)u + 0.5;
    float f = (float)d;
    int back = (int)f;
    int flag = (i != 0);
    return back + flag + (int)u;
}
"#;

// P2-2b-01: the simplest real C11 program (locals + loop + direct call) lowers
// to SSA-valid LIR.
#[test]
fn test_lir_p2_2b_01_c11_scalar_program_lowers_to_verified_ssa() {
    let p = TempProject::new("scalar");
    p.write("main.c", SCALAR_SRC);
    let outcome = build_c11(&p, &["main.c"]);
    let funcs = lower_all(&outcome);
    assert!(funcs.iter().any(|f| f.name == "main"));
}

// P2-2b-02: pointers, arrays, structs, pointer arithmetic and stdio builtins
// lower to SSA-valid LIR.
#[test]
fn test_lir_p2_2b_02_c11_pointer_aggregate_program_lowers_to_verified_ssa() {
    let p = TempProject::new("pointer");
    p.write("main.c", POINTER_SRC);
    let outcome = build_c11(&p, &["main.c"]);
    let funcs = lower_all(&outcome);
    assert!(funcs.iter().any(|f| f.name == "main"));
}

// P2-2b-03: locals are real alloca slots - no fabricated constant addresses.
#[test]
fn test_lir_p2_2b_03_locals_use_alloca_slots_not_constant_addresses() {
    let p = TempProject::new("alloca");
    p.write("main.c", POINTER_SRC);
    let outcome = build_c11(&p, &["main.c"]);
    let funcs = lower_all(&outcome);
    let mut allocas = 0usize;
    for f in &funcs {
        for b in &f.blocks {
            for inst in &b.insts {
                match inst {
                    LirInst::Alloca { .. } => allocas += 1,
                    LirInst::ConstInt {
                        ty: LirType::Ptr,
                        bits,
                        ..
                    } => assert_eq!(
                        *bits, 0,
                        "function {} must not address locals with a constant pointer",
                        f.name
                    ),
                    _ => {}
                }
            }
        }
    }
    assert!(allocas > 0, "expected real alloca slots for locals");
}

// P2-2b-04: real casts (bool to int, int width changes, int/float) lower to
// type-consistent SSA; the previous identity-cast lowering produced LIR that
// verify_lir_ssa rejects.
#[test]
fn test_lir_p2_2b_04_casts_lower_to_typed_ssa() {
    let p = TempProject::new("cast");
    p.write("main.c", CAST_SRC);
    let outcome = build_c11(&p, &["main.c"]);
    let funcs = lower_all(&outcome);
    assert!(funcs.iter().any(|f| f.name == "main"));
}

// P2-2b-05: the VM and the LIR interpreter agree on exit code and stdout for
// C-family core programs.
#[test]
fn test_lir_p2_2b_05_vm_and_lir_interpreter_agree() {
    for (tag, src) in [
        ("diff-scalar", SCALAR_SRC),
        ("diff-pointer", POINTER_SRC),
        ("diff-cast", CAST_SRC),
    ] {
        let p = TempProject::new(tag);
        p.write("main.c", src);
        let outcome = build_c11(&p, &["main.c"]);
        let funcs = lower_all(&outcome);
        let (vm_exit, vm_out) = vm_exit_and_stdout(&outcome);
        let (lir_exit, lir_out) = lir_exit_and_stdout(&funcs);
        assert_eq!(
            (vm_exit, &vm_out),
            (lir_exit, &lir_out),
            "VM and LIR disagree for {tag}: vm=({vm_exit}, {:?}) lir=({lir_exit}, {:?})",
            String::from_utf8_lossy(&vm_out),
            String::from_utf8_lossy(&lir_out)
        );
    }
}

// P2-2b-06: an out-of-bounds array index faults in both engines.
#[test]
fn test_lir_p2_2b_06_out_of_bounds_index_traps_in_both() {
    let p = TempProject::new("oob");
    p.write(
        "main.c",
        "int main(void) { int a[2]; int i = 5; a[0] = 1; return a[i]; }\n",
    );
    let outcome = build_c11(&p, &["main.c"]);
    let funcs = lower_all(&outcome);
    let vm = execute_v2_with_output(verified_v2(&outcome), RunLimitsV2::default());
    assert!(vm.is_err(), "VM must fault on an out-of-bounds index");
    let mut interp = LirInterp::new(&funcs);
    match interp.run("main", Vec::new()) {
        Err(InterpError::Trap(_)) => {}
        other => panic!("LIR must trap on an out-of-bounds index, got {other:?}"),
    }
}

// P2-2b-07: checked signed overflow faults in both engines.
#[test]
fn test_lir_p2_2b_07_checked_overflow_traps_in_both() {
    let p = TempProject::new("overflow");
    p.write(
        "main.c",
        "int main(void) { int a = 2147483647; int one = 1; int b = a + one; return b; }\n",
    );
    let outcome = build_c11(&p, &["main.c"]);
    let funcs = lower_all(&outcome);
    let vm = execute_v2_with_output(verified_v2(&outcome), RunLimitsV2::default());
    assert!(vm.is_err(), "VM must fault on checked signed overflow");
    let mut interp = LirInterp::new(&funcs);
    match interp.run("main", Vec::new()) {
        Err(InterpError::Trap(_)) => {}
        other => panic!("LIR must trap on checked signed overflow, got {other:?}"),
    }
}

// P2-2b-08: the driver facade lowers a supported program and reports
// unsupported constructs as ordinary pure-compiler diagnostics.
#[test]
fn test_lir_p2_2b_08_driver_facade_lowers_and_reports_unsupported() {
    let p = TempProject::new("driver");
    p.write("main.c", SCALAR_SRC);
    let outcome = build_c11(&p, &["main.c"]);
    let funcs = utiny_compiler::driver::lower_to_lir(verified_v2(&outcome))
        .expect("driver must lower a C-family core program");
    assert!(funcs.iter().any(|f| f.name == "main"));

    // A C++ object with a destructor is outside the C-core LIR model: the
    // frontend registers an RAII cleanup thunk with CleanupPush, which has no
    // LIR form yet (the VM consumes it during unwinding).
    let g = TempProject::new("driver-cpp");
    g.write(
        "main.cpp",
        "struct S { ~S() {} };\nint main() { S s; return 0; }\n",
    );
    g.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{CPP20_PROFILE}\",\"target\":\"{TARGET_VM64_V2}\",\"files\":[\"main.cpp\"],\"stdlib\":true}}"
        ),
    );
    let session = Session::new();
    let cpp_input =
        ProjectInput::from_manifest_file(g.0.join("project.json")).expect("load cpp manifest");
    let cpp_outcome = session
        .build(&cpp_input)
        .expect("cpp20 frontend build must succeed");
    // Go slices lower since P2-1b, maps since P2-1e, channels since P2-1i,
    // goroutine spawns since P2-1i2, defers since P2-1j and exceptions since
    // P2-1k; an RAII cleanup registration (CleanupPush) is still outside the
    // LIR model.
    let report = utiny_compiler::driver::lower_to_lir(verified_v2(&cpp_outcome))
        .expect_err("an RAII cleanup is outside the P2-2b lowering boundary");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code.starts_with("E-LIR-")),
        "expected an E-LIR-* diagnostic, got {:?}",
        report.diagnostics
    );
}

// P2-2b-09: both engines must fault with the SAME code - the LIR trap code has
// to be the code the VM already emits, otherwise `utiny --explain` cannot
// resolve it and the P2-4 differential would compare different faults.
#[test]
fn test_lir_p2_2b_09_trap_codes_match_the_vm() {
    for (tag, src) in [
        (
            "trap-oob",
            "int main(void) { int a[2]; int i = 5; a[0] = 1; return a[i]; }\n",
        ),
        (
            "trap-div",
            "int main(void) { int z = 0; int a = 9; return a / z; }\n",
        ),
        (
            "trap-ovf",
            "int main(void) { int a = 2147483647; int one = 1; int b = a + one; return b; }\n",
        ),
    ] {
        let p = TempProject::new(tag);
        p.write("main.c", src);
        let outcome = build_c11(&p, &["main.c"]);
        let funcs = lower_all(&outcome);
        let vm = execute_v2_with_output(verified_v2(&outcome), RunLimitsV2::default())
            .expect_err("VM must fault");
        let mut interp = LirInterp::new(&funcs);
        match interp.run("main", Vec::new()) {
            Err(InterpError::Trap(code)) => assert_eq!(
                code, vm.code,
                "LIR trap code must be the VM fault code for {tag}"
            ),
            other => panic!("LIR must trap for {tag}, got {other:?}"),
        }
    }
}

// P2-2b-10: implicit faults (no explicit guard branch in the LIR) must carry
// the VM's code too - float-to-int range, signed shift overflow, a negative
// shift count, a null pointer that only exists at run time and a zero-length
// VLA.
#[test]
fn test_lir_p2_2b_10_implicit_trap_codes_match_the_vm() {
    for (tag, src, code) in [
        (
            "trap-f2i",
            "int cv(double d) { return (int)d; }\nint main(void) { return cv(3e9); }\n",
            "E-VM-FLOAT-TO-INT",
        ),
        (
            "trap-shl-ovf",
            "int sh(int a, int b) { return a << b; }\nint main(void) { return sh(1, 31); }\n",
            "E-VM-OVERFLOW",
        ),
        (
            "trap-neg-shift",
            "int sh(int a, int b) { return a >> b; }\nint main(void) { return sh(1, -1); }\n",
            "E-VM-SHIFT-OVERFLOW",
        ),
        (
            "trap-null",
            "static int *pick(int c) { int x = 1; int *a = 0; int *b = &x; if (c) { return a; } return b; }\nint main(void) { int *p = pick(1); return *p; }\n",
            "E-VM-NULL-DEREF",
        ),
        (
            "trap-vla-zero",
            "int vla(int n) { int a[n]; a[0] = 5; return a[0]; }\nint main(void) { return vla(0); }\n",
            "E-VM-ARRAY-BOUNDS",
        ),
    ] {
        let p = TempProject::new(tag);
        p.write("main.c", src);
        let outcome = build_c11(&p, &["main.c"]);
        let funcs = lower_all(&outcome);
        let vm = execute_v2_with_output(verified_v2(&outcome), RunLimitsV2::default())
            .expect_err("VM must fault");
        assert_eq!(vm.code, code, "VM fault code changed for {tag}");
        let mut interp = LirInterp::new(&funcs);
        match interp.run("main", Vec::new()) {
            Err(InterpError::Trap(got)) => assert_eq!(
                got, code,
                "LIR trap code must be the VM fault code for {tag}"
            ),
            other => panic!("LIR must trap for {tag}, got {other:?}"),
        }
    }
}

fn int_fn(name: &str, params: &[LirType], insts: Vec<LirInst>, ret: Reg) -> LirFunction {
    LirFunction {
        name: name.to_owned(),
        params: params.to_vec(),
        results: vec![
            insts
                .last()
                .and_then(|i| match i {
                    LirInst::BinOp { ty, .. } | LirInst::UnOp { ty, .. } => Some(*ty),
                    LirInst::Cast { to, .. } => Some(*to),
                    _ => None,
                })
                .unwrap_or(LirType::I64),
        ],
        entry: 0,
        blocks: vec![LirBlock {
            source: None,
            id: 0,
            insts,
            terminator: LirTerminator::Return(vec![ret]),
        }],
    }
}

fn run_int_fn(f: LirFunction, args: &[u64]) -> Result<Vec<Val>, InterpError> {
    let name = f.name.clone();
    let arg_tys: Vec<LirType> = f.params.clone();
    LirInterp::new(&[f])
        .run(
            &name,
            args.iter()
                .zip(arg_tys)
                .map(|(bits, ty)| Val { ty, bits: *bits })
                .collect(),
        )
        .map(|outcome| outcome.values)
}

// P2-2b-11: the interpreter follows utiny-core::numerics exactly where the
// VM's policy depends on more than the operator - float results are
// canonicalized (a NaN payload never survives arithmetic), a signed MIN / -1
// traps only under the checked policy, and float-to-int range is checked on
// the truncated value.
#[test]
fn test_lir_p2_2b_11_interpreter_matches_core_numeric_policies() {
    const QNAN_PAYLOAD: u64 = 0x7ff8_0000_0000_0001;
    const CANONICAL_QNAN: u64 = 0x7ff8_0000_0000_0000;
    let nan_sum = int_fn(
        "nan_sum",
        &[LirType::F64, LirType::F64],
        vec![LirInst::BinOp {
            dst: Reg(2),
            op: BinOpKind::Add,
            ty: LirType::F64,
            lhs: Reg(0),
            rhs: Reg(1),
            checked: false,
        }],
        Reg(2),
    );
    let out = run_int_fn(nan_sum, &[QNAN_PAYLOAD, f64::to_bits(1.0)]).expect("float add");
    assert_eq!(
        out[0].bits, CANONICAL_QNAN,
        "NaN results must be canonicalized like utiny-core::numerics"
    );

    for (tag, checked, expect_trap) in [("checked", true, true), ("unchecked", false, false)] {
        let min_div = int_fn(
            "min_div",
            &[LirType::I64],
            vec![
                LirInst::ConstInt {
                    dst: Reg(1),
                    ty: LirType::I64,
                    bits: u64::MAX,
                },
                LirInst::BinOp {
                    dst: Reg(2),
                    op: BinOpKind::Div,
                    ty: LirType::I64,
                    lhs: Reg(0),
                    rhs: Reg(1),
                    checked,
                },
            ],
            Reg(2),
        );
        let r = run_int_fn(min_div, &[i64::MIN as u64]);
        if expect_trap {
            assert_eq!(
                r.expect_err("checked MIN / -1 must trap"),
                InterpError::Trap("E-VM-OVERFLOW".to_owned()),
                "{tag}"
            );
        } else {
            let bits = r
                .unwrap_or_else(|e| panic!("unchecked MIN / -1 must wrap for {tag}: {e:?}"))
                .remove(0)
                .bits;
            assert_eq!(bits, i64::MIN as u64, "{tag}");
        }
    }

    let trunc_first = int_fn(
        "trunc_first",
        &[LirType::F64],
        vec![LirInst::Cast {
            dst: Reg(1),
            kind: CastKind::FloatToInt,
            from: LirType::F64,
            to: LirType::I8,
            src: Reg(0),
        }],
        Reg(1),
    );
    let bits = run_int_fn(trunc_first.clone(), &[f64::to_bits(-128.5)])
        .expect("-128.5 truncates to -128 before the range check")
        .remove(0)
        .bits;
    assert_eq!(bits, 0x80);
    assert_eq!(
        run_int_fn(trunc_first, &[f64::to_bits(-128.5 - 1.0)]),
        Err(InterpError::Trap("E-VM-FLOAT-TO-INT".to_owned())),
        "float-to-int faults use the VM code"
    );
}

// P2-2b-12: an integer converts to f32 with ONE rounding, as the VM
// (`numerics::eval_int_to_f32`), the llvm-ir backend and ISO C do. Rounding
// through f64 first gives a different answer for integers above 2^53: one
// below the midpoint between (2^24 - 1) * 2^38 and 2^62 rounds down when
// rounded once, but its f64 rounding lands ON the midpoint and the tie then
// goes up to 2^62.
#[test]
fn test_lir_p2_2b_12_int_to_f32_is_single_rounding_like_the_vm() {
    const SRC: &str = "#include <stdio.h>\nint main(void) {\n    long long x = 4611685880988434431LL;\n    float f = (float)x;\n    if (f == (float)4611685743549480960LL) { puts(\"once\"); }\n    else if (f == (float)4611686018427387904LL) { puts(\"twice\"); }\n    else { puts(\"other\"); }\n    unsigned long long u = 4611685880988434431ULL;\n    float g = (float)u;\n    if (g == (float)4611685743549480960ULL) { puts(\"once-u\"); }\n    else if (g == (float)4611686018427387904ULL) { puts(\"twice-u\"); }\n    else { puts(\"other-u\"); }\n    return 0;\n}\n";
    let p = TempProject::new("i2f-single");
    p.write("main.c", SRC);
    let outcome = build_c11(&p, &["main.c"]);
    let funcs = lower_all(&outcome);
    let (vm_exit, vm_out) = vm_exit_and_stdout(&outcome);
    assert_eq!(
        (vm_exit, vm_out.clone()),
        (0, b"once\nonce-u\n".to_vec()),
        "the VM rounds int -> f32 once"
    );
    let (lir_exit, lir_out) = lir_exit_and_stdout(&funcs);
    assert_eq!(
        (lir_exit, lir_out),
        (vm_exit, vm_out),
        "the LIR interpreter must round int -> f32 like the VM"
    );
}
