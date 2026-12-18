//! K-14 red/green suite: block-scope `extern` declarations (C11 6.7.1p5,
//! 6.2.2p4-5). Baseline rejects every block-scope `extern` declaration with
//! `E-C11-SYNTAX: expected expression` because the statement dispatcher does
//! not recognize `extern` as a declaration-specifier start. Strict TDD: all
//! cases here must FAIL on the baseline (except where noted as regression
//! guards) and PASS after the fix.
//!
//! Semantics mirror the file scope (C11 6.2.2p5): a block `extern` function
//! the TU does not define is an external symbol reference — the VM build
//! rejects it with `E-LINK-UNRESOLVED-SYMBOL` and the native track emits an
//! undefined `nm` symbol — never a synthesized zero-return stub.
//!
//! Test IDs: K14-EXT-01..K14-EXT-21.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use common::native_testkit::run_cli;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-k14-extern-{tag}-{}", std::process::id()));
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

fn manifest() -> String {
    "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}"
        .to_owned()
}

fn build_outcome(p: &TempProject, src: &str) -> BuildOutcome {
    p.write("main.c", src);
    p.write("project.json", &manifest());
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    match Session::new().build(&input) {
        Ok(outcome) => outcome,
        Err(report) => {
            let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
            panic!("K14 build must succeed, got diagnostics: {codes:?}");
        }
    }
}

fn build_error_codes(p: &TempProject, src: &str) -> Vec<String> {
    p.write("main.c", src);
    p.write("project.json", &manifest());
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let report = Session::new()
        .build(&input)
        .expect_err("K14: this source must be rejected");
    report.diagnostics.iter().map(|d| d.code.clone()).collect()
}

fn must_contain(codes: &[String], want: &str) {
    assert!(
        codes.iter().any(|c| c == want),
        "K14: diagnostics must contain {want}, got {codes:?}"
    );
    // A syntax error means the block-scope declaration was never parsed;
    // every semantic rejection asserted here must be declaration-level.
    assert!(
        !codes.iter().any(|c| c == "E-C11-SYNTAX"),
        "K14: unexpected syntax-level diagnostic, got {codes:?}"
    );
}

