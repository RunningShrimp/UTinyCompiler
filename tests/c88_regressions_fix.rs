//! r18-c89: regression suite for the two r18-c88 independent-review findings.
//!
//! 1. String-literal pointer cells were classified as const because their
//!    initializer lowers a private backing buffer with `MarkReadonly`; the
//!    cell's own const trailer is what LIR must key on. `const char *`,
//!    `char *` and `char *`+const mixes are mutable pointer cells and must be
//!    rejected by whole-program c11-emit just like any other mutable cell.
//! 2. The double-argument printf/sprintf shim ignored the format string.
//!    These tests pin format-aware `utiny_sprintf_d`/`utiny_printf_d` output
//!    against clang on all four channels (VM, llvm-ir, c11-emit, clang).
//!
//! Test IDs: C88-FIX-PRINTF-01..05, C88-FIX-GLOBALS-01..06.

mod common;

use std::process::Command;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{
    C11_BACKEND, LLVM_IR_BACKEND, NativeOutcome, NativeRun, expect_run, native_for, native_outcome,
    native_request,
};

const P07_SOURCE: &str = r#"#include <stdio.h>
int main(void) {
    printf("v=%f\n", 3.5);
    return 0;
}
"#;

const P02_SOURCE: &str = r#"#include <stdio.h>
int main(void) {
    printf("f=%f", 3.5);
    printf("|g=%g", 3.25);
    printf("|e=%e", 1234.5);
    printf("|lf=%lf", -0.25);
    printf("|prec=%.2f", 3.14159);
    printf("|wide=%1.15g", 3.25);
    printf("|round=%f", 1.9999999999);
    return 0;
}
"#;

const P03_SOURCE: &str = r#"#include <stdio.h>
int main(void) {
    volatile double z = 0.0;
    double inf = 1.0 / z;
    double nan = z / z;
    volatile double nz = -0.0;
    printf("inf=%f", inf);
    printf("|nan=%f", nan);
    printf("|nz=%f", nz);
    printf("|zero=%f", 0.0);
    return 0;
}
"#;

const FLAGS_SOURCE: &str = r#"#include <stdio.h>
int main(void) {
    volatile double z = 0.0;
    double inf = 1.0 / z;
    double ninf = -1.0 / z;
    volatile double nz = -0.0;
    printf("plus=%+.2f\n", 3.14159);
    printf("zero=%08.3f\n", 3.5);
    printf("negzero=%08.3f\n", -3.5);
    printf("left=[%-10.2f]\n", -2.5);
    printf("e=%e\n", 1234.5);
    printf("E=%E\n", 1234.5);
    printf("g=%g\n", 1234.5);
    printf("G=%G\n", 0.00001234);
    printf("g5=%g\n", 0.0001);
    printf("g6=%g\n", 0.00001);
    printf("g7=%g\n", 1234567.0);
    printf("e2=%.2e\n", 0.000123);
    printf("wide1=%1.15g\n", 3.25);
    printf("wide2=%1.15g\n", 46.0);
    printf("wide3=%1.15g\n", -1.5);
    printf("lf=%lf\n", -0.25);
    printf("F=%F\n", 1.5);
    printf("space=% f\n", 2.5);
    printf("plusf=%+f\n", 2.5);
    printf("inf=%f\n", inf);
    printf("ninf=%f\n", ninf);
    printf("nz=%f\n", nz);
    printf("zero=%f\n", 0.0);
    printf("infw1=[%08f]\n", inf);
    printf("infw2=[%+8f]\n", inf);
    printf("infw3=[%-8f]\n", inf);
    printf("pct=100%% f=%f\n", 2.5);
    printf("Finf=%F\n", inf);
    printf("half0a=%.0f\n", 2.5);
    printf("half0b=%.0f\n", 1.5);
    printf("half0c=%.1f\n", 1.25);
    printf("half0d=%.1f\n", 1.35);
    return 0;
}
"#;

