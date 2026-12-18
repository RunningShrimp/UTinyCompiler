//! W5-J: `__builtin_strlen(<string literal>)` folds to the character count
//! (no terminating NUL) inside the shared constant folder's contexts
//! (`c11-native/0.5`): file-scope `_Static_assert`, array lengths, enum
//! values, bit-field widths, static initializers, and the function-body
//! expression channel when the argument is a (concatenated) string literal.
//! The byte count comes from the same decode result as W5-H's
//! `sizeof(<string literal>)` (sizeof = N+1, strlen = N, C11 6.4.5p4 for
//! adjacent-literal concatenation).
//! Kernel blocker (2026-12-18 read-only excerpt): MODULE_INFO at
//! include/linux/moduleparam.h:29-35 —
//! `static_assert(sizeof(info) - 1 == __builtin_strlen(info), ...)` — the
//! MODULE_LICENSE / MODULE_DESCRIPTION / MODULE_PARM_DESC chain; rapl.o's
//! first error after W5-H was `E-TYPE-ARRAY-LENGTH expected integer
//! constant, found __builtin_strlen` (probe b1.c) and the body channel said
//! `E-C11-DECLARATION function __builtin_strlen is not declared at this
//! point` (probe b3.c).
//! Scope: a runtime call with a non-literal argument stays rejected in
//! constant contexts like clang ("not an integer constant expression"); the
//! body runtime call is NOT implemented on this card (see spec UNKNOWN).
//! Strict TDD (R2): every positive case below failed on baseline utiny
//! @c4210a7. Reference values pinned against `clang -std=gnu11 -O0` host
//! runs (2026-12-18, Ubuntu clang).
//!
//! TEST-C-BUILTIN-STRLEN-01 — b1 verbatim: `_Static_assert` (catches N+1).
//! TEST-C-BUILTIN-STRLEN-02 — the verbatim kernel MODULE_INFO macro with its
//!   helper macros, called as `MODULE_INFO(license, "GPL")` and
//!   `MODULE_INFO(parm, "x:" "desc")`.
//! TEST-C-BUILTIN-STRLEN-03 — adjacent-literal concatenation
//!   (`"" "block."` -> 6) and the empty literal (-> 0).
//! TEST-C-BUILTIN-STRLEN-04 — file-scope array length (run: 5).
//! TEST-C-BUILTIN-STRLEN-05 — body channel `return __builtin_strlen(...)`
//!   (run: 5; catches top-level-only support).
//! TEST-C-BUILTIN-STRLEN-06 — body channel `if (__builtin_strlen(...) == 3)`
//!   (run: 7).
//! TEST-C-BUILTIN-STRLEN-07 — negative: a variable argument must stay
//!   rejected like clang, never folded.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-w5j-strlen-{tag}-{}", std::process::id()));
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