fn vm_stdout(outcome: &BuildOutcome) -> String {
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("K14: expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("K14: VM must run");
    String::from_utf8(exec.stdout).expect("K14: stdout must be utf-8")
}

// K14-EXT-01 (probe f1): extern function declaration inside a nested block.
#[test]
fn extern_fn_decl_in_nested_block() {
    let p = TempProject::new("f1");
    build_outcome(
        &p,
        "int h(int x) { { extern void gf(void); } return x; }\nint main(void) { return 0; }",
    );
}

// K14-EXT-02 (probe f2): extern function declaration at function-body scope.
#[test]
fn extern_fn_decl_at_body_scope() {
    let p = TempProject::new("f2");
    build_outcome(
        &p,
        "int h(int x) { extern void gf(void); return x; }\nint main(void) { return 0; }",
    );
}

// K14-EXT-03 (probe f4): extern object declaration inside a nested block.
#[test]
fn extern_var_decl_in_block() {
    let p = TempProject::new("f4");
    build_outcome(
        &p,
        "int h(int x) { { extern int gx; } return x; }\nint main(void) { return 0; }",
    );
}

// K14-EXT-04 (probe f6): extern function declaration followed by a call. The
// TU does not define `gf`, so — exactly like a file-scope prototype — the
// build must fail at link stage with the same code, not a syntax error.
#[test]
fn extern_fn_decl_then_call_in_block() {
    let p = TempProject::new("f6");
    let codes = build_error_codes(
        &p,
        "int h(int x) { { extern void gf(void); if (0) gf(); } return x; }\nint main(void) { return 0; }",
    );
    must_contain(&codes, "E-LINK-UNRESOLVED-SYMBOL");
}

// K14-EXT-05 (probe f8): block extern re-declares a visible file prototype.
#[test]
fn extern_fn_redeclares_file_scope_prototype() {
    let p = TempProject::new("f8");
    build_outcome(
        &p,
        "void gf(void); int h(int x) { { extern void gf(void); } return x; }\nint main(void) { return 0; }",
    );
}

// K14-EXT-06 (probe f10): trailing GNU attribute after the declarator; the
// undefined call rejects at link stage like the file-scope prototype does.
#[test]
fn extern_fn_with_trailing_gnu_attribute() {
    let p = TempProject::new("f10");
    let codes = build_error_codes(
        &p,
        r#"int h(int x) { { extern void gf(void) __attribute__((__error__("x"))); if (0) gf(); } return x; }
int main(void) { return 0; }"#,
    );
    must_contain(&codes, "E-LINK-UNRESOLVED-SYMBOL");
}

// K14-EXT-07 (probe f12): extern declaration and call inside an if branch;
// link-stage rejection matches the file-scope prototype behavior.
#[test]
fn extern_fn_call_in_if_branch() {
    let p = TempProject::new("f12");
    let codes = build_error_codes(
        &p,
        "int h(int x) { if (x) { extern void gf(void); gf(); } return x; }\nint main(void) { return 0; }",
    );
    must_contain(&codes, "E-LINK-UNRESOLVED-SYMBOL");
}

// K14-EXT-08 (probe f13): extern declaration with a function typedef type.
#[test]
fn extern_fn_decl_via_function_typedef() {
    let p = TempProject::new("f13");
    build_outcome(
        &p,
        "typedef void gf_t(void); int h(int x) { { extern gf_t gf; } return x; }\nint main(void) { return 0; }",
    );
}

// K14-EXT-09 (probe e1): the kernel BUILD_BUG_ON macro chain end to end. The
// expanded `__noreturn extern void ...` declaration parses; its (dead) call
// to the TU-undefined symbol rejects at link stage exactly like in C.
#[test]
fn kernel_build_bug_on_macro_chain() {
    let p = TempProject::new("e1");
    let codes = build_error_codes(
        &p,
        r#"#define __compiletime_error(message) __attribute__((__error__(message)))
#define __noreturn __attribute__((__noreturn__))
#define __compiletime_assert(condition, msg, prefix, suffix) \
	do { \
		__noreturn extern void prefix ## suffix(void) \
			__compiletime_error(msg); \
		if (!(condition)) \
			prefix ## suffix(); \
	} while (0)
#define _compiletime_assert(condition, msg, prefix, suffix) \
	__compiletime_assert(condition, msg, prefix, suffix)
#define compiletime_assert(condition, msg) \
	_compiletime_assert(condition, msg, __compiletime_assert_, __COUNTER__)
#define BUILD_BUG_ON_MSG(cond, msg) compiletime_assert(!(cond), msg)
#define BUILD_BUG_ON(condition) \
	BUILD_BUG_ON_MSG(condition, "BUILD_BUG_ON failed: " #condition)
int g(int a, int b, int c);
#define __raw_try_cmpxchg(ptr, pold, new, size, lock) ({ int r = 0; r; })
#define __try_cmpxchg_local(ptr, pold, new, size) __raw_try_cmpxchg((ptr), (pold), (new), (size), "")
#define arch_try_cmpxchg_local(ptr, pold, new) __try_cmpxchg_local((ptr), (pold), (new), sizeof(*(ptr)))
#define arch_try_cmpxchg64_local(ptr, po, n) ({ BUILD_BUG_ON(sizeof(*(ptr)) != 8); arch_try_cmpxchg_local((ptr), (po), (n)); })
int h(long *ptr, long *po, long n) { return arch_try_cmpxchg64_local(ptr, po, n); }
int main(void) { return 0; }
"#,
    );
    must_contain(&codes, "E-LINK-UNRESOLVED-SYMBOL");
}

// K14-EXT-10 (probe e12): extern declaration inside a do/while body; the
// undefined call rejects at link stage like the file-scope prototype does.
#[test]
fn extern_fn_decl_in_do_while() {
    let p = TempProject::new("e12");
    let codes = build_error_codes(
        &p,
        "int gv(void); int h(int x) { do { extern void gf(void); if (0) gf(); } while (0); return x; }\nint main(void) { return 0; }",
    );
    must_contain(&codes, "E-LINK-UNRESOLVED-SYMBOL");
}

// K14-EXT-11: scope assertion — the block declaration must NOT leak; the
// call outside the block stays undeclared. Baseline fails with E-C11-SYNTAX.
#[test]
fn block_extern_fn_visible_only_in_block() {
    let p = TempProject::new("scope");
    let codes = build_error_codes(
        &p,
        "int h(int x) { { extern void gf(void); } gf(); return x; }",
    );
    must_contain(&codes, "E-C11-DECLARATION");
}

// K14-EXT-12: conflicting object types must be rejected, not silently merged.
#[test]
fn block_extern_var_conflicting_types_rejected() {
    let p = TempProject::new("conflict-var");
    let codes = build_error_codes(&p, "int gx; int h(int x) { { extern char gx; } return x; }");
    must_contain(&codes, "E-C11-DECLARATION");
}

// K14-EXT-13: conflicting function signatures must be rejected.
#[test]
fn block_extern_fn_conflicting_signature_rejected() {
    let p = TempProject::new("conflict-fn");
    let codes = build_error_codes(
        &p,
        "int gf(int a); int h(int x) { { extern void gf(void); } return x; }\nint main(void) { return 0; }",
    );
    must_contain(&codes, "E-C11-DECLARATION");
}

// K14-EXT-14 (probe f3): plain block function declaration must parse and must
// no longer register a dead local (baseline emits W-UNUSED-LOCAL for `gf`).
#[test]
fn plain_block_fn_decl_does_not_warn_unused() {
    let p = TempProject::new("f3");
    let outcome = build_outcome(
        &p,
        "int h(int x) { { void gf(void); } return x; }\nint main(void) { return 0; }",
    );
    let offending: Vec<&Diagnostic> = outcome
        .warnings
        .iter()
        .filter(|d| d.code == "W-UNUSED-LOCAL")
        .collect();
    assert!(
        offending.is_empty(),
        "K14: a block function declaration is not an unused variable"
    );
}

// K14-EXT-15: semantic assertion — the block `extern` object must BE the
// file-scope object, not a fresh local: the write through the block alias
// must be observed by the file-scope read, and unrelated globals stay put.
#[test]
fn extern_var_alias_writes_file_scope_object() {
    let p = TempProject::new("semantics");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
int gx;
int gy = 7;
int bump(void) { { extern int gx; gx = 41; } return gx + 1; }
int main(void) { printf("%d\n", bump()); printf("%d\n", gy); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "42\n7\n");
}

// K14-EXT-16: a block-only extern function with no TU definition follows the
// file-scope path: the VM build rejects the unresolved import with the same
// code a file-scope prototype produces — it must NOT silently return zero.
#[test]
fn block_only_extern_fn_call_is_unresolved_symbol() {
    let p = TempProject::new("unresolved");
    let codes = build_error_codes(
        &p,
        r#"#include <stdio.h>
int main(void) { { extern int gf(void); int v = gf(); printf("%d\n", v); } return 0; }
"#,
    );
    must_contain(&codes, "E-LINK-UNRESOLVED-SYMBOL");
}

// K14-EXT-17: with a real TU definition (placed after the block), the block
// extern declaration must resolve to that definition and the program runs.
#[test]
fn extern_fn_with_tu_definition_calls_the_definition() {
    let p = TempProject::new("defined");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
int main(void) { { extern int gf(int); printf("%d\n", gf(1)); } return 0; }
int gf(int v) { return v + 8; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "9\n");
}

// K14-EXT-18/19: on the native track a block `extern` function the TU
// neither defines nor imports is an external symbol reference resolved by
// the linker (C11 6.2.2p5). No synthesized placeholder may appear as a
// defined symbol — that would silently miscompile every call into a stub.
fn native_obj_block_extern_is_undefined_symbol(backend: &str, tag: &str) {
    let p = TempProject::new(tag);
    p.write(
        "main.c",
        "int block_caller(int n) { extern int foo(void); return foo() + n; }\n\
         int main(void) { return block_caller(2) == 2 ? 0 : 1; }\n",
    );
    p.write("project.json", &manifest());
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            backend,
            "--emit",
            "obj",
            "--out",
            "app.o",
        ],
    );
    assert!(
        out.status.success(),
        "K14: native --emit obj ({backend}) must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let listed = Command::new("nm")
        .arg(p.0.join("app.o"))
        .output()
        .expect("K14: spawn nm");
    assert!(
        listed.status.success(),
        "K14: nm must read the object: {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let syms = String::from_utf8_lossy(&listed.stdout);
    fn name_of(line: &str) -> Option<&str> {
        let mut parts = line.split_whitespace();
        parts.next_back().map(|s| s.strip_prefix('_').unwrap_or(s))
    }
    assert!(
        syms.lines()
            .any(|l| name_of(l) == Some("foo") && l.split_whitespace().any(|t| t == "U")),
        "K14: the object must reference block extern `foo` as an undefined symbol:\n{syms}"
    );
    assert!(
        !syms.contains("__utiny_block_extern_stub_"),
        "K14: no synthesized stub symbol may appear in a native object:\n{syms}"
    );
}

// K14-EXT-18: llvm-ir backend (verified-IR route).
#[test]
fn native_obj_block_extern_undefined_llvm_ir() {
    native_obj_block_extern_is_undefined_symbol("llvm-ir", "n-llvm");
}

// K14-EXT-19: c11-emit backend (SSA-LIR route).
#[test]
fn native_obj_block_extern_undefined_c11_emit() {
    native_obj_block_extern_is_undefined_symbol("c11-emit", "n-c11");
}

// K14-EXT-20: llvm-ir backend — a block-only `extern int gvar;` must produce
// the exact same object symbol as the equivalent file-scope `extern`
// declaration. Measured baseline: the single-module pipeline materializes one
// program-level zero-filled cell keyed by the declared name for BOTH forms
// (`B utiny.g.gvar`), so the two symbol tables must match byte for byte and
// no separate storage may appear for the block declaration.
fn native_obj_cli(p: &TempProject, backend: &str) -> std::process::Output {
    run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            backend,
            "--emit",
            "obj",
            "--out",
            "app.o",
        ],
    )
}

