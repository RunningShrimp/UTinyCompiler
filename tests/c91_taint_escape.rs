//! r18-c91: regression suite for B5-TAINT-01/02/03: address/cell taint from a
//! mutable replay cell must not escape through comparison, branch or boolean
//! conversion, while read-only scalar access and pointer truthiness stay valid.
//!
//! r18-c92 extends the suite with state-3 address-bit/address-relation escapes
//! reached through integer/pointer arithmetic, int-to-pointer casts, boolean
//! conversions, derived-address loads and cross-block/loop local slots.
//!
//! r18-c94 replaces the taint analysis with a narrow entry read-only simulator:
//! only direct scalar content reads from pure-string-literal mutable cells
//! remain enabled; truthiness/null tests, local copies of a cell/element
//! pointer and pointer arithmetic on addresses are now conservatively rejected
//! by c11-emit while VM/llvm-ir/clang keep agreeing on the well-defined result.
//!
//! Test IDs: C91-TAINT-01..03, C91-TAINT-04..05, C91-TAINT-ALLOW-01..04,
//! C92-TAINT-01..05.

mod common;

use std::process::Command;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{
    C11_BACKEND, LLVM_IR_BACKEND, NativeOutcome, NativeRun, expect_run, native_for, native_outcome,
    native_request,
};

const TAINT_01_BIT16_RET_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(((long)&p & 16) != 0); }
"#;

const TAINT_02_BRANCH_BITS_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { long a = (long)&p; int r = 0; if (a & 16) r += 1; if (a & 32) r += 2; if (a & 64) r += 4; if (a & 128) r += 8; return r; }
"#;

const TAINT_03_SHIFT_BIT_RET_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)((((long)&p >> 4) & 1) != 0); }
"#;

const TAINT_04_TERNARY_BITS_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return ((((long)&p >> 4) & 1) ? 7 : 9); }
"#;

const TAINT_05_BRANCH_BIT16_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { if ((long)&p & 16) return 7; return 9; }
"#;

const TAINT_06_IF_INT_ADDR_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { if ((long)&p) return 1; return 2; }
"#;

const TAINT_07_LITERAL_PTR_CMP_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (p == "abc") ? 1 : 0; }
"#;

const TAINT_08_CONST_PTR_CMP_SOURCE: &str = r#"static const char *p = "abc";
static const char * const s = "abc";
int main(void) { return (p == s) ? 1 : 0; }
"#;

const TAINT_09_ARR_ADDR_BITS_SOURCE: &str = r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (int)(((long)&arr[0] & 16) != 0); }
"#;

const TAINT_10_LOOP_SLOT_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { long a = (long)&p; int r = 0; int i = 0; while (i < 2) { if (a & 16) r = r + 1; i = i + 1; } return r; }
"#;

const TAINT_11_STRUCT_FIELD_ADDR_SOURCE: &str = r#"struct S { const char *s; int n; };
static struct S st = {"abc", 5};
int main(void) { return (int)(long)&st.s; }
"#;

const ALLOW_IF_P_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { if (p) return 1; return 2; }
"#;

const ALLOW_P_NE0_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (p != 0) ? 1 : 2; }
"#;

const ALLOW_P_EQ0_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { if (p == 0) return 1; return 2; }
"#;

const ALLOW_ADDR_NE0_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { if (&p != 0) return 1; return 2; }
"#;

const ALLOW_NULL_LOCAL_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { const char *q = 0; if (p == q) return 1; return 2; }
"#;

const ALLOW_PTR_COPY_TRUTH_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { const char *q = p; if (q) return 1; return 2; }
"#;

const ALLOW_P0_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return p[0]; }
"#;

const ALLOW_Q_CONTENT_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { const char **q = &p; return (*q)[0]; }
"#;

const ALLOW_ARR00_SOURCE: &str = r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return arr[0][0]; }
"#;

const ALLOW_TERNARY_SCALAR_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return p[0] == 'a' ? p[1] : p[2]; }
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
    let (vm_exit, vm_stdout) = vm_run(&format!("{tag}-vm"), src, false);
    let _ = (vm_exit, vm_stdout);
    let llvm = native_ok(&format!("{tag}-llvm"), src, false, LLVM_IR_BACKEND);
    let _ = (llvm.exit_code, llvm.stdout);
    let clang = clang_run(&format!("{tag}-clang"), src);
    let _ = (clang.exit_code, clang.stdout);
    expect_c11_mutable_rejected(tag, src, cell);
}

