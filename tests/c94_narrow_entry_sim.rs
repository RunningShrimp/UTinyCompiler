//! r18-c94: the c90-c92 mutable-replay taint analysis is replaced by a narrow
//! body/type-driven entry read-only instruction simulator. Only direct scalar
//! content reads from mutable cells whose initializer group is a pure string
//! literal (no GlobalCell/other-global address reference) are replayed; every
//! address arithmetic, cast, compare, store, branch, return or call touching a
//! cell/element pointer is rejected by c11-emit with `E-LIR-UNSUPPORTED-INST`
//! and no published artifact. VM, llvm-ir and clang keep supporting mutable
//! cells; pure const replay and Module (entry-less obj) emission are unchanged.
//!
//! Test IDs: C94-B5-ADV-01..05, C94-REVIEW-31, C94-SOUND-01..02,
//! C94-ALLOW-01, C94-CONST-PARITY, C94-MODULE-OBJ.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{
    C11_BACKEND, LLVM_IR_BACKEND, NativeOutcome, NativeRun, expect_run, native_for, native_outcome,
    native_request,
};

const B5_ADV_CASES: &[(&str, &str, &str)] = &[
    (
        "B5-ADV-01-padd0-scalar-byte-load",
        r#"static const char *p = "abc";
int main(void) { return (int)(*(unsigned char *)(&p + 0)); }
"#,
        "p",
    ),
    (
        "B5-ADV-02-arr-elem-self-ref",
        r#"static const char *arr[2] = {"ab", (const char *)arr};
int main(void) { return arr[1][0]; }
"#,
        "arr",
    ),
    (
        "B5-ADV-03-arr-elem-const-ptr-cell",
        r#"static const char * const s = "xyz";
static const char *arr[2] = {"ab", (const char *)&s};
int main(void) { return arr[1][0]; }
"#,
        "arr",
    ),
    (
        "B5-ADV-04-local-q-copy",
        r#"static const char *p = "abc";
int main(void) { const char **q = &p; return (int)(*(unsigned char *)(q + 0)); }
"#,
        "p",
    ),
    (
        "B5-ADV-05-q2-arr-cast-arrtype",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { typedef unsigned char B[16]; return (int)((B *)arr)[0][0]; }
"#,
        "arr",
    ),
];

/// The 31 representative bypass probes from the r18-c92 independent review:
/// quick_probes 1..6. Each entry names the mutable cell the restored
/// WholeProgram rejection must report; `None` marks the two user-defined
/// `__utiny_globals_init*` marker-name programs that must still be rejected
/// (with any E-LIR diagnostic) and publish nothing.
const REVIEW_BYPASS_CASES: &[(&str, &str, Option<&str>)] = &[
    (
        "q_padd_load_long",
        r#"static const char *p = "abc";
int main(void) { return (int)(*(long *)(&p + 0)); }
"#,
        Some("p"),
    ),
    (
        "q_arr_cross_init_byte",
        r#"static int m = 7;
static const char *arr[2] = {"ab", (const char *)&m};
int main(void) { return arr[1][0]; }
"#,
        Some("m"),
    ),
    (
        "q_arr_cross_init_sum",
        r#"static int m = 7;
static const char *arr[2] = {"ab", (const char *)&m};
int main(void) { return arr[1][0] + arr[0][0]; }
"#,
        Some("m"),
    ),
    (
        "q_empty_extra",
        r#"static const char *p = "abc";
int main(void) { return p[0]; }
"#,
        Some("p"),
    ),
    (
        "q2_arr_cast_byte",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (int)*(unsigned char *)arr; }
"#,
        Some("arr"),
    ),
    (
        "q2_arr_cast_byte_idx",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (int)((unsigned char *)arr)[1]; }
"#,
        Some("arr"),
    ),
    (
        "q2_arr_void_cast_byte",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { unsigned char *b = (unsigned char *)(void *)arr; return (int)b[0]; }
"#,
        Some("arr"),
    ),
    (
        "q2_arr_cast_long",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (int)*(long *)arr; }
