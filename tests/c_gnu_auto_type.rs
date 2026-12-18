//! GNU `__auto_type` block-scope deduction (SPEC-STD-001
//! AC-STD-NATIVE-14): the kernel replaces `auto` with `__auto_type`
//! (include/linux/compiler_types.h:30) and uses it in minmax.h:92/132, so
//! the `c11-native/0.5` profile must deduce the declarator type from the
//! initializer exactly like `clang -std=gnu11` (measured 2026-12-18,
//! Ubuntu clang 21.1.8): the type is the *decayed* initializer type with
//! top-level qualifiers dropped, every declarator deduces independently,
//! and every declarator requires an initializer.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

fn utiny_bin() -> PathBuf {
    if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
        return PathBuf::from(p);
    }
    let exe = std::env::current_exe().expect("current_exe");
    let profile_dir = exe
        .parent()
        .and_then(Path::parent)
        .expect("target profile dir");
    profile_dir.join("utiny")
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    std::process::Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn err_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-gnu-auto-{tag}-{}", std::process::id()));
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
    let manifest = "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}";
    p.write("project.json", manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

/// Builds the project, runs it in the VM and asserts the captured stdout.
fn run_expect_stdout(p: &TempProject, src: &str, expected: &str) {
    let outcome = build(p, src).expect("must build");
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

fn assert_rejected(p: &TempProject, src: &str, code: &str, message_part: &str) {
    let err = match build(p, src) {
        Err(msg) => msg,
        Ok(_) => panic!("the program must be rejected"),
    };
    assert!(
        err.contains(code),
        "expected {code} in the diagnostic, got: {err}"
    );
    assert!(
        err.contains(message_part),
        "expected `{message_part}` in the diagnostic, got: {err}"
    );
    assert!(
        err.contains("\"main.c\""),
        "diagnostic must point into the TU file, got: {err}"
    );
    assert!(
        !err.contains("panicked at"),
        "the frontend must not panic, got: {err}"
    );
}

/// W5-E checklist 1 — the k26 snippet verbatim: statement-expression
/// deduction (`clang -std=gnu11 -O0` host result: f(3,5)=3, f(7,2)=2).
#[test]
fn k26_stmt_expr_min_deduction() {
    let p = TempProject::new("k26");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
int f(int x, int y) {
	int r = ({ __auto_type ux = (x); __auto_type uy = (y); ux < uy ? ux : uy; });
	return r;
}
int main(void) {
	printf("%d\n", f(3,5));
	printf("%d\n", f(7,2));
	return 0;
}
"#,
        "3\n2\n",
    );
}

/// W5-E checklist 2 — the minmax.h:92 (two variables) and :132 (three
/// variables) macro shapes behind the compiler_types.h:30
/// `# define auto __auto_type` mapping; side-effecting arguments must be
/// evaluated exactly once. Host result: min(5,3)=3, max(5L,3L)=5,
/// clamp(7,1,5)=5, one evaluation.
#[test]
fn kernel_minmax_shapes_evaluate_once() {
    let p = TempProject::new("minmax");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
#define auto __auto_type
#define MIN(x, y)	({ auto ux = (x); auto uy = (y); ux < uy ? ux : uy; })
#define MAX(x, y)	({ auto ux = (x); auto uy = (y); ux > uy ? ux : uy; })
#define CLAMP(x, lo, hi) ({ auto __x = (x); auto __lo = (lo); auto __hi = (hi); __x < __lo ? __lo : (__x > __hi ? __hi : __x); })
int g_calls = 0;
int pick_x(void) { g_calls++; return 7; }
int main(void) {
	int m = MIN(5, 3);
	long mx = MAX(5L, 3L);
	int cl = CLAMP(pick_x(), 1, 5);
	printf("%d\n", m);
	printf("%ld\n", mx);
	printf("%d\n", cl);
	printf("%d\n", g_calls);
	return 0;
}
"#,
        "3\n5\n5\n1\n",
    );
}

