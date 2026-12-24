//! r18-c90: regression suite for the five r18-c89 independent-review blockers.
//!
//! B1: exact-decimal `%f` for huge/small magnitudes (no double->i64 cast).
//! B2: streaming printf/sprintf shims (no fixed 512/128 byte stack buffers).
//! B3: exact-decimal `%.15e`/`%.15g` extreme exponents (no binary multiply drift).
//! B4: exact half-even rounding and `%g`/`%#g` tie/threshold rules.
//! B5: mutable replay cells must not leak addresses into `main`'s return value.
//! r18-c94 narrows the entry replay to scalar content reads; local pointer
//! copies (`const char **q = &p`) are conservatively rejected by c11-emit.
//!
//! Test IDs: C89-FIX-B1-01..02, C89-FIX-B2-01..03, C89-FIX-B3-01..03,
//! C89-FIX-B4-01..02, C89-FIX-B5-01..08, C89-FIX-REG-01..04.

mod common;

use std::process::Command;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{
    C11_BACKEND, LLVM_IR_BACKEND, NativeOutcome, NativeRun, expect_run, native_for, native_outcome,
    native_request,
};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

// Exact clang/glibc output for `printf("%f\n", 1e300)` (body only, no newline).
const B1_1E300_BODY: &str = "1000000000000000052504760255204420248704468581108159154915854115511802457988908195786371375080447864043704443832883878176942523235360430575644792184786706982848387200926575803737830233794788090059368953234970799945081119038967640880074652742780142494579258788820056842838115669472196386865459400540160.000000";

const B1_LARGE_SOURCE: &str = r#"#include <stdio.h>
int main(void) {
    printf("%f\n", 1e300);
    printf("%f\n", -1e300);
    printf("%f\n", 1e20);
    printf("%f\n", 1e19);
    printf("%f\n", 1e-300);
    printf("%f\n", 1e-320);
    return 0;
}
"#;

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

const B4_ROUNDING_SOURCE: &str = r#"#include <stdio.h>
int main(void) {
    printf("%g\n", 999999.5);
    printf("%#.4g\n", 1234.5);
    printf("%.0f\n", 2.5);
    printf("%.0f\n", 1.5);
    printf("%.1f\n", 1.25);
    printf("%.1f\n", 1.35);
    printf("%#.4g\n", 1000.0);
    printf("%#.1g\n", 1.0);
    printf("%#.0g\n", 1.0);
    printf("%#g\n", 0.0);
    printf("%#g\n", 999999.5);
    printf("%#.2g\n", 99.5);
    printf("%g\n", 100000.0);
    printf("%g\n", 1000000.0);
    printf("%g\n", 0.0001);
    printf("%g\n", 0.00001);
    printf("%g\n", 0.00009999999);
    printf("%g\n", 999999.5f);
    printf("%g\n", 123456789.0);
    return 0;
}
"#;

const FLAGS_PERCENT_SOURCE: &str = r#"#include <stdio.h>
int main(void) {
    char buf[64];
    printf("fee=%d\n", 123);
    int n = sprintf(buf, "feg=%d", 7);
    printf("%d\n", n);
    printf("[%s]\n", buf);
    printf("pct=100%% f=%+.2f\n", 2.5);
    printf("100%%\n");
    printf("left=[%-8.2f]\n", -2.5);
    printf("zero=%08.2f\n", 3.5);
    printf("l1=%.0f\n", 2.5);
    printf("l2=%.0f\n", 1.5);
    printf("l3=%.1f\n", 1.25);
    printf("l4=%.1f\n", 1.35);
    return 0;
}
"#;

const B3_SMALL_SOURCE: &str = r#"#include <stdio.h>
int main(void) {
    printf("%.15e\n", 1e-300);
    printf("%.15g\n", 1e-300);
    return 0;
}
"#;

const B3_SUBNORMAL_SOURCE: &str = r#"#include <stdio.h>
int main(void) {
    printf("%.15e\n", -1e-320);
    printf("%.15g\n", 5e-324);
    return 0;
}
"#;

const B3_LARGE_SOURCE: &str = r#"#include <stdio.h>
int main(void) {
    printf("%.15e\n", 1e300);
    printf("%.15g\n", 1e300);
    printf("%.15e\n", -1e300);
    printf("%.15g\n", -1e300);
    return 0;
}
"#;

const B5_ESCAPE_PTR_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(long)p; }
"#;

const B5_ESCAPE_ADDR_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(long)&p; }
"#;

const B5_ESCAPE_PTR_ARITH_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(long)(p + 1); }
"#;

const B5_ESCAPE_ARR_ELEM_SOURCE: &str = r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (int)(long)arr[0]; }
"#;