"#,
        Some("arr"),
    ),
    (
        "q2_arr_cast_arrtype",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { typedef unsigned char B[16]; return (int)((B *)arr)[0][0]; }
"#,
        Some("arr"),
    ),
    (
        "q2_arr_cast_padd_after",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (int)*(unsigned char *)(arr + 0); }
"#,
        Some("arr"),
    ),
    (
        "q2_p_cast_byte",
        r#"static const char *p = "abc";
int main(void) { return (int)*(unsigned char *)p; }
"#,
        Some("p"),
    ),
    (
        "q3_cell_byte_branch_bit4",
        r#"static const char *p = "abc";
int main(void) { if ((*(unsigned char *)(&p + 0)) & 16) return 7; return 9; }
"#,
        Some("p"),
    ),
    (
        "q3_cell_byte_branch_bit1",
        r#"static const char *p = "abc";
int main(void) { if ((*(unsigned char *)(&p + 0)) & 2) return 7; return 9; }
"#,
        Some("p"),
    ),
    (
        "q3_padd_load_long_cmp",
        r#"static const char *p = "abc";
int main(void) { return (int)(*(long *)(&p + 0) == 0); }
"#,
        Some("p"),
    ),
    (
        "q4_user_init_marker_ret",
        r#"static const char *p = "abc";
int __utiny_globals_init_evil(void) { return (int)(long)&p; }
int main(void) { return __utiny_globals_init_evil(); }
"#,
        None,
    ),
    (
        "q4_user_init_marker_arg",
        r#"static const char *p = "abc";
int __utiny_globals_init_evil(const char **q) { return (int)(long)(*q); }
int main(void) { return __utiny_globals_init_evil(&p); }
"#,
        Some("p"),
    ),
    (
        "q4_user_init_marker_clean",
        r#"int __utiny_globals_init_evil(int x) { return x + 1; }
int main(void) { return __utiny_globals_init_evil(2); }
"#,
        None,
    ),
    (
        "q5_not_p_ret",
        r#"static const char *p = "abc";
int main(void) { return !p; }
"#,
        Some("p"),
    ),
    (
        "q5_not_p_branch",
        r#"static const char *p = "abc";
int main(void) { if (!p) return 1; return 2; }
"#,
        Some("p"),
    ),
    (
        "q5_p_and_1",
        r#"static const char *p = "abc";
int main(void) { return (p && 1) ? 1 : 2; }
"#,
        Some("p"),
    ),
    (
        "q5_p_or_0",
        r#"static const char *p = "abc";
int main(void) { return (p || 0) ? 1 : 2; }
"#,
        Some("p"),
    ),
    (
        "q5_p_eq_0",
        r#"static const char *p = "abc";
int main(void) { return (p == 0) ? 1 : 2; }
"#,
        Some("p"),
    ),
    (
        "q5_addr_eq_0",
        r#"static const char *p = "abc";
int main(void) { return (&p == 0) ? 1 : 2; }
"#,
        Some("p"),
    ),
    (
        "q5_addr_not",
        r#"static const char *p = "abc";
int main(void) { return !(&p); }
"#,
        Some("p"),
    ),
    (
        "q5_arr_eq_0",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (arr == 0) ? 1 : 2; }