/// W5-E checklist 3 — deduction follows the initializer expression:
/// `1+2L` is long (sizeof 8), `'x'` is int (sizeof 4), `&g` is a pointer
/// (sizeof 8, dereference reads the object), `1u` stays unsigned
/// (`(u - 2) > 0` holds), and a deduced value from a const object stays
/// assignable (top-level const dropped). Host result: 8, 4, 8, 1, 9, 7, 2.
#[test]
fn deduced_types_follow_initializer() {
    let p = TempProject::new("deduce");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
int g = 9;
int main(void) {
	__auto_type a = 1 + 2L;
	__auto_type c = 'x';
	__auto_type u = 1u;
	__auto_type p = &g;
	const int k = 7;
	__auto_type m = k;
	m = 2;
	printf("%d\n", (int)sizeof(a));
	printf("%d\n", (int)sizeof(c));
	printf("%d\n", (int)sizeof(p));
	printf("%d\n", (u - 2) > 0);
	printf("%d\n", *p);
	printf("%d\n", m + k);
	return 0;
}
"#,
        "8\n4\n8\n1\n9\n9\n",
    );
}

/// W5-E checklist 3 (float) — `1.5f` deduces float and keeps 4-byte
/// width (VM float arithmetic is out of scope; the width is a constant
/// assertion like the checklist allows). Host result: 4.
#[test]
fn deduced_float_keeps_f32_width() {
    let p = TempProject::new("float");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
int main(void) {
	__auto_type d = 1.5f;
	printf("%d\n", (int)sizeof(d));
	return 0;
}
"#,
        "4\n",
    );
}

/// W5-E checklist 4 — scoping: per-iteration re-initialization, nested
/// shadowing of an outer same-name variable, two differently-typed
/// deduced locals coexisting in one block, and statement-expression
/// locals staying invisible outside. Host result: 30, 133, 12, 5.
#[test]
fn scoping_reinit_shadow_coexist_stmt_expr() {
    let p = TempProject::new("scope");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
int main(void) {
	int out = 0;
	for (int i = 0; i < 3; i++) {
		__auto_type v = i * 10;
		out += v;
	}
	printf("%d\n", out);
	int w = 1;
	{
		__auto_type a = 1;
		__auto_type b = 2.5f;
		__auto_type w = 99;
		out += a + (int)b + w;
	}
	out += w;
	printf("%d\n", out);
	int t = 5;
	int r = ({ __auto_type t2 = t + 1; t2 * 2; });
	printf("%d\n", r);
	printf("%d\n", t);
	return 0;
}
"#,
        "30\n133\n12\n5\n",
    );
}

/// W5-E checklist 5 — `__auto_type x = f();` evaluates the initializer
/// exactly once. Host result: 42, 1.
#[test]
fn initializer_evaluated_exactly_once() {
    let p = TempProject::new("once");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
int g_calls = 0;
int mk(void) { g_calls++; return 42; }
int main(void) {
	__auto_type x = mk();
	printf("%d\n", x);
	printf("%d\n", g_calls);
	return 0;
}
"#,
        "42\n1\n",
    );
}

/// clang gnu11 accepts multiple deduced declarators (each deduces from
/// its own initializer: `a` is int, `b` is float) and file-scope
/// deduction (measured 2026-12-18, err_two_decl/err_file_scope rc=0) —
/// utiny must accept them with the same semantics. Host result: 3, 4, 7.
#[test]
fn multiple_declarators_and_file_scope_deduction() {
    let p = TempProject::new("multi");
    run_expect_stdout(
        &p,
        r#"#include <stdio.h>
__auto_type g_deduced = 7L;
int main(void) {
	__auto_type a = 1, b = 2.5f;
	printf("%d\n", a + 2);
	printf("%d\n", (int)sizeof(b));
	printf("%ld\n", g_deduced);
	return 0;
}
"#,
        "3\n4\n7\n",
    );
}

/// W5-E checklist 7 — clang: `declaration of variable 'n' with deduced
/// type '__auto_type' requires an initializer` (rc=1, measured). The
/// diagnostic must point at the declarator.
#[test]
fn rejects_deduced_local_without_initializer() {
    let p = TempProject::new("no-init");
    assert_rejected(
        &p,
        r#"int main(void) { __auto_type n; return 0; }
"#,
        "E-C11-DECLARATION",
        "requires an initializer",
    );
}