fn build(p: &TempProject, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#;
    p.write("project.json", manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn run_expect_stdout(p: &TempProject, src: &str, expected: &str) {
    let outcome = build(p, src).unwrap_or_else(|e| panic!("TU must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// TEST-C-BUILTIN-STRLEN-01: b1 verbatim — a wrong fold to N+1 (the sizeof
/// value) makes this static assertion fail like clang's does.
#[test]
fn static_assert_strlen_folds() {
    let j1 = r#"_Static_assert(__builtin_strlen("abc") == 3, "j1");
int main(void) { return 0; }
"#;
    build(&TempProject::new("j1"), j1).unwrap_or_else(|e| panic!("j1 must build: {e}"));
}

/// TEST-C-BUILTIN-STRLEN-02: the kernel `MODULE_INFO` macro (verbatim) with
/// its helpers supplied the way include/linux/moduleparam.h and
/// include/linux/compiler_attributes.h define them (`__UNIQUE_ID` keyed on
/// `__LINE__` instead of `__COUNTER__` for uniqueness). Both calls must
/// build: the `static_assert(sizeof(info) - 1 == __builtin_strlen(info), ...)
/// ` arm is the rapl.o blocker.
#[test]
fn kernel_module_info_shapes_fold() {
    let kmod = r##"#define MODULE
#define static_assert _Static_assert
#ifdef MODULE
#define __MODULE_INFO_PREFIX
#else
#define __MODULE_INFO_PREFIX KBUILD_MODNAME "."
#endif
#define __stringify_1(x) #x
#define __stringify(x) __stringify_1(x)
#define __used __attribute__((__used__))
#define __section(section) __attribute__((__section__(section)))
#define __aligned(x) __attribute__((__aligned__(x)))
#define __UNIQUE_ID_0(var, line) __UNIQUE_ID_##var##line
#define __UNIQUE_ID_1(var, line) __UNIQUE_ID_0(var, line)
#define __UNIQUE_ID(var) __UNIQUE_ID_1(var, __LINE__)
#define MODULE_INFO(tag, info) static_assert(sizeof(info) - 1 == __builtin_strlen(info), "MODULE_INFO(" #tag ", ...) contains embedded NUL byte"); static const char __UNIQUE_ID(modinfo)[] __used __section(".modinfo") __aligned(1) = __MODULE_INFO_PREFIX __stringify(tag) "=" info
MODULE_INFO(license, "GPL");
MODULE_INFO(parm, "x:" "desc");
int main(void) { return 0; }
"##;
    build(&TempProject::new("kmod"), kmod)
        .unwrap_or_else(|e| panic!("kernel MODULE_INFO shape must build: {e}"));
}

/// TEST-C-BUILTIN-STRLEN-03: adjacent literals concatenate before folding
/// (C11 6.4.5p4) and the empty literal has length 0 — clang -O0 host run:
/// 6 and 0 (2026-12-18).
#[test]
fn concatenation_and_empty_fold() {
    let j3 = r#"_Static_assert(__builtin_strlen("" "block.") == 6, "j3a");
_Static_assert(__builtin_strlen("") == 0, "j3b");
int main(void) { return 0; }
"#;
    build(&TempProject::new("j3"), j3).unwrap_or_else(|e| panic!("j3 must build: {e}"));
}

/// TEST-C-BUILTIN-STRLEN-04: the file-scope array length folds to 5, so
/// `sizeof(a)/sizeof(a[0])` is 5 (clang -O0 host run, 2026-12-18).
#[test]
fn array_length_matches_clang_run() {
    let p = TempProject::new("arr");
    let src = r#"#include <stdio.h>
int a[__builtin_strlen("hello")];
int main(void) { printf("%d\n", (int)(sizeof(a) / sizeof(a[0]))); return 0; }
"#;
    run_expect_stdout(&p, src, "5\n");
}

/// TEST-C-BUILTIN-STRLEN-05: the body expression channel folds the literal
/// call too — `return __builtin_strlen("hello");` is 5 (clang -O0 host run).
/// A top-level-only implementation cannot pass this.
#[test]
fn body_return_strlen_matches_clang_run() {
    let p = TempProject::new("body-ret");
    let src = r#"#include <stdio.h>
int f(void) { return __builtin_strlen("hello"); }
int main(void) { printf("%d\n", f()); return 0; }
"#;
    run_expect_stdout(&p, src, "5\n");
}

/// TEST-C-BUILTIN-STRLEN-06: the body condition channel —
/// `if (__builtin_strlen("abc") == 3) return 7;` runs to 7 (clang -O0).
#[test]
fn body_condition_strlen_matches_clang_run() {
    let p = TempProject::new("body-if");
    let src = r#"#include <stdio.h>
int g(void) { if (__builtin_strlen("abc") == 3) return 7; return 0; }
int main(void) { printf("%d\n", g()); return 0; }
"#;
    run_expect_stdout(&p, src, "7\n");
}

/// TEST-C-BUILTIN-STRLEN-07: a variable argument must stay rejected like
/// clang (not an integer constant expression, rc=1), reusing the existing
/// `expected integer constant, found __builtin_strlen` diagnostic — folding
/// it would be wrong.
#[test]
fn non_literal_argument_stays_rejected() {
    let p = TempProject::new("neg-var");
    let src = "int name;\n\
               _Static_assert(__builtin_strlen(name) == 3, \"j7\");\n\
               int main(void) { return 0; }\n";
    let err = build(&p, src).expect_err("non-literal argument must be rejected like clang");
    assert!(
        err.contains("expected integer constant") && err.contains("__builtin_strlen"),
        "expected the expected-integer-constant diagnostic, got: {err}"
    );
}
