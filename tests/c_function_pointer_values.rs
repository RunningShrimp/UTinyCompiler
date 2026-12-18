//! W9-B (2026-12-19): the function-pointer value family — `&func`, function
//! pointer <-> integer casts, function pointer vs null-pointer constant.
//!
//! Red state on r8 (2cd3f65), measured on the orchestrator fragments:
//!   - `(unsigned long)declared_fn` / `(unsigned long)fn_ptr` ->
//!     E-TYPE-ASSIGN "cannot convert void (*)() to unsigned long"
//!   - `&func` (any context) -> E-C11-DECLARATION "unknown local {name}"
//!     (lower_addr_of only consulted locals)
//!   - `fn_ptr == 0` -> E-TYPE-OPERATOR "operator requires arithmetic operands"
//!
//! Contract (C11 6.3.2.1p4 / 6.3.2.3 / 6.5.9): a function designator decays
//! to a function pointer except as sizeof/& operand; pointer<->integer casts
//! follow the object-pointer rule (implementation-defined mapping); any
//! pointer compares against a null-pointer constant; same-type function
//! pointers compare with ==/!=.
//!
//! clang 21.1.8 `-std=gnu11 -O0` adjudication (probe sources under
//! fix/w9b/probe, measured 2026-12-19):
//!
//!   accepted, no warning: `(unsigned long)f`, `(FP)5`, `f == 0`, `f != 0`,
//!     `f == (void *)0`, `0 != f`, `p ? :`, `(void *)f`, `(FP)v`;
//!
//!   accepted with warning only (utiny must not error): `int *ip = f`,
//!     `f == &x`, `f < g`;
//!
//!   hard error (utiny must error too): `void (*f)(void) = 5`,
//!     `unsigned long a = f` (implicit pointer->integer, -Wint-conversion).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use utiny_compiler::ir::v2::RunLimitsV2;
use utiny_compiler::{ProjectInput, RunOutput, Session};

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
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("cargo build utiny-cli");
            assert!(status.success(), "cargo build utiny-cli failed");
        }
        candidate
    })
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-w9b-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    fn dir(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Freestanding kernel-style TU: declared/defined functions, no stdio.
fn write_project(p: &TempProject, src: &str) {
    p.write("main.c", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#,
    );
}

/// `utiny check --error-format json`: (exit rc, NDJSON diagnostic stream —
/// the pure diagnostic stream is written to stderr, like rustc's).
fn check_json(p: &TempProject) -> (Option<i32>, String) {
    let out = Command::new(utiny_bin())
        .args([
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "json",
        ])
        .current_dir(p.dir())
        .output()
        .expect("spawn utiny check");
    let mut stream = String::from_utf8_lossy(&out.stdout).into_owned();
    stream.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code(), stream)
}

fn assert_check_clean(p: &TempProject, tag: &str) {
    let (rc, stdout) = check_json(p);
    assert_eq!(
        rc,
        Some(0),
        "{tag}: check must accept, got diagnostics:\n{stdout}"
    );
    assert!(
        !stdout.contains("\"level\":\"error\""),
        "{tag}: check must report no error-level diagnostics:\n{stdout}"
    );
}

