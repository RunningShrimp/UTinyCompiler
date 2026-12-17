//! K-12' typeof chain: `typeof(_Generic(...))`, `__typeof_unqual__` and
//! `typeof(*fn)` (function-type operand) must parse and yield the correct
//! types under `c11-native/0.5`. These are semantic equivalents of the
//! kernel wall at arch/x86/include/asm/atomic.h:23
//! (`__READ_ONCE((v)->counter)`, minimized repros F01/F02/F33); no kernel
//! paths or sources are referenced here.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-typeof-chain-{tag}-{}", std::process::id()));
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

fn project_input(p: &TempProject, profile: &str) -> ProjectInput {
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest")
}

/// Builds and runs in the VM, asserting the captured stdout (must build).
fn run_native_expect_stdout(p: &TempProject, profile: &str, src: &str, expected: &str) {
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&project_input(p, profile))
        .unwrap_or_else(|e| panic!("must build, got: {e:?}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// Builds and asserts the failure carries `code` among its diagnostics.
fn expect_error_code(p: &TempProject, profile: &str, src: &str, code: &str) {
    p.write("main.c", src);
    let report = Session::new()
        .build(&project_input(p, profile))
        .expect_err("build must fail");
    let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        codes.contains(&code),
        "expected diagnostic {code}, got {codes:?}"
    );
}

/// F01 (atomic.h:23): `typeof(_Generic(...))` over a parameter's member must
/// synthesize the member type (`int`) instead of falling back to `int` via a
/// failed lookup; the READ_ONCE shape must build and read the right value.
#[test]
fn read_once_generic_typeof_over_param_member_builds() {
    let p = TempProject::new("f01-generic-param");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
struct atomic { int counter; };
#define __unqual_scalar_typeof(x) typeof(_Generic((x), int: (int)0, default: (x)))
#define __READ_ONCE(x) (*(const volatile __unqual_scalar_typeof(x) *)&(x))
static int arch_atomic_read(struct atomic *v) { return __READ_ONCE((v)->counter); }
int main(void) {
    struct atomic a;
    a.counter = 7;
    printf("%d\n", arch_atomic_read(&a));
    return 0;
}
"#,
        "7\n",
    );
}

/// `_Generic` inside `typeof` must yield the selected arm's type: a static
/// assertion against `int` holds and a variable of that type round-trips.
#[test]
fn generic_typeof_yields_selected_arm_type() {
    let p = TempProject::new("f01-generic-type-pos");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
int gi = 3;
_Static_assert(__builtin_types_compatible_p(typeof(_Generic(gi, int: (int)0, default: gi)), int), "generic typeof must be int");
int main(void) {
    typeof(_Generic(gi, int: (int)0, default: gi)) v = gi;
    printf("%d\n", v);
    return 0;
}
"#,
        "3\n",
    );
}

/// Guard: the same `typeof(_Generic(...))` against an incompatible type must
/// fail the static assertion, so the synthesis cannot silently collapse to a
/// fallback type.
#[test]
fn generic_typeof_incompatible_static_assert_fails() {
    let p = TempProject::new("f01-generic-type-neg");
    expect_error_code(
        &p,
        "c11-native/0.5",
        r#"int gi = 3;
_Static_assert(__builtin_types_compatible_p(typeof(_Generic(gi, int: (int)0, default: gi)), char), "must not match char");
int main(void) { return 0; }
"#,
        "E-C11-STATIC-ASSERT",
    );
}

/// F02 (rwonce.h): `__typeof_unqual__(expr)` over a parameter's member — the
/// kernel READ_ONCE shape must build and read the right value.
#[test]
fn read_once_typeof_unqual_expression_builds() {
    let p = TempProject::new("f02-unqual-expr");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
struct atomic { int counter; };
#define __READ_ONCE(x) (*(const volatile __typeof_unqual__(x) *)&(x))
static int arch_atomic_read(struct atomic *v) { return __READ_ONCE((v)->counter); }
int main(void) {
    struct atomic a;
    a.counter = 5;
    printf("%d\n", arch_atomic_read(&a));
    return 0;
}
"#,
        "5\n",
    );
}

/// `__typeof_unqual__(type)` strips const/volatile so the object stays
/// writable while reading a qualified source.
#[test]
fn typeof_unqual_type_operand_strips_quals_and_stays_writable() {
    let p = TempProject::new("f02-unqual-writable");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
const volatile int cv = 3;
__typeof_unqual__(const volatile int) ok = 0;
int main(void) {
    ok = cv;
    printf("%d\n", ok);
    return 0;
}
"#,
        "3\n",
    );
}

/// Guard: the plain `typeof` twin keeps the qualifiers, so writing through it
/// must be rejected — proving the `typeof_unqual` strip is real.
#[test]
fn typeof_type_operand_keeps_quals_and_rejects_write() {
    let p = TempProject::new("f02-typeof-const");
    expect_error_code(
        &p,
        "c11-native/0.5",
        r#"typeof(const volatile int) frozen = 0;
int main(void) { frozen = 1; return 0; }
"#,
        "E-TYPE-CONST-WRITE",
    );
}

/// F33 (static_call DECLARE_STATIC_CALL): `typeof(*fp)` names the function
/// type; it must declare both an extern function-typed object and a usable
/// function pointer (this model carries function types as `FuncPtr`).
#[test]
fn typeof_of_deref_fnptr_declares_function_type() {
    let p = TempProject::new("f33-fn-type");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
static int impl(int x) { return x + 3; }
static int (*gp)(int) = impl;
extern typeof(*gp) g2;
static typeof(*gp) fp = 0;
int main(void) {
    fp = gp;
    printf("%d\n", fp(2));
    return 0;
}
"#,
        "5\n",
    );
}

/// Guard: an empty typeof operand must stay a syntax error.
#[test]
fn typeof_empty_operand_still_rejected() {
    let p = TempProject::new("neg-empty-typeof");
    expect_error_code(
        &p,
        "c11-native/0.5",
        r#"typeof() g;
int main(void) { return 0; }
"#,
        "E-C11-SYNTAX",
    );
}