"#,
        Some("arr"),
    ),
    (
        "q6_arr_self_ref",
        r#"static const char *arr[2] = {"ab", (const char *)arr};
int main(void) { return arr[1][0]; }
"#,
        Some("arr"),
    ),
    (
        "q6_arr_self_elem_ref",
        r#"static const char *arr[2] = {"ab", (const char *)&arr[0]};
int main(void) { return arr[1][0]; }
"#,
        Some("arr"),
    ),
    (
        "q6_arr_const_ptr_cell_ref",
        r#"static const char * const s = "xyz";
static const char *arr[2] = {"ab", (const char *)&s};
int main(void) { return arr[1][0]; }
"#,
        Some("arr"),
    ),
    (
        "q6_arr_const_struct_ref",
        r#"struct S { const char *p; };
static const struct S st = {"abc"};
static const char *arr[2] = {"ab", (const char *)&st};
int main(void) { return arr[1][0]; }
"#,
        Some("arr"),
    ),
    (
        "q6_arr_self_ref_byte1",
        r#"static const char *arr[2] = {"ab", (const char *)arr};
int main(void) { return (int)((unsigned char *)arr[1])[1]; }
"#,
        Some("arr"),
    ),
    (
        "q6_arr_self_branch",
        r#"static const char *arr[2] = {"ab", (const char *)arr};
int main(void) { if (arr[1][0] & 16) return 7; return 9; }
"#,
        Some("arr"),
    ),
];

/// Additional address-leak variants from the r18-c92 independent adversarial
/// and extra probe runs (all accepted by the deleted entry replay).
const EXTRA_BYPASS_CASES: &[(&str, &str, &str)] = &[
    (
        "adv_cell_byte0",
        r#"static const char *p = "abc";
int main(void) { return (int)(*(unsigned char *)(&p + 0)); }
"#,
        "p",
    ),
    (
        "adv_cell_byte1",
        r#"static const char *p = "abc";
int main(void) { return (int)((unsigned char *)(&p + 0))[1]; }
"#,
        "p",
    ),
    (
        "adv_cell_byte_back",
        r#"static const char *p = "abc";
int main(void) { return (int)(*(unsigned char *)((&p + 1) - 1)); }
"#,
        "p",
    ),
    (
        "adv_cell_byte_void_roundtrip",
        r#"static const char *p = "abc";
int main(void) { return (int)(*(unsigned char *)(void *)(long)(&p + 0)); }
"#,
        "p",
    ),
    (
        "adv_cell_byte_branch",
        r#"static const char *p = "abc";
int main(void) { if (*(unsigned char *)(&p + 0) & 1) return 7; return 9; }
"#,
        "p",
    ),
    (
        "adv_cell_byte_cmp",
        r#"static const char *p = "abc";
int main(void) { return (int)((*(unsigned char *)(&p + 0)) == 0); }
"#,
        "p",
    ),
    (
        "adv_cell_byte_array_ptr",
        r#"static const char *p = "abc";
int main(void) { typedef unsigned char B[8]; return (int)(*(B *)(&p + 0))[0]; }
"#,
        "p",
    ),
    (
        "adv_local_q_cell_byte",
        r#"static const char *p = "abc";
int main(void) { const char **q = &p; return (int)(*(unsigned char *)(q + 0)); }
"#,
        "p",
    ),
    (
        "adv_local_q_cell_byte5",
        r#"static const char *p = "abc";
int main(void) { const char **q = &p; return (int)((unsigned char *)(q + 0))[5]; }
"#,
        "p",
    ),
    (
        "adv_arr_decay_byte",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (int)(*(unsigned char *)(arr + 0)); }
"#,
        "arr",
    ),
    (
        "adv_arr_addr_byte",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (int)(*(unsigned char *)(&arr + 0)); }
"#,
        "arr",
    ),
    (
        "adv_arr_elem_addr_byte",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return (int)(*(unsigned char *)(&arr[0] + 0)); }