const FLAGS_EXPECTED: &str = concat!(
    "plus=+3.14\n",
    "zero=0003.500\n",
    "negzero=-003.500\n",
    "left=[-2.50     ]\n",
    "e=1.234500e+03\n",
    "E=1.234500E+03\n",
    "g=1234.5\n",
    "G=1.234E-05\n",
    "g5=0.0001\n",
    "g6=1e-05\n",
    "g7=1.23457e+06\n",
    "e2=1.23e-04\n",
    "wide1=3.25\n",
    "wide2=46\n",
    "wide3=-1.5\n",
    "lf=-0.250000\n",
    "F=1.500000\n",
    "space= 2.500000\n",
    "plusf=+2.500000\n",
    "inf=inf\n",
    "ninf=-inf\n",
    "nz=-0.000000\n",
    "zero=0.000000\n",
    "infw1=[     inf]\n",
    "infw2=[    +inf]\n",
    "infw3=[inf     ]\n",
    "pct=100% f=2.500000\n",
    "Finf=INF\n",
    "half0a=2\n",
    "half0b=2\n",
    "half0c=1.2\n",
    "half0d=1.4\n",
);

const M205_SOURCE: &str = r#"#include <math.h>
#include <stdio.h>
int main(void) {
    double r = sqrt(144.0) + pow(2.0, 5.0) + fmod(17.0, 5.0);
    double t = floor(-2.5) + ceil(-2.5) + fabs(-3.5);
    printf("r=%1.15g\n", r);
    printf("t=%1.15g\n", t);
    return (int)(r + t);
}
"#;

const G04C_SOURCE: &str = r#"static const char *p = "abc";
static const char *q = "xyz";
int get(void) { return p[0] + (q[0] == 'x'); }
int main(void) {
    p = "xyz";
    return (get() == ('x' + 1)) ? 0 : 1;
}
"#;

const G04_SOURCE: &str = r#"static char *p = "abc";
static const int c = 1;
int get(void) { return p[0] + c; }
int main(void) {
    p = "xyz";
    int a = get();
    return (a == ('x' + 1)) ? 0 : 1;
}
"#;

const G04A_SOURCE: &str = r#"static char *p = "abc";
int get(void) { return p[0]; }
int main(void) {
    p = "xyz";
    return (get() == 'x') ? 0 : 1;
}
"#;

const G04D_SOURCE: &str = r#"static const char *p = "abc";
static const char *q = "xyz";
int get(void) { return p[0] + (q[0] == 'x'); }
int main(void) {
    return (get() == ('a' + 1)) ? 0 : 1;
}
"#;

const PURE_CONST_SOURCE: &str = r#"typedef struct { int a; short b; } S;
struct node { const struct node *peer; int v; };
const int ci = 42;
const long cl = -7;
const unsigned u = 4000000000u;
const char cs[] = "hello";
const char * const cp = "world";
const char * const cpa[2] = {"ab", "cd"};
const int arr[5] = { [2] = 9, [3] = 10 };
const S st = { 3, 4 };
const S sta[2] = { {1,2}, {5,6} };
const int * const ap = &arr[2];
int * const nullp = 0;
extern const struct node n2;
const struct node n1 = { &n2, 11 };
const struct node n2 = { &n1, 22 };
int main(void) {
    if (ci != 42) return 1;
    if (cl != -7) return 2;
    if (u != 4000000000u) return 3;
    if (cs[0] != 'h' || cs[4] != 'o' || cs[5] != 0) return 4;
    if (cp[0] != 'w' || cp[4] != 'd' || cp[5] != 0) return 5;
    if (cpa[0][1] != 'b' || cpa[1][0] != 'c') return 6;
    if (arr[2] != 9 || arr[3] != 10 || arr[0] != 0) return 7;
    if (st.a != 3 || st.b != 4) return 8;
    if (sta[1].a != 5 || sta[1].b != 6) return 9;
    if (*ap != 9) return 10;
    if (nullp != 0) return 11;
    if (n1.peer != &n2 || n1.v != 11 || n2.peer != &n1 || n2.v != 22) return 12;
    return 0;
}
"#;