/// r18-c94: legal programs outside the narrow entry read-only simulator are
/// conservatively rejected by c11-emit; VM, llvm-ir and clang still run them
/// and must agree on the observable result (a conservative refusal, not a
/// miscompile).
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
// B5-TAINT: address bits must not escape through compare/branch/bool casts
// ---------------------------------------------------------------------------

#[test]
fn c91_taint_01_minimal_three_repros_rejected() {
    assert_escape_rejected("c91-taint-01", TAINT_01_BIT16_RET_SOURCE, "p");
    assert_escape_rejected("c91-taint-02", TAINT_02_BRANCH_BITS_SOURCE, "p");
    assert_escape_rejected("c91-taint-03", TAINT_03_SHIFT_BIT_RET_SOURCE, "p");
}

#[test]
fn c91_taint_02_variants_rejected() {
    assert_escape_rejected("c91-taint-04", TAINT_04_TERNARY_BITS_SOURCE, "p");
    assert_escape_rejected("c91-taint-05", TAINT_05_BRANCH_BIT16_SOURCE, "p");
    assert_escape_rejected("c91-taint-06", TAINT_06_IF_INT_ADDR_SOURCE, "p");
    assert_escape_rejected("c91-taint-07", TAINT_07_LITERAL_PTR_CMP_SOURCE, "p");
    assert_escape_rejected("c91-taint-08", TAINT_08_CONST_PTR_CMP_SOURCE, "p");
    assert_escape_rejected("c91-taint-09", TAINT_09_ARR_ADDR_BITS_SOURCE, "arr");
    assert_escape_rejected("c91-taint-10", TAINT_10_LOOP_SLOT_SOURCE, "p");
    assert_escape_rejected("c91-taint-11", TAINT_11_STRUCT_FIELD_ADDR_SOURCE, "st");
}

// ---------------------------------------------------------------------------
// Allowed pointer truthiness/null tests and scalar reads stay four-way equal
// ---------------------------------------------------------------------------

#[test]
fn c91_taint_03_allowed_truthiness_and_null_tests_parity() {
    // r18-c94: pointer truthiness / null comparisons / pointer copies are no
    // longer accepted by the narrow entry simulator (conservative refusal);
    // VM, llvm-ir and clang still agree on the result.
    assert_conservative_reject_parity("c91-allow-if-p", ALLOW_IF_P_SOURCE, "p", 1);
    assert_conservative_reject_parity("c91-allow-p-ne0", ALLOW_P_NE0_SOURCE, "p", 1);
    assert_conservative_reject_parity("c91-allow-p-eq0", ALLOW_P_EQ0_SOURCE, "p", 2);
    assert_conservative_reject_parity("c91-allow-addr-ne0", ALLOW_ADDR_NE0_SOURCE, "p", 1);
    assert_conservative_reject_parity("c91-allow-null-local", ALLOW_NULL_LOCAL_SOURCE, "p", 2);
    assert_conservative_reject_parity("c91-allow-ptr-copy", ALLOW_PTR_COPY_TRUTH_SOURCE, "p", 1);
}

#[test]
fn c91_taint_04_allowed_scalar_reads_parity() {
    assert_exit_stdout("c91-allow-p0", ALLOW_P0_SOURCE, false, 97, "");
    assert_conservative_reject_parity("c91-allow-q-content", ALLOW_Q_CONTENT_SOURCE, "p", 97);
    assert_exit_stdout("c91-allow-arr00", ALLOW_ARR00_SOURCE, false, 97, "");
    assert_exit_stdout(
        "c91-allow-ternary-scalar",
        ALLOW_TERNARY_SCALAR_SOURCE,
        false,
        98,
        "",
    );
}

// ---------------------------------------------------------------------------
// r18-c92: address bits after integer/pointer arithmetic, casts and slot flow
// ---------------------------------------------------------------------------

const C92_01_MASK_INT_TO_PTR_CMP_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(((void *)((long)&p & 16)) != 0); }
"#;

const C92_02_SHIFT_INT_TO_PTR_CMP_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(((char *)((long)&p >> 1)) == 0); }
"#;

const C92_03_PTR_ADD_NE0_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(((char *)&p + 1) != 0); }
"#;

const C92_04_PTR_ADD_EQ0_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)((char *)&p + 1 == 0); }
"#;

const C92_05_LOADED_PTR_ADD_NE0_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)((p + 1) != 0); }
"#;