const B5_ESCAPE_ADDR_ARITH_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(long)((char *)&p + 1); }
"#;

const B5_ESCAPE_LOCAL_COPY_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { const char **q = &p; return (int)(long)q; }
"#;

const B5_ESCAPE_REINTERP_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(*((unsigned char *)&p)); }
"#;

const B5_READ_CHAR_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return p[0]; }
"#;

const B5_READ_COMPARE_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (p[0] == 'a' && p[1] == 'b' && p[2] == 'c') ? 0 : 1; }
"#;

const B5_READ_ADDR_COMPARE_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { const char **q = &p; return ((*q)[0] == 'a' && (*q)[2] == 'c') ? 0 : 1; }
"#;

const B5_READ_ARR_SOURCE: &str = r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (arr[0][0] == 'a' && arr[1][1] == 'd') ? 0 : 1; }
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

fn assert_exit_stdout(tag: &str, src: &str, stdlib: bool, exit: i32, expected: &str) {
    let ch = run_channels(tag, src, stdlib);
    assert_eq!(ch.vm_exit, exit, "{tag}: VM exit");
    assert_eq!(ch.vm_stdout, expected, "{tag}: VM stdout");
    assert_eq!(
        ch.c11.exit_code, exit,
        "{tag}: c11-emit exit; stderr={}",
        ch.c11.stderr
    );
    assert_eq!(
        String::from_utf8(ch.c11.stdout).expect("utf8"),
        expected,
        "{tag}: c11-emit stdout"
    );
    assert_eq!(
        ch.llvm.exit_code, exit,
        "{tag}: llvm-ir exit; stderr={}",
        ch.llvm.stderr
    );
    assert_eq!(
        String::from_utf8(ch.llvm.stdout).expect("utf8"),
        expected,
        "{tag}: llvm-ir stdout"
    );
    assert_eq!(ch.clang.exit_code, exit, "{tag}: clang exit");
    assert_eq!(ch.clang.stdout, expected, "{tag}: clang stdout");
}