struct ClangRun {
    exit_code: i32,
    stdout: String,
}

fn manifest(stdlib: bool) -> String {
    format!(
        "{{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
    )
}

fn project(tag: &str, src: &str, stdlib: bool) -> TempProject {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    p.write("project.json", &manifest(stdlib));
    p
}

fn vm_run(tag: &str, src: &str, stdlib: bool) -> (i32, String) {
    let p = project(tag, src, stdlib);
    let input =
        ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest");
    let outcome = Session::new().build(&input).unwrap_or_else(|report| {
        let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
        panic!(
            "{tag}: VM build failed: {codes:?}\n{:#?}",
            report.diagnostics
        )
    });
    let CompiledProgram::V2(verified) = &outcome.program else {
        panic!("{tag}: expected a V2 program");
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default())
        .map_err(|d| format!("{}: {}", d.code, d.message))
        .unwrap_or_else(|e| panic!("{tag}: VM run failed: {e}"));
    let exit = match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    };
    (exit, String::from_utf8(exec.stdout).expect("utf8 stdout"))
}

fn clang_run(tag: &str, src: &str) -> ClangRun {
    let p = project(tag, src, true);
    let main = p.path().join("main.c");
    let syntax = Command::new("clang")
        .args(["-std=c11", "-fsyntax-only"])
        .arg(&main)
        .output()
        .expect("spawn clang -fsyntax-only");
    assert!(
        syntax.status.success(),
        "{tag}: clang -fsyntax-only failed: {}",
        String::from_utf8_lossy(&syntax.stderr)
    );
    let exe = p.path().join("clang-ref.bin");
    let build = Command::new("clang")
        .args(["-std=c11", "-O0", "-o"])
        .arg(&exe)
        .arg(&main)
        .arg("-lm")
        .output()
        .expect("spawn clang");
    assert!(
        build.status.success(),
        "{tag}: clang build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&exe).output().expect("run clang binary");
    ClangRun {
        exit_code: run.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&run.stdout).into_owned(),
    }
}

fn native_ok(tag: &str, src: &str, stdlib: bool, backend: &str) -> NativeRun {
    let p = project(tag, src, stdlib);
    expect_run(native_for(&p, backend, 0, true, tag), tag)
}

struct Channels {
    vm_exit: i32,
    vm_stdout: String,
    c11: NativeRun,
    llvm: NativeRun,
    clang: ClangRun,
}

fn run_channels(tag: &str, src: &str, stdlib: bool) -> Channels {
    let (vm_exit, vm_stdout) = vm_run(&format!("{tag}-vm"), src, stdlib);
    let c11 = native_ok(&format!("{tag}-c11"), src, stdlib, C11_BACKEND);
    let llvm = native_ok(&format!("{tag}-llvm"), src, stdlib, LLVM_IR_BACKEND);
    let clang = clang_run(&format!("{tag}-clang"), src);
    Channels {
        vm_exit,
        vm_stdout,
        c11,
        llvm,
        clang,
    }
}

fn assert_exit0_stdout(tag: &str, src: &str, stdlib: bool, expected: &str) {
    let ch = run_channels(tag, src, stdlib);
    assert_eq!(ch.vm_exit, 0, "{tag}: VM exit");
    assert_eq!(ch.vm_stdout, expected, "{tag}: VM stdout");
    assert_eq!(
        ch.c11.exit_code, 0,
        "{tag}: c11-emit exit; stderr={}",
        ch.c11.stderr
    );
    assert_eq!(
        String::from_utf8(ch.c11.stdout).expect("utf8"),
        expected,
        "{tag}: c11-emit stdout"
    );
    assert_eq!(
        ch.llvm.exit_code, 0,
        "{tag}: llvm-ir exit; stderr={}",
        ch.llvm.stderr
    );
    assert_eq!(
        String::from_utf8(ch.llvm.stdout).expect("utf8"),
        expected,
        "{tag}: llvm-ir stdout"
    );
    assert_eq!(ch.clang.exit_code, 0, "{tag}: clang exit");
    assert_eq!(ch.clang.stdout, expected, "{tag}: clang stdout");
}