const C92_06_BOOL_MASK_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { _Bool b = (void *)((long)&p & 16); return (int)b; }
"#;

const C92_07_BOOL_SHIFT_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { _Bool b = (void *)((long)&p >> 1); return (int)b; }
"#;

const C92_08_BRANCH_MERGE_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { void *q = (void *)(long)&p; if (q) q = (void *)((long)&p & 16); return (int)(q != 0); }
"#;

const C92_09_IF_ELSE_SLOT_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { void *q = 0; if (1) q = (void *)((long)&p & 16); else q = (void *)(long)&p; return (q != 0) ? 1 : 0; }
"#;

const C92_10_WHILE_SLOT_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { int i = 0; void *q = 0; while (i < 1) q = (void *)((long)&p & 16), i = i + 1; return (q != 0) ? 1 : 0; }
"#;

const C92_11_DO_WHILE_SLOT_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { int i = 0; void *q = 0; do q = (void *)((long)&p & 16), i = i + 1; while (i < 1); return (q != 0) ? 1 : 0; }
"#;

const C92_12_ARR_ELEM_PTR_NULL_CMP_SOURCE: &str = r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { const char **q = arr; const char *r = q[0]; return (r == 0) ? 1 : 0; }
"#;

const C92_13_ARR_ADDR_MASK_SOURCE: &str = r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (int)(((void *)((long)&arr[0] & 16)) != 0); }
"#;

const C92_14_Q_INDEX_NULL_CMP_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { const char **q = &p; return (q[0] == 0) ? 1 : 0; }
"#;

const C92_15_GOTO_SLOT_BOOL_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { _Bool b = 0; int go = 1; if (go) goto L; b = 0; L: b = (void *)((long)&p & 16); return (int)b; }
"#;

const C92_16_PTR_ADD_SCALAR_READ_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return *((char *)&p + 0); }
"#;

const C92_17_PTR_INDEX_ADDR_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return p[(long)&p & 1]; }
"#;

const C92_18_BYTE_PLUS_ZERO_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(*((unsigned char *)((long)&p + 0))); }
"#;

const C92_19_INT_TO_PTR_PTR_ADD_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)((((char *)(long)&p) + 1) != 0); }
"#;

const C92_20_LOAD_PTR_PLUS_ZERO_NULL_CMP_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { const char *r = *(const char **)((long)&p + 0); return (r == 0) ? 1 : 0; }
"#;

const C92_21_TRUNC_ADDR_PTR_NULL_CMP_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(((void *)(long)(char)(long)&p) != 0); }
"#;

const C92_22_TRUNC_ADDR_BOOL_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { _Bool b = (void *)(long)(int)(long)&p; return (int)b; }
"#;

const C92_23_TRUNC_LOADED_PTR_NULL_CMP_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)(((void *)(long)(char)(long)p) != 0); }
"#;

const C92_24_TRUNC_LOADED_PTR_BOOL_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { _Bool b = (void *)(long)(int)(long)p; return (int)b; }
"#;

const C92_ALLOW_BOOL_INT_TO_PTR_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { _Bool b = (void *)(long)&p; return (int)b; }
"#;

const C92_ALLOW_VOIDPTR_LONG_CMP_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return (int)((void *)(long)&p != 0); }
"#;

const C92_ALLOW_P1_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { return p[1]; }
"#;

const C92_ALLOW_Q_INDEX_SCALAR_SOURCE: &str = r#"static const char *p = "abc";
int main(void) { const char **q = &p; return q[0][0]; }
"#;

const C92_ALLOW_ARR_PLUS_ONE_SCALAR_SOURCE: &str = r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (arr + 1)[0][0]; }
"#;

const C92_ALLOW_ARR_ELEM_NULL_CMP_SOURCE: &str = r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (arr[0] == 0) ? 1 : 0; }
"#;

/// Some derived-address programs fault in the deterministic VM at run time;
/// the c11-emit refusal is still a compile-time contract, so check clang
/// syntax/build and the c11 rejection without forcing a VM run.
fn assert_c11_rejected_only(tag: &str, src: &str, cell: &str) {
    let _ = clang_run(&format!("{tag}-clang"), src);
    expect_c11_mutable_rejected(tag, src, cell);
}