/// VM channel: build + run `main`, return its i32 exit value.
fn vm_run_main(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    write_project(&p, src);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("manifest");
    let build = Session::new().build(&input).unwrap_or_else(|e| {
        panic!(
            "VM build failed for {tag}:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}", d.code, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let out = build
        .program
        .execute_entry(RunLimitsV2::default())
        .unwrap_or_else(|d| panic!("VM run failed for {tag}: [{}] {}", d.code, d.message));
    let RunOutput::V2(v2) = out else {
        panic!("expected IR v2 output for {tag}");
    };
    let val: i32 = v2
        .values
        .first()
        .expect("i32 return value")
        .display_cli()
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("expected i32 return value for {tag}"));
    val
}

/// Native c11-emit channel vs `clang -std=gnu11 -O0`: exit codes must be
/// equal and must equal `expected`.
fn native_and_clang_rc(tag: &str, src: &str, expected: i32) {
    let p = TempProject::new(tag);
    write_project(&p, src);
    let build = Command::new(utiny_bin())
        .args([
            "build",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            "c11-emit",
            "--emit",
            "exe",
            "--out",
            "app",
            "--manifest",
            "project.json",
        ])
        .current_dir(p.dir())
        .output()
        .expect("spawn utiny build");
    assert!(
        build.status.success(),
        "{tag}: native build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    p.write("clang_main.c", src);
    let cc = Command::new("clang")
        .args(["-std=gnu11", "-O0", "-o", "clang_app", "clang_main.c"])
        .current_dir(p.dir())
        .output()
        .expect("spawn clang");
    assert!(
        cc.status.success(),
        "{tag}: clang refused the adjudication source:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = Command::new(p.0.join("app"))
        .output()
        .expect("run utiny exe");
    let run_clang = Command::new(p.0.join("clang_app"))
        .output()
        .expect("run clang exe");
    let native_rc = run.status.code().expect("utiny exe rc");
    let clang_rc = run_clang.status.code().expect("clang exe rc");
    assert_eq!(native_rc, clang_rc, "{tag}: native rc must match clang rc");
    assert_eq!(native_rc, expected, "{tag}: unexpected program verdict");
}

const DECLARED: &str = "void entry_SYSCALL_64(void);\n";
const DEFINED: &str = "void ef(void) {}\nvoid ef2(void) {}\n";

/// The eight r8-rejected forms must become clean `check` accepts.
#[test]
fn accept_forms_check_clean() {
    let forms: [(&str, String); 8] = [
        (
            "w9f_01_fn_to_ulong",
            format!(
                "{DECLARED}unsigned long a = (unsigned long)entry_SYSCALL_64;\nint main(void) {{ return a != 0; }}\n"
            ),
        ),
        (
            "w9f_02_addr_of_in_ptr_init",
            format!(
                "{DECLARED}int main(void) {{ void (*p)(void) = &entry_SYSCALL_64; return p == 0; }}\n"
            ),
        ),
        (
            "w9f_03_fp_eq_zero",
            format!(
                "{DECLARED}int main(void) {{ void (*p)(void) = entry_SYSCALL_64; return p == 0; }}\n"
            ),
        ),
        (
            "w9f_05_range_compare",
            format!(
                "{DECLARED}void entry_SYSCALL_64_safe_stack(void);\nint f(unsigned long ip) {{ return ip >= (unsigned long)entry_SYSCALL_64 && ip < (unsigned long)entry_SYSCALL_64_safe_stack; }}\nint main(void) {{ return f(1); }}\n"
            ),
        ),
        (
            "w9f_06_fn_ptr_var_to_ulong",
            format!(
                "{DECLARED}int main(void) {{ void (*p)(void) = entry_SYSCALL_64; unsigned long a = (unsigned long)p; return a != 0 ? 0 : 1; }}\n"
            ),
        ),
        (
            "w9f_07_addr_of_defined_fn",
            format!("{DEFINED}int main(void) {{ void (*p)(void) = &ef; return p == 0; }}\n"),
        ),
        (
            "w9f_08_defined_fn_to_ulong",
            format!(
                "{DEFINED}int main(void) {{ unsigned long a = (unsigned long)ef; return a != 0 ? 0 : 1; }}\n"
            ),
        ),
        (
            "w9f_10_addr_of_spaced",
            format!(
                "{DECLARED}int main(void) {{ void (*p)(void) = & entry_SYSCALL_64; (void)p; return 0; }}\n"
            ),
        ),
    ];
    for (tag, src) in forms {
        let p = TempProject::new(tag);
        write_project(&p, &src);
        assert_check_clean(&p, tag);
    }
}

/// clang adjudicates these as warning-only; utiny must not error either.
/// (Out of scope, left as-is: `ef == &x` compares a function pointer with
/// an object pointer — clang warns, utiny still fails with an IR-level
/// error, because the VM has no faithful representation for it.)
#[test]
fn clang_warning_conversions_accepted() {
    for (tag, src) in [
        (
            "fp_to_obj_ptr_init",
            format!("{DEFINED}int main(void) {{ int *ip = ef; return ip != 0 ? 0 : 1; }}\n"),
        ),
        (
            "fp_to_void_ptr_init",
            format!("{DEFINED}int main(void) {{ void *v = ef; return v != 0 ? 0 : 1; }}\n"),
        ),
    ] {
        let p = TempProject::new(tag);
        write_project(&p, &src);
        assert_check_clean(&p, tag);
    }
}

/// clang hard-errors on these; utiny must keep rejecting (E-TYPE-ASSIGN).
#[test]
fn implicit_conversions_stay_rejected() {
    for (tag, src) in [
        (
            "int_literal_to_fp",
            format!("{DEFINED}int main(void) {{ void (*f)(void) = 5; (void)f; return 0; }}\n"),
        ),
        (
            "fp_implicit_to_ulong",
            format!("{DEFINED}int main(void) {{ unsigned long a = ef; (void)a; return 0; }}\n"),
        ),
        (
            "addr_of_fn_implicit_to_ulong",
            format!("{DEFINED}int main(void) {{ unsigned long a = &ef; (void)a; return 0; }}\n"),
        ),
    ] {
        let p = TempProject::new(tag);
        write_project(&p, &src);
        let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("manifest");
        let err = Session::new()
            .build(&input)
            .expect_err("implicit conversion must stay rejected");
        assert!(
            err.diagnostics.iter().any(|d| d.code == "E-TYPE-ASSIGN"),
            "{tag}: expected E-TYPE-ASSIGN, got {:?}",
            err.diagnostics.iter().map(|d| &d.code).collect::<Vec<_>>()
        );
    }
}

/// VM channel: comparison and fp->int value semantics (function index + 1
/// encoding: null -> 0, defined function -> nonzero, same function -> equal).
#[test]
fn vm_value_semantics() {
    assert_eq!(
        vm_run_main(
            "vm_fp_eq_same",
            &format!(
                "{DEFINED}int main(void) {{ void (*p)(void) = ef; void (*q)(void) = ef; return p == q ? 1 : 0; }}\n"
            )
        ),
        1,
        "same function pointers must compare equal"
    );
    assert_eq!(
        vm_run_main(
            "vm_fp_eq_distinct",
            &format!(
                "{DEFINED}int main(void) {{ void (*p)(void) = ef; void (*q)(void) = ef2; return p == q ? 1 : 0; }}\n"
            )
        ),
        0,
        "distinct function pointers must compare unequal"
    );
    assert_eq!(
        vm_run_main(
            "vm_fp_eq_zero",
            &format!("{DEFINED}int main(void) {{ void (*p)(void) = ef; return p == 0; }}\n")
        ),
        0,
        "non-null function pointer == 0 must be false (clang: returns 0)"
    );
    assert_eq!(
        vm_run_main(
            "vm_fp_ne_zero",
            &format!("{DEFINED}int main(void) {{ void (*p)(void) = ef; return p != 0; }}\n")
        ),
        1,
        "non-null function pointer != 0 must be true (clang: returns 1)"
    );
    assert_eq!(
        vm_run_main(
            "vm_fp_truthiness",
            &format!("{DEFINED}int main(void) {{ void (*p)(void) = ef; return p ? 0 : 1; }}\n")
        ),
        0,
        "non-null function pointer must be truthy (clang: 0)"
    );
    assert_eq!(
        vm_run_main(
            "vm_fp_to_int_nonzero",
            &format!(
                "{DEFINED}int main(void) {{ unsigned long a = (unsigned long)ef; return a != 0 ? 0 : 1; }}\n"
            )
        ),
        0,
        "function pointer must cast to a nonzero integer"
    );
    assert_eq!(
        vm_run_main(
            "vm_null_fp_to_int_zero",
            &format!(
                "{DEFINED}int main(void) {{ void (*n)(void) = 0; unsigned long a = (unsigned long)n; return a == 0 ? 0 : 1; }}\n"
            )
        ),
        0,
        "null function pointer must cast to integer 0"
    );
    assert_eq!(
        vm_run_main(
            "vm_addr_eq_designator",
            &format!(
                "{DEFINED}int main(void) {{ unsigned long a1 = (unsigned long)ef; unsigned long a2 = (unsigned long)&ef; return a1 == a2 ? 0 : 1; }}\n"
            )
        ),
        0,
        "(unsigned long)f and (unsigned long)&f must be the same value"
    );
}

/// An integer cast to a function-pointer type cannot materialize a named
/// function in the VM; the run must stop with a dedicated diagnostic, never
/// a panic (native channel carries the clang-parity value below).
#[test]
fn vm_int_to_fp_cast_refuses_cleanly() {
    let p = TempProject::new("vm_int_to_fp_refusal");
    write_project(
        &p,
        "typedef void (*FP)(void);\nint main(void) { FP f = (FP)5; (void)f; return 0; }\n",
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("manifest");
    let build = Session::new()
        .build(&input)
        .expect("build must accept the explicit integer->function-pointer cast");
    let err = build
        .program
        .execute_entry(RunLimitsV2::default())
        .expect_err("VM run must refuse the unnamed function address cleanly");
    assert_eq!(err.code, "E-VM-FUNC-PTR-CAST", "clean refusal diagnostic");
}

/// Native c11-emit channel value parity with `clang -std=gnu11 -O0`.
#[test]
fn native_value_parity_with_clang() {
    native_and_clang_rc(
        "native_addr_ident",
        &format!(
            "{DEFINED}int main(void) {{ unsigned long a1 = (unsigned long)ef; unsigned long a2 = (unsigned long)&ef; void (*p)(void) = &ef; unsigned long a3 = (unsigned long)p; if (a1 != a2) return 1; if (a1 != a3) return 2; return 0; }}\n"
        ),
        0,
    );
    native_and_clang_rc(
        "native_local_addr_nonzero",
        &format!(
            "{DEFINED}int main(void) {{ unsigned long a = (unsigned long)ef; return a != 0 ? 0 : 1; }}\n"
        ),
        0,
    );
    native_and_clang_rc(
        "native_null_cmp_matrix",
        &format!(
            "{DEFINED}int main(void) {{ void (*p)(void) = ef; int r = 0; r += (p == 0) ? 1 : 0; r += (p != 0) ? 2 : 0; r += (p == (void *)0) ? 4 : 0; r += (0 != p) ? 8 : 0; return r == 10 ? 0 : 1; }}\n"
        ),
        0,
    );
    native_and_clang_rc(
        "native_distinct_fns",
        &format!(
            "{DEFINED}int main(void) {{ void (*p)(void) = ef; void (*q)(void) = ef; void (*r)(void) = ef2; if (p != q) return 1; if (p == r) return 2; return 0; }}\n"
        ),
        0,
    );
    native_and_clang_rc(
        "native_int_to_fp_roundtrip",
        "typedef void (*FP)(void);\nint main(void) { FP f = (FP)7; return (unsigned long)f == 7UL ? 0 : 1; }\n",
        0,
    );
}

/// Lesson (a): an earlier real error puts the body into recovery (no IR);
/// the function-pointer forms after it must not panic nor add diagnostics.
#[test]
fn recovery_mode_no_extra_diagnostics() {
    let p = TempProject::new("recovery_extra");
    write_project(
        &p,
        &format!(
            "{DECLARED}int main(void) {{ int x = undeclared_x; unsigned long a = (unsigned long)entry_SYSCALL_64; void (*p2)(void) = &entry_SYSCALL_64; return 0; }}\n"
        ),
    );
    let (rc, stdout) = check_json(&p);
    assert_eq!(
        rc,
        Some(1),
        "the earlier real error must keep check failing"
    );
    let errors: Vec<&str> = stdout
        .lines()
        .filter(|l| l.contains("\"level\":\"error\""))
        .collect();
    assert_eq!(
        errors.len(),
        1,
        "recovery must add no second error:\n{stdout}"
    );
    assert!(
        errors.iter().any(|l| l.contains("E-C11-DECLARATION")),
        "the single error must be the earlier unknown identifier:\n{stdout}"
    );
    assert!(
        !stdout.contains("E-TYPE-ASSIGN") && !stdout.contains("panic"),
        "function-pointer forms must not add diagnostics in recovery:\n{stdout}"
    );
}

/// Lesson (b): the same forms in unreachable code (after return) must not
/// panic and must not be misreported.
#[test]
fn unreachable_code_no_misreport() {
    let p = TempProject::new("unreachable_forms");
    write_project(
        &p,
        &format!(
            "{DECLARED}int main(void) {{ return 0; unsigned long a = (unsigned long)entry_SYSCALL_64; void (*p2)(void) = &entry_SYSCALL_64; }}\n"
        ),
    );
    assert_check_clean(&p, "unreachable_forms");
}