fn expect_c11_mutable_rejected(tag: &str, src: &str, cell: &str) {
    let p = project(&format!("{tag}-c11"), src, false);
    let out = p.path().join("app.bin");
    let cache = p.path().join("cache");
    let outcome = native_outcome(&p, &native_request(C11_BACKEND, 0, true, &cache), &out);
    match outcome {
        NativeOutcome::Failed(diag) => {
            assert_eq!(
                diag.code, "E-LIR-UNSUPPORTED-INST",
                "{tag}: expected E-LIR-UNSUPPORTED-INST"
            );
            let needle = format!("mutable file-scope global cell \"{cell}\"");
            assert!(
                diag.message.contains(&needle),
                "{tag}: expected {needle:?} in {:?}",
                diag.message
            );
            assert!(!out.exists(), "{tag}: refused build must publish nothing");
        }
        NativeOutcome::Run(run) => panic!(
            "{tag}: c11-emit must reject mutable pointer cell {cell}, ran exit={} stdout={:?}",
            run.exit_code,
            String::from_utf8_lossy(&run.stdout)
        ),
    }
}

fn assert_mutable_rejected(tag: &str, src: &str, cell: &str) {
    let (vm_exit, vm_stdout) = vm_run(&format!("{tag}-vm"), src, false);
    assert_eq!(vm_exit, 0, "{tag}: VM exit");
    assert_eq!(vm_stdout, "", "{tag}: VM stdout");
    let llvm = native_ok(&format!("{tag}-llvm"), src, false, LLVM_IR_BACKEND);
    assert_eq!(
        llvm.exit_code, 0,
        "{tag}: llvm-ir exit; stderr={}",
        llvm.stderr
    );
    assert_eq!(llvm.stdout, b"", "{tag}: llvm-ir stdout");
    let clang = clang_run(&format!("{tag}-clang"), src);
    assert_eq!(clang.exit_code, 0, "{tag}: clang exit");
    assert_eq!(clang.stdout, "", "{tag}: clang stdout");
    expect_c11_mutable_rejected(tag, src, cell);
}

#[test]
fn c88_fix_printf_01_p07_preserves_literals_and_newline() {
    assert_exit0_stdout("c89-p07", P07_SOURCE, true, "v=3.500000\n");
}

#[test]
fn c88_fix_printf_02_p02_format_semantics_parity() {
    let expected =
        "f=3.500000|g=3.25|e=1.234500e+03|lf=-0.250000|prec=3.14|wide=3.25|round=2.000000";
    assert_exit0_stdout("c89-p02", P02_SOURCE, true, expected);
}

#[test]
fn c88_fix_printf_03_p03_special_values_across_channels() {
    let ch = run_channels("c89-p03", P03_SOURCE, true);
    let utiny_expected = "inf=inf|nan=nan|nz=-0.000000|zero=0.000000";
    let clang_expected = "inf=inf|nan=-nan|nz=-0.000000|zero=0.000000";
    assert_eq!(ch.vm_exit, 0, "VM exit");
    assert_eq!(ch.vm_stdout, utiny_expected, "VM stdout");
    assert_eq!(
        ch.c11.exit_code, 0,
        "c11-emit exit; stderr={}",
        ch.c11.stderr
    );
    assert_eq!(
        String::from_utf8(ch.c11.stdout).expect("utf8"),
        utiny_expected,
        "c11-emit stdout"
    );
    assert_eq!(
        ch.llvm.exit_code, 0,
        "llvm-ir exit; stderr={}",
        ch.llvm.stderr
    );
    assert_eq!(
        String::from_utf8(ch.llvm.stdout).expect("utf8"),
        utiny_expected,
        "llvm-ir stdout"
    );
    assert_eq!(ch.clang.exit_code, 0, "clang exit");
    // SPEC-TYPE-002 AC-TYPE2-03 and tests/m1_scalars.rs pin the canonical
    // utiny NaN bit pattern to +qNaN (0x7ff8...); x86-64 clang's volatile
    // 0.0/0.0 produces -qNaN and glibc renders "-nan". Parent c11-emit
    // recorded the same canonical "nan" as the utiny channels (r18-c88
    // evidence: parent_c11-emit stdout). The shim itself reads the sign bit
    // of the double bits and renders negative NaN bit patterns as -nan/-NAN;
    // utiny's canonical load/arithmetic never reaches that branch.
    assert_eq!(
        ch.clang.stdout, clang_expected,
        "clang stdout (hardware -qNaN sign differs from canonical utiny NaN)"
    );
}