#[test]
fn c92_taint_01_int_to_ptr_and_ptr_add_compare_rejected() {
    assert_escape_rejected("c92-01", C92_01_MASK_INT_TO_PTR_CMP_SOURCE, "p");
    assert_escape_rejected("c92-02", C92_02_SHIFT_INT_TO_PTR_CMP_SOURCE, "p");
    assert_escape_rejected("c92-03", C92_03_PTR_ADD_NE0_SOURCE, "p");
    assert_escape_rejected("c92-04", C92_04_PTR_ADD_EQ0_SOURCE, "p");
    assert_escape_rejected("c92-05", C92_05_LOADED_PTR_ADD_NE0_SOURCE, "p");
    assert_escape_rejected("c92-13", C92_13_ARR_ADDR_MASK_SOURCE, "arr");
    assert_escape_rejected("c92-14", C92_14_Q_INDEX_NULL_CMP_SOURCE, "p");
}

#[test]
fn c92_taint_02_bool_casts_and_slot_merge_rejected() {
    assert_escape_rejected("c92-06", C92_06_BOOL_MASK_SOURCE, "p");
    assert_escape_rejected("c92-07", C92_07_BOOL_SHIFT_SOURCE, "p");
    assert_escape_rejected("c92-08", C92_08_BRANCH_MERGE_SOURCE, "p");
    assert_escape_rejected("c92-09", C92_09_IF_ELSE_SLOT_SOURCE, "p");
    assert_escape_rejected("c92-12", C92_12_ARR_ELEM_PTR_NULL_CMP_SOURCE, "arr");
    assert_escape_rejected("c92-15", C92_15_GOTO_SLOT_BOOL_SOURCE, "p");
}

#[test]
fn c92_taint_03_loop_slot_flow_rejected() {
    assert_escape_rejected("c92-10", C92_10_WHILE_SLOT_SOURCE, "p");
    assert_escape_rejected("c92-11", C92_11_DO_WHILE_SLOT_SOURCE, "p");
}

#[test]
fn c92_taint_04_derived_address_scalar_reads_rejected() {
    assert_escape_rejected("c92-16", C92_16_PTR_ADD_SCALAR_READ_SOURCE, "p");
    assert_escape_rejected("c92-17", C92_17_PTR_INDEX_ADDR_SOURCE, "p");
    assert_c11_rejected_only("c92-18", C92_18_BYTE_PLUS_ZERO_SOURCE, "p");
    assert_c11_rejected_only("c92-19", C92_19_INT_TO_PTR_PTR_ADD_SOURCE, "p");
    assert_c11_rejected_only("c92-20", C92_20_LOAD_PTR_PLUS_ZERO_NULL_CMP_SOURCE, "p");
}

#[test]
fn c92_taint_06_width_changing_int_casts_rejected() {
    assert_escape_rejected("c92-21", C92_21_TRUNC_ADDR_PTR_NULL_CMP_SOURCE, "p");
    assert_escape_rejected("c92-22", C92_22_TRUNC_ADDR_BOOL_SOURCE, "p");
    assert_escape_rejected("c92-23", C92_23_TRUNC_LOADED_PTR_NULL_CMP_SOURCE, "p");
    assert_escape_rejected("c92-24", C92_24_TRUNC_LOADED_PTR_BOOL_SOURCE, "p");
}

#[test]
fn c92_taint_05_allowed_pointer_truth_and_content_parity() {
    // r18-c94: bool/pointer casts, local address copies, array decay arithmetic
    // and pointer null tests are conservatively rejected; plain scalar content
    // reads remain four-channel equal.
    assert_conservative_reject_parity(
        "c92-allow-bool-int-to-ptr",
        C92_ALLOW_BOOL_INT_TO_PTR_SOURCE,
        "p",
        1,
    );
    assert_conservative_reject_parity(
        "c92-allow-voidptr-long-cmp",
        C92_ALLOW_VOIDPTR_LONG_CMP_SOURCE,
        "p",
        1,
    );
    assert_exit_stdout("c92-allow-p1", C92_ALLOW_P1_SOURCE, false, 98, "");
    assert_conservative_reject_parity(
        "c92-allow-q-index-scalar",
        C92_ALLOW_Q_INDEX_SCALAR_SOURCE,
        "p",
        97,
    );
    assert_conservative_reject_parity(
        "c92-allow-arr-plus-one-scalar",
        C92_ALLOW_ARR_PLUS_ONE_SCALAR_SOURCE,
        "arr",
        99,
    );
    assert_conservative_reject_parity(
        "c92-allow-arr-elem-null-cmp",
        C92_ALLOW_ARR_ELEM_NULL_CMP_SOURCE,
        "arr",
        0,
    );
}