/// W5-E checklist 7 — clang: `cannot combine with previous 'int'
/// declaration specifier` (rc=1, measured); likewise `__auto_type` in
/// return or parameter position: `'__auto_type' not allowed in function
/// return type` / `... in function prototype` (both rc=1, measured).
#[test]
fn rejects_specifier_combination_and_prototype_positions() {
    let p = TempProject::new("combine");
    assert_rejected(
        &p,
        "int main(void) { int __auto_type x = 1; return x; }\n",
        "E-C11-SYNTAX",
        "'__auto_type' cannot be combined",
    );
    let p2 = TempProject::new("ret");
    assert_rejected(
        &p2,
        "__auto_type f(void) { return 1; }\nint main(void) { return f() - 1; }\n",
        "E-C11-SYNTAX",
        "'__auto_type' cannot be combined",
    );
    let p3 = TempProject::new("param");
    assert_rejected(
        &p3,
        "int f(__auto_type x) { return (int)x; }\nint main(void) { return f(1); }\n",
        "E-C11-SYNTAX",
        "'__auto_type' cannot be combined",
    );
}

/// KNOWN DIFFERENCE (2026-12-18), pending user decision: clang gnu11
/// accepts `static __auto_type s = 1;` (measured rc=0), but this repo's
/// confirmed decision 27 (docs/archive/instance-ledger-2026-12.md,
/// section 43) hard-rejects initialized *mutable* static locals because
/// the per-call replay of the initializer silently resets mutations —
/// exactly the hazard a deduced `static __auto_type` initializer would
/// hit. utiny keeps the decision-27 gate; this test pins the rejection
/// until a user rules otherwise.
#[test]
fn static_auto_type_rejection_is_pinned_pending_decision() {
    let p = TempProject::new("static");
    assert_rejected(
        &p,
        "int main(void) { static __auto_type s = 1; return s; }\n",
        "E-C11-SYNTAX",
        "'__auto_type' cannot be combined",
    );
}

/// W5-E checklist 6 — the object channel: a TU whose bodies use
/// `__auto_type` lowers through `--backend c11-emit` and renders the
/// *deduced* types (no `__auto_type` leaks into the emitted C). The
/// emitted C compiled cleanly under host `clang -std=gnu11
/// -fsyntax-only` when this task ran (clang 21.1.8, see the task
/// report); the CI assertion stays toolchain-independent.
#[test]
fn c11_emit_channel_renders_deduced_types() {
    let p = TempProject::new("emit");
    p.write(
        "tu.c",
        r#"int f(int x, int y) {
	int r = ({ __auto_type ux = (x); __auto_type uy = (y); ux < uy ? ux : uy; });
	return r;
}
__auto_type g_deduced = 7;
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#,
    );
    let obj = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--out",
            "tu.o",
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
        ],
    );
    assert!(
        obj.status.success(),
        "entry-less --backend c11-emit --emit obj must succeed: {}",
        err_of(&obj)
    );
    let bytes = fs::read(p.0.join("tu.o")).expect("read tu.o");
    assert_eq!(&bytes[0..4], b"\x7fELF", "ELF object magic");
    let text_out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--out",
            "tu_gen.c",
            "--backend",
            "c11-emit",
            "--emit",
            "c11",
        ],
    );
    assert!(
        text_out.status.success(),
        "entry-less --backend c11-emit --emit c11 must succeed: {}",
        err_of(&text_out)
    );
    let text = fs::read_to_string(p.0.join("tu_gen.c")).expect("read emitted C");
    assert!(
        text.contains("int32_t g_deduced = 7;"),
        "deduced type must be rendered as its target type (c11-emit renders int as int32_t), got:\n{text}"
    );
    assert!(
        !text.contains("__auto_type"),
        "emitted C must not contain __auto_type:\n{text}"
    );
}