#[test]
fn c88_fix_printf_04_flags_width_precision_and_g_rules_parity() {
    assert_exit0_stdout("c89-flags", FLAGS_SOURCE, true, FLAGS_EXPECTED);
}

#[test]
fn c88_fix_printf_05_m205_g_format_parity() {
    let ch = run_channels("c89-m205", M205_SOURCE, true);
    let expected = "r=46\nt=-1.5\n";
    assert_eq!(ch.vm_exit, 44, "VM exit");
    assert_eq!(ch.vm_stdout, expected, "VM stdout");
    assert_eq!(
        ch.c11.exit_code, 44,
        "c11-emit exit; stderr={}",
        ch.c11.stderr
    );
    assert_eq!(
        String::from_utf8(ch.c11.stdout).expect("utf8"),
        expected,
        "c11-emit stdout"
    );
    assert_eq!(
        ch.llvm.exit_code, 44,
        "llvm-ir exit; stderr={}",
        ch.llvm.stderr
    );
    assert_eq!(
        String::from_utf8(ch.llvm.stdout).expect("utf8"),
        expected,
        "llvm-ir stdout"
    );
    assert_eq!(ch.clang.exit_code, 44, "clang exit");
    assert_eq!(ch.clang.stdout, expected, "clang stdout");
}

#[test]
fn c88_fix_globals_01_two_const_char_ptrs_are_mutable_cells() {
    assert_mutable_rejected("c89-g04c", G04C_SOURCE, "p");
}

#[test]
fn c88_fix_globals_02_mutable_string_ptr_plus_const_int_rejected() {
    assert_mutable_rejected("c89-g04", G04_SOURCE, "p");
}

#[test]
fn c88_fix_globals_03_single_mutable_string_ptr_rejected() {
    assert_mutable_rejected("c89-g04a", G04A_SOURCE, "p");
}

#[test]
fn c88_fix_globals_04_const_char_ptr_without_mutation_still_mutable_cell() {
    assert_mutable_rejected("c89-g04d", G04D_SOURCE, "p");
}

#[test]
fn c88_fix_globals_05_true_const_multi_globals_and_forward_refs_parity() {
    assert_exit0_stdout("c89-pure-const", PURE_CONST_SOURCE, false, "");
}

fn many_const_globals_source() -> String {
    let mut src = String::from("struct node { const struct node *peer; int v; };\n");
    for i in 0..1040u32 {
        src.push_str(&format!("static const int g{i:04} = {i};\n"));
    }
    src.push_str(
        "extern const struct node nb2;\n\
static const struct node na2 = { &nb2, 7 };\n\
const struct node nb2 = { &na2, 8 };\n\
static const int derived = g0005 + g1039 + 1;\n\
int main(void) {\n\
    if (g0000 != 0 || g0500 != 500 || g1039 != 1039) return 1;\n\
    if (derived != 1045) return 2;\n\
    if (na2.peer != &nb2 || na2.v != 7 || nb2.peer != &na2 || nb2.v != 8) return 3;\n\
    return 0;\n\
}\n",
    );
    src
}

#[test]
fn c88_fix_globals_06_const_multi_chunk_and_cross_chunk_forward_refs_parity() {
    let src = many_const_globals_source();
    assert_exit0_stdout("c89-const-chunks", &src, false, "");
}