fn assert_exit0_stdout(tag: &str, src: &str, stdlib: bool, expected: &str) {
    assert_exit_stdout(tag, src, stdlib, 0, expected);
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

fn assert_escape_rejected(tag: &str, src: &str, cell: &str) {
    // VM and llvm-ir keep supporting mutable cells; only c11-emit must refuse
    // the escape so no mismatched artifact is published.
    let (vm_exit, vm_stdout) = vm_run(&format!("{tag}-vm"), src, false);
    let _ = (vm_exit, vm_stdout);
    let llvm = native_ok(&format!("{tag}-llvm"), src, false, LLVM_IR_BACKEND);
    let _ = (llvm.exit_code, llvm.stdout);
    let clang = clang_run(&format!("{tag}-clang"), src);
    let _ = (clang.exit_code, clang.stdout);
    expect_c11_mutable_rejected(tag, src, cell);
}

/// r18-c94: legal mutable-cell reads outside the narrow entry simulator are
/// conservatively rejected by c11-emit; VM, llvm-ir and clang still agree on
/// the observable result and c11-emit publishes no artifact.
fn assert_conservative_reject_parity(tag: &str, src: &str, cell: &str, exit: i32) {
    let (vm_exit, vm_stdout) = vm_run(&format!("{tag}-vm"), src, false);
    let llvm = native_ok(&format!("{tag}-llvm"), src, false, LLVM_IR_BACKEND);
    let clang = clang_run(&format!("{tag}-clang"), src);
    assert_eq!(vm_exit, exit, "{tag}: VM exit");
    assert_eq!(vm_stdout, "", "{tag}: VM stdout");
    assert_eq!(
        llvm.exit_code, exit,
        "{tag}: llvm-ir exit; stderr={}",
        llvm.stderr
    );
    assert_eq!(llvm.stdout, b"", "{tag}: llvm-ir stdout");
    assert_eq!(clang.exit_code, exit, "{tag}: clang exit");
    assert_eq!(clang.stdout, "", "{tag}: clang stdout");
    expect_c11_mutable_rejected(tag, src, cell);
}

// ---------------------------------------------------------------------------
// B1: exact `%f` large values
// ---------------------------------------------------------------------------

#[test]
fn c89_fix_b1_01_large_fixed_printf_parity() {
    let expected = format!(
        "{B1_1E300_BODY}\n-{B1_1E300_BODY}\n100000000000000000000.000000\n10000000000000000000.000000\n0.000000\n0.000000\n"
    );
    assert_exit0_stdout("c89-b1-large", B1_LARGE_SOURCE, true, &expected);
}

// ---------------------------------------------------------------------------
// B2: streaming prefix/suffix/width and long integer formats
// ---------------------------------------------------------------------------

#[test]
fn c89_fix_b2_01_long_prefix_suffix_printf_and_sprintf_parity() {
    let p260 = "A".repeat(260);
    let s260 = "B".repeat(260);
    let p300 = "C".repeat(300);
    let s300 = "D".repeat(300);
    let src = format!(
        "#include <stdio.h>\n\
int main(void) {{\n\
    char buf[2048];\n\
    printf(\"{p260}%f{s260}\\n\", 3.5);\n\
    printf(\"{p300}%.2f{s300}\\n\", 1.25);\n\
    int n = sprintf(buf, \"{p260}%.2f{s260}\", 2.5);\n\
    printf(\"%d\\n\", n);\n\
    printf(\"[%s]\\n\", buf);\n\
    return 0;\n\
}}\n"
    );
    let expected = format!("{p260}3.500000{s260}\n{p300}1.25{s300}\n524\n[{p260}2.50{s260}]\n");
    assert_exit0_stdout("c89-b2-long", &src, true, &expected);
}

#[test]
fn c89_fix_b2_02_width_1000_printf_and_sprintf_parity() {
    let pad = " ".repeat(992);
    let src = r#"#include <stdio.h>
int main(void) {
    char buf[2048];
    printf("%1000f\n", 3.5);
    int n = sprintf(buf, "%1000f", 3.5);
    printf("%d\n", n);
    printf("[%s]\n", buf);
    return 0;
}
"#;
    let expected = format!("{pad}3.500000\n1000\n[{pad}3.500000]\n");
    assert_exit0_stdout("c89-b2-width", src, true, &expected);
}

#[test]
fn c89_fix_b2_03_long_printf_int_streaming_parity() {
    let p260 = "E".repeat(260);
    let s260 = "F".repeat(260);
    let src = format!(
        "#include <stdio.h>\nint main(void) {{ printf(\"{p260}%d{s260}\\n\", 42); return 0; }}\n"
    );
    let expected = format!("{p260}42{s260}\n");
    assert_exit0_stdout("c89-b2-int", &src, true, &expected);
}

// ---------------------------------------------------------------------------
// B3: exact extreme exponents
// ---------------------------------------------------------------------------

#[test]
fn c89_fix_b3_01_small_extreme_exponents_parity() {
    assert_exit0_stdout(
        "c89-b3-small",
        B3_SMALL_SOURCE,
        true,
        "1.000000000000000e-300\n1e-300\n",
    );
}

#[test]
fn c89_fix_b3_02_subnormal_extreme_exponents_parity() {
    assert_exit0_stdout(
        "c89-b3-sub",
        B3_SUBNORMAL_SOURCE,
        true,
        "-9.999888671826830e-321\n4.94065645841247e-324\n",
    );
}

#[test]
fn c89_fix_b3_03_large_extreme_exponents_parity() {
    assert_exit0_stdout(
        "c89-b3-large",
        B3_LARGE_SOURCE,
        true,
        "1.000000000000000e+300\n1e+300\n-1.000000000000000e+300\n-1e+300\n",
    );
}

// ---------------------------------------------------------------------------
// B4: exact rounding, %g/%#g rules and flags
// ---------------------------------------------------------------------------

#[test]
fn c89_fix_b4_01_rounding_and_g_rules_parity() {
    assert_exit0_stdout(
        "c89-b4",
        B4_ROUNDING_SOURCE,
        true,
        "1e+06\n1234.\n2\n2\n1.2\n1.4\n1000.\n1.\n1.\n0.00000\n1.e+06\n1.e+02\n100000\n1e+06\n0.0001\n1e-05\n0.0001\n1e+06\n1.23457e+08\n",
    );
}

#[test]
fn c89_fix_b4_02_flags_percent_and_literal_efg_parity() {
    assert_exit0_stdout(
        "c89-b4-flags",
        FLAGS_PERCENT_SOURCE,
        true,
        "fee=123\n5\n[feg=7]\npct=100% f=+2.50\n100%\nleft=[-2.50   ]\nzero=00003.50\nl1=2\nl2=2\nl3=1.2\nl4=1.4\n",
    );
}

// ---------------------------------------------------------------------------
// B5: mutable replay cell return-value escape
// ---------------------------------------------------------------------------

#[test]
fn c89_fix_b5_01_ptr_and_addr_escape_rejected() {
    assert_escape_rejected("c89-b5-ptr", B5_ESCAPE_PTR_SOURCE, "p");
    assert_escape_rejected("c89-b5-addr", B5_ESCAPE_ADDR_SOURCE, "p");
    assert_escape_rejected("c89-b5-ptr-arith", B5_ESCAPE_PTR_ARITH_SOURCE, "p");
    assert_escape_rejected("c89-b5-arr", B5_ESCAPE_ARR_ELEM_SOURCE, "arr");
    assert_escape_rejected("c89-b5-addr-arith", B5_ESCAPE_ADDR_ARITH_SOURCE, "p");
    assert_escape_rejected("c89-b5-local-copy", B5_ESCAPE_LOCAL_COPY_SOURCE, "p");
    assert_escape_rejected("c89-b5-reinterp", B5_ESCAPE_REINTERP_SOURCE, "p");
}

#[test]
fn c89_fix_b5_02_entry_readonly_scalar_access_allowed() {
    let ch = run_channels("c89-b5-char", B5_READ_CHAR_SOURCE, false);
    assert_eq!(ch.vm_exit, 97, "VM exit");
    assert_eq!(ch.vm_stdout, "", "VM stdout");
    assert_eq!(
        ch.c11.exit_code, 97,
        "c11-emit exit; stderr={}",
        ch.c11.stderr
    );
    assert_eq!(ch.c11.stdout, b"", "c11-emit stdout");
    assert_eq!(
        ch.llvm.exit_code, 97,
        "llvm-ir exit; stderr={}",
        ch.llvm.stderr
    );
    assert_eq!(ch.llvm.stdout, b"", "llvm-ir stdout");
    assert_eq!(ch.clang.exit_code, 97, "clang exit");
    assert_eq!(ch.clang.stdout, "", "clang stdout");
    assert_exit0_stdout("c89-b5-cmp", B5_READ_COMPARE_SOURCE, false, "");
    assert_exit0_stdout("c89-b5-arr-read", B5_READ_ARR_SOURCE, false, "");
}

#[test]
fn c89_fix_b5_03_local_addr_copy_conservative_reject_parity() {
    assert_conservative_reject_parity("c89-b5-qcmp", B5_READ_ADDR_COMPARE_SOURCE, "p", 0);
}

// ---------------------------------------------------------------------------
// Regression fixtures carried from c88 (p02/p03/p07/M2-05)
// ---------------------------------------------------------------------------

#[test]
fn c89_fix_reg_01_p07_p02_p03_m205_still_green() {
    assert_exit0_stdout("c89-reg-p07", P07_SOURCE, true, "v=3.500000\n");
    assert_exit0_stdout(
        "c89-reg-p02",
        P02_SOURCE,
        true,
        "f=3.500000|g=3.25|e=1.234500e+03|lf=-0.250000|prec=3.14|wide=3.25|round=2.000000",
    );
    let p03 = run_channels("c89-reg-p03", P03_SOURCE, true);
    let utiny_expected = "inf=inf|nan=nan|nz=-0.000000|zero=0.000000";
    let clang_expected = "inf=inf|nan=-nan|nz=-0.000000|zero=0.000000";
    assert_eq!(p03.vm_exit, 0, "p03 VM exit");
    assert_eq!(p03.vm_stdout, utiny_expected, "p03 VM stdout");
    assert_eq!(p03.c11.exit_code, 0, "p03 c11 exit");
    assert_eq!(
        String::from_utf8(p03.c11.stdout).expect("utf8"),
        utiny_expected,
        "p03 c11 stdout"
    );
    assert_eq!(p03.llvm.exit_code, 0, "p03 llvm exit");
    assert_eq!(
        String::from_utf8(p03.llvm.stdout).expect("utf8"),
        utiny_expected,
        "p03 llvm stdout"
    );
    assert_eq!(p03.clang.exit_code, 0, "p03 clang exit");
    assert_eq!(p03.clang.stdout, clang_expected, "p03 clang stdout");
    let m205 = run_channels("c89-reg-m205", M205_SOURCE, true);
    let m205_expected = "r=46\nt=-1.5\n";
    assert_eq!(m205.vm_exit, 44, "M2-05 VM exit");
    assert_eq!(m205.vm_stdout, m205_expected, "M2-05 VM stdout");
    assert_eq!(m205.c11.exit_code, 44, "M2-05 c11 exit");
    assert_eq!(
        String::from_utf8(m205.c11.stdout).expect("utf8"),
        m205_expected,
        "M2-05 c11 stdout"
    );
    assert_eq!(m205.llvm.exit_code, 44, "M2-05 llvm exit");
    assert_eq!(
        String::from_utf8(m205.llvm.stdout).expect("utf8"),
        m205_expected,
        "M2-05 llvm stdout"
    );
    assert_eq!(m205.clang.exit_code, 44, "M2-05 clang exit");
    assert_eq!(m205.clang.stdout, m205_expected, "M2-05 clang stdout");
}