"#,
        "arr",
    ),
    (
        "adv_arr_q_byte0",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { const char **q = arr; return (int)(*(unsigned char *)(q + 0)); }
"#,
        "arr",
    ),
    (
        "adv_arr_q_byte1",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { const char **q = arr; return (int)(*(unsigned char *)(q + 1)); }
"#,
        "arr",
    ),
    (
        "adv_constint0_cmp_tainted",
        r#"static const char *p = "abc";
int main(void) { return (int)(p != (void *)(long)0); }
"#,
        "p",
    ),
    (
        "adv_constint0_addr_cmp",
        r#"static const char *p = "abc";
int main(void) { return (int)(&p != (void *)(long)0); }
"#,
        "p",
    ),
    (
        "extra_padd_load_long_branch",
        r#"static const char *p = "abc";
int main(void) { if (*(long *)(&p + 0) != 0) return 7; return 9; }
"#,
        "p",
    ),
    (
        "extra_padd_load_long_shift",
        r#"static const char *p = "abc";
int main(void) { long v = *(long *)(&p + 0); return (int)((v >> 4) & 1); }
"#,
        "p",
    ),
    (
        "extra_padd_load_long_local",
        r#"static const char *p = "abc";
int main(void) { long *lp = (long *)(&p + 0); return (int)(*lp); }
"#,
        "p",
    ),
    (
        "extra_padd_byte_slot_branch",
        r#"static const char *p = "abc";
int main(void) { unsigned char c = *(unsigned char *)(&p + 0); if (c & 1) return 1; return 2; }
"#,
        "p",
    ),
    (
        "extra_padd_byte_slot_loop",
        r#"static const char *p = "abc";
int main(void) { unsigned char b = *(unsigned char *)(&p + 0); int i = 0; while (i < (b & 1)) i = i + 1; return i; }
"#,
        "p",
    ),
    (
        "extra_padd_byte_shift",
        r#"static const char *p = "abc";
int main(void) { return (int)(((*(unsigned char *)(&p + 0)) >> 4) & 1); }
"#,
        "p",
    ),
    (
        "struct_field_addr",
        r#"struct S { const char *s; int n; };
static struct S st = {"abc", 5};
int main(void) { return (int)(long)&st.s; }
"#,
        "st",
    ),
    (
        "union_mut",
        r#"union U { const char *p; long l; };
static union U u = {"abc"};
int main(void) { return (int)(long)u.p; }
"#,
        "u",
    ),
    (
        "helper_addr",
        r#"static const char *p = "abc";
int get(void) { return (int)(long)&p; }
int main(void) { return get(); }
"#,
        "p",
    ),
];

struct ClangRun {
    exit_code: i32,
    stdout: String,
}

fn manifest(stdlib: bool) -> String {
    format!(
        "{{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
    )
}

fn project(tag: &str, src: &str) -> TempProject {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    p.write("project.json", &manifest(false));
    p
}