fn native_obj_gvar_symbols(backend: &str, tag: &str, decl: &str, use_body: &str) -> Vec<String> {
    let p = TempProject::new(tag);
    p.write(
        "main.c",
        &format!("{decl}int user(int n) {{ {use_body} }}\nint main(void) {{ return user(0); }}\n"),
    );
    p.write("project.json", &manifest());
    let out = native_obj_cli(&p, backend);
    assert!(
        out.status.success(),
        "K14: native --emit obj ({backend}, {tag}) must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let listed = Command::new("nm")
        .arg(p.0.join("app.o"))
        .output()
        .expect("K14: spawn nm");
    assert!(
        listed.status.success(),
        "K14: nm must read the object: {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter(|l| {
            l.split_whitespace()
                .last()
                .map(|s| s.strip_prefix('_').unwrap_or(s).ends_with("gvar"))
                .unwrap_or(false)
        })
        .map(|l| l.to_owned())
        .collect()
}

#[test]
fn native_obj_block_extern_var_matches_file_scope_llvm_ir() {
    let block = native_obj_gvar_symbols(
        "llvm-ir",
        "nv-llvm-blk",
        "",
        "extern int gvar; return gvar + n;",
    );
    let file = native_obj_gvar_symbols(
        "llvm-ir",
        "nv-llvm-file",
        "extern int gvar;\n",
        "return gvar + n;",
    );
    assert_eq!(
        block.len(),
        1,
        "K14: block extern gvar must appear exactly once: {block:?}"
    );
    assert_eq!(
        file.len(),
        1,
        "K14: file-scope extern gvar must appear exactly once: {file:?}"
    );
    assert_eq!(
        block, file,
        "K14: the block extern object must match the file-scope object symbol exactly"
    );
}