fn vm_run(tag: &str, src: &str) -> (i32, String) {
    let p = project(tag, src);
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

/// The VM build must succeed; a runtime fault is allowed for the
/// implementation-defined address-bit programs.
fn vm_build_and_maybe_run(tag: &str, src: &str) -> Option<i32> {
    let p = project(tag, src);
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
    match execute_v2_with_output(verified, RunLimitsV2::default()) {
        Ok(exec) => Some(match exec.values.first() {
            Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
            _ => 0,
        }),
        Err(_) => None,
    }
}

fn clang_run(tag: &str, src: &str) -> ClangRun {
    let p = project(tag, src);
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

fn native_ok(tag: &str, src: &str, backend: &str) -> NativeRun {
    let p = project(tag, src);
    expect_run(native_for(&p, backend, 0, true, tag), tag)
}

fn expect_c11_mutable_rejected(tag: &str, src: &str, cell: &str) {
    let p = project(&format!("{tag}-c11"), src);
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

fn expect_c11_any_rejection_no_artifact(tag: &str, src: &str) {
    let p = project(&format!("{tag}-c11"), src);
    let out = p.path().join("app.bin");
    let cache = p.path().join("cache");
    let outcome = native_outcome(&p, &native_request(C11_BACKEND, 0, true, &cache), &out);
    match outcome {
        NativeOutcome::Failed(diag) => {
            assert!(
                diag.code.starts_with("E-LIR-"),
                "{tag}: expected an E-LIR rejection, got {} {}",
                diag.code,
                diag.message
            );
            assert!(!out.exists(), "{tag}: refused build must publish nothing");
        }
        NativeOutcome::Run(run) => panic!(
            "{tag}: c11-emit must reject the program, ran exit={} stdout={:?}",
            run.exit_code,
            String::from_utf8_lossy(&run.stdout)
        ),
    }
}

fn assert_bypass_rejected(tag: &str, src: &str, cell: &str) {
    let _vm_exit = vm_build_and_maybe_run(&format!("{tag}-vm"), src);
    let llvm = native_ok(&format!("{tag}-llvm"), src, LLVM_IR_BACKEND);
    let _ = (llvm.exit_code, llvm.stdout);
    let clang = clang_run(&format!("{tag}-clang"), src);
    let _ = (clang.exit_code, clang.stdout);
    expect_c11_mutable_rejected(tag, src, cell);
}

fn assert_bypass_rejected_any_code(tag: &str, src: &str) {
    let _vm_exit = vm_build_and_maybe_run(&format!("{tag}-vm"), src);
    let llvm = native_ok(&format!("{tag}-llvm"), src, LLVM_IR_BACKEND);
    let _ = (llvm.exit_code, llvm.stdout);
    let clang = clang_run(&format!("{tag}-clang"), src);
    let _ = (clang.exit_code, clang.stdout);
    expect_c11_any_rejection_no_artifact(tag, src);
}

/// Pure const cells still replay in WholeProgram c11-emit with four-channel
/// parity.
fn assert_four_channel_parity(tag: &str, src: &str, exit: i32, expected: &str) {
    let (vm_exit, vm_stdout) = vm_run(&format!("{tag}-vm"), src);
    let c11 = native_ok(&format!("{tag}-c11"), src, C11_BACKEND);
    let llvm = native_ok(&format!("{tag}-llvm"), src, LLVM_IR_BACKEND);
    let clang = clang_run(&format!("{tag}-clang"), src);
    assert_eq!(vm_exit, exit, "{tag}: VM exit");
    assert_eq!(vm_stdout, expected, "{tag}: VM stdout");
    assert_eq!(
        c11.exit_code, exit,
        "{tag}: c11-emit exit; stderr={}",
        c11.stderr
    );
    assert_eq!(
        String::from_utf8(c11.stdout).expect("utf8"),
        expected,
        "{tag}: c11-emit stdout"
    );
    assert_eq!(
        llvm.exit_code, exit,
        "{tag}: llvm-ir exit; stderr={}",
        llvm.stderr
    );
    assert_eq!(
        String::from_utf8(llvm.stdout).expect("utf8"),
        expected,
        "{tag}: llvm-ir stdout"
    );
    assert_eq!(clang.exit_code, exit, "{tag}: clang exit");
    assert_eq!(clang.stdout, expected, "{tag}: clang stdout");
}

#[test]
fn c94_b5_adv_01_to_05_rejected() {
    for (tag, src, cell) in B5_ADV_CASES {
        assert_bypass_rejected(tag, src, cell);
    }
}

#[test]
fn c94_review_31_bypass_representatives() {
    assert_eq!(REVIEW_BYPASS_CASES.len(), 31);
    for (tag, src, cell) in REVIEW_BYPASS_CASES {
        // q_empty_extra is the plain `p[0]` scalar-content read that the
        // narrow simulator deliberately restores (not a bypass); every other
        // entry in the 31-case review list must be conservatively rejected.
        if *tag == "q_empty_extra" {
            assert_four_channel_parity(tag, src, 97, "");
            continue;
        }
        match cell {
            Some(cell) => assert_bypass_rejected(tag, src, cell),
            None => assert_bypass_rejected_any_code(tag, src),
        }
    }
}

#[test]
fn c94_extra_adversarial_and_extra_bypasses_rejected() {
    for (tag, src, cell) in EXTRA_BYPASS_CASES {
        assert_bypass_rejected(tag, src, cell);
    }
}

#[test]
fn c94_safe_literal_init_soundness() {
    // A mutable cell whose initializer group mentions its own cell address or
    // another global cell address is not a safe literal cell, even when the
    // entry function only reads the literal-looking element 0.
    assert_bypass_rejected(
        "c94-safe-arr-self-ref-elem0",
        r#"static const char *arr[2] = {"ab", (const char *)arr};
int main(void) { return arr[0][0]; }
"#,
        "arr",
    );
    assert_bypass_rejected(
        "c94-safe-arr-self-elem-ref",
        r#"static const char *arr[2] = {"ab", (const char *)&arr[0]};
int main(void) { return arr[0][0]; }
"#,
        "arr",
    );
    assert_bypass_rejected(
        "c94-safe-arr-other-global",
        r#"static int m = 7;
static const char *arr[2] = {"ab", (const char *)&m};
int main(void) { return arr[0][0]; }
"#,
        "m",
    );
    assert_bypass_rejected(
        "c94-safe-arr-const-ptr-cell",
        r#"static const char * const s = "xyz";
static const char *arr[2] = {"ab", (const char *)&s};
int main(void) { return arr[0][0]; }
"#,
        "arr",
    );
    assert_bypass_rejected(
        "c94-safe-arr-const-struct",
        r#"struct S { const char *p; };
static const struct S st = {"abc"};
static const char *arr[2] = {"ab", (const char *)&st};
int main(void) { return arr[0][0]; }
"#,
        "arr",
    );
    assert_bypass_rejected(
        "c94-safe-q-inits-from-p-addr",
        r#"static const char *p = "abc";
static const char *q = (const char *)&p;
int main(void) { return q[0]; }
"#,
        "q",
    );
}

#[test]
fn c94_narrow_shape_soundness() {
    // StoreLocal of an ElemPtr/CellPtr outside the prologue binding triple.
    assert_bypass_rejected(
        "c94-shape-local-ptr-copy",
        r#"static const char *p = "abc";
int main(void) { const char *q = p; return q[0]; }
"#,
        "p",
    );
    assert_bypass_rejected(
        "c94-shape-local-addr-copy",
        r#"static const char *p = "abc";
int main(void) { const char **q = &p; return (*q)[0]; }
"#,
        "p",
    );
    // Array element store (StorePtrAt is outside the read-only whitelist).
    assert_bypass_rejected(
        "c94-shape-array-store",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { arr[0] = "xy"; return arr[0][0]; }
"#,
        "arr",
    );
    // Return / Cast / Compare / Branch touching ElemPtrArith, ElemPtr or
    // CellPtr must all be rejected.
    assert_bypass_rejected(
        "c94-shape-return-elem-arith",
        r#"static const char *p = "abc";
int main(void) { return (int)(long)(p + 1); }
"#,
        "p",
    );
    assert_bypass_rejected(
        "c94-shape-cast-cell-ptr",
        r#"static const char *p = "abc";
int main(void) { return (int)(long)&p; }
"#,
        "p",
    );
    assert_bypass_rejected(
        "c94-shape-compare-elem-ptr",
        r#"static const char *p = "abc";
int main(void) { return (p != 0) ? 1 : 0; }
"#,
        "p",
    );
    assert_bypass_rejected(
        "c94-shape-branch-bool-cast",
        r#"static const char *p = "abc";
int main(void) { if (p) return 1; return 2; }
"#,
        "p",
    );
    // Struct/union cells holding pointers are never accepted by the narrow
    // simulator even when initialized from a string literal.
    assert_bypass_rejected(
        "c94-shape-struct-ptr",
        r#"struct S { const char *s; int n; };
static struct S st = {"abc", 5};
int main(void) { return st.n + st.s[0]; }
"#,
        "st",
    );
    assert_bypass_rejected(
        "c94-shape-union-ptr",
        r#"union U { const char *p; long l; };
static union U u = {"abc"};
int main(void) { return (int)(long)u.p; }
"#,
        "u",
    );
    // Non-entry references remain rejected even when their access shape is a
    // plain scalar read.
    assert_bypass_rejected(
        "c94-shape-helper-ref",
        r#"static const char *p = "abc";
int get(void) { return p[0]; }
int main(void) { return get(); }
"#,
        "p",
    );
}

#[test]
fn c94_allowed_narrow_scalar_reads_parity() {
    assert_four_channel_parity(
        "c94-allow-arr-sum",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return arr[0][0] + arr[1][1]; }
"#,
        197,
        "",
    );
    assert_four_channel_parity(
        "c94-allow-p-clean-index",
        r#"static const char *p = "abc";
int main(void) { return p[1 - 1]; }
"#,
        97,
        "",
    );
    assert_four_channel_parity(
        "c94-allow-p-content-byte",
        r#"static const char *p = "abc";
int main(void) { return (int)(unsigned char)p[2]; }
"#,
        99,
        "",
    );
    assert_four_channel_parity(
        "c94-allow-names-elem",
        r#"static const char *names[2] = {"a", "b"};
int main(void) { return names[1][0]; }
"#,
        98,
        "",
    );
    assert_four_channel_parity(
        "c94-allow-two-cells",
        r#"static const char *a = "xy";
static const char *b = "zw";
int main(void) { return a[1] + b[1] - 180; }
"#,
        60,
        "",
    );
    assert_four_channel_parity(
        "c94-allow-scalar-compare",
        r#"static const char *p = "abc";
int main(void) { return (p[0] == 'a' && p[1] == 'b' && p[2] == 'c') ? 0 : 1; }
"#,
        0,
        "",
    );
    assert_four_channel_parity(
        "c94-allow-scalar-branch",
        r#"static const char *p = "abc";
int main(void) { return p[0] == 'a' ? p[1] : p[2]; }
"#,
        98,
        "",
    );
}

#[test]
fn c94_pure_const_globals_still_four_channel_parity() {
    assert_four_channel_parity(
        "c94-const-ptr-cell",
        r#"static const char * const s = "xyz";
int main(void) { return s[0]; }
"#,
        120,
        "",
    );
    assert_four_channel_parity(
        "c94-const-struct-ptr",
        r#"struct S { const char *s; int n; };
static const struct S st = {"abc", 5};
int main(void) { return st.n + st.s[1]; }
"#,
        103,
        "",
    );
    assert_four_channel_parity(
        "c94-const-array",
        r#"static const char buf[] = "abc";
int main(void) { return buf[1]; }
"#,
        98,
        "",
    );
}

fn utiny_bin() -> &'static Path {
    static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .parent()
            .and_then(Path::parent)
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        profile_dir.join(bin_name)
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

/// Module mode (`--emit obj`, entry-less N-01b) still defines one module-level
/// object per owned mutable cell; the narrow entry simulator only affects
/// WholeProgram entry replay.
#[test]
fn c94_module_obj_mutable_pointer_still_works() {
    const MODULE_MANIFEST: &str = r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#;
    let p = TempProject::new("c94-module-obj");
    p.write(
        "tu.c",
        r#"static const char *p = "abc";
int get(void) { return p[0]; }
"#,
    );
    p.write(
        "driver.c",
        "extern int get(void);\nint main(void) { return get(); }\n",
    );
    p.write("project.json", MODULE_MANIFEST);
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-native",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--cc-arg",
            "-O0",
            "--out",
            "w5s.o",
        ],
    );
    assert!(
        out.status.success(),
        "[module-obj] build failed: {}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let link = Command::new("clang")
        .current_dir(p.path())
        .args(["-o", "w5s_prog", "w5s.o", "driver.c"])
        .output()
        .expect("spawn clang link");
    assert!(
        link.status.success(),
        "[module-obj] clang link failed: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(p.path().join("w5s_prog"))
        .current_dir(p.path())
        .output()
        .expect("run module binary");
    assert_eq!(
        run.status.code(),
        Some(97),
        "module obj mutable pointer value"
    );
}