// K14-EXT-21: c11-emit backend — a block-only extern object still lowers to
// a working object. The pre-existing K-14 baseline limitation for mutable
// FILE-SCOPE globals (E-LIR-UNSUPPORTED-INST) was lifted by the N-01d cell
// model (33fa7ad+d2e2795): a file-scope `extern int gvar;` with no
// definition is an interface declaration (C11 6.9.2) that lowers
// successfully and stays an undefined symbol (U); the U semantics are locked
// by native_n01d_lir_types::test_n01d_04 (c11-emit route).
#[test]
fn native_obj_block_extern_var_c11_emit_baseline_boundary() {
    let p = TempProject::new("nv-c11-blk");
    p.write(
        "main.c",
        "int user(int n) { extern int gvar; return gvar + n; }\nint main(void) { return user(0); }\n",
    );
    p.write("project.json", &manifest());
    let out = native_obj_cli(&p, "c11-emit");
    assert!(
        out.status.success(),
        "K14: block extern var must lower on c11-emit: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let f = TempProject::new("nv-c11-file");
    f.write(
        "main.c",
        "extern int gvar;\nint user(int n) { return gvar + n; }\nint main(void) { return user(0); }\n",
    );
    f.write("project.json", &manifest());
    let out = native_obj_cli(&f, "c11-emit");
    assert!(
        out.status.success(),
        "N01d: file-scope extern-only globals must lower on c11-emit: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
