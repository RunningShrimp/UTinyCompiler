//! W5-C: `typeof` / `__typeof__` / `__typeof_unqual__` accept any expression
//! operand (GNU dialect, `c11-native/0.5`). The operand is an unevaluated
//! assignment-expression: the compiler takes its type and discards the value
//! (no evaluation, no IR). Kernel blockers: include/uapi/linux/const.h:48
//! ALIGN(sizeof(...)) (RP6 first error include/vdso/datapage.h:174),
//! container_of (include/linux/container_of.h, uncore.h:254),
//! struct_size/flex_array_size (include/linux/overflow.h, bts.c:105).
//! Expected values measured with Ubuntu clang 21.1.8 `-std=gnu11 -O0` x86_64
//! (probes 2026-12-18): k27=4096, k72b=40, k40b->unit=7, no-eval 0/0,
//! pointer/array forms 22, null-cast member 8/8, call sizes 4/8/16/8,
//! unevaluated contexts 4.
//! The VM stdio shim accepts at most one variadic printf argument per call,
//! so the expected stdout lists one value per line.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, RunOutput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-typeof-expr-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn run_cli(&self, args: &[&str]) -> std::process::Output {
        Command::new(utiny_bin())
            .current_dir(&self.0)
            .args(args)
            .output()
            .expect("spawn utiny binary")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The CLI binary (rebuilt by `cargo build --locked --workspace` before these
/// probes) backs the NDJSON position assertions; the library API backs the rest.
fn utiny_bin() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let current = std::env::current_exe().expect("locate current test executable");
        let target_profile_dir = current
            .parent()
            .and_then(|p| {
                if p.file_name().is_some_and(|n| n == "deps") {
                    p.parent()
                } else {
                    Some(p)
                }
            })
            .expect("locate target profile directory");
        let candidate = target_profile_dir.join("utiny");
        assert!(
            candidate.is_file(),
            "utiny binary missing at {}; run cargo build --locked --workspace first",
            candidate.display()
        );
        candidate
    })
}

fn manifest(p: &TempProject, profile: &str) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest")
}

fn err_manifest(p: &TempProject) {
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#,
    );
}

fn build(tag: &str, profile: &str, src: &str) -> utiny_compiler::BuildOutcome {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let session = Session::new();
    let input = manifest(&p, profile);
    session.build(&input).unwrap_or_else(|e| {
        panic!(
            "build failed for {tag}:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    })
}

fn run_stdout(tag: &str, profile: &str, src: &str) -> String {
    let outcome = build(tag, profile, src);
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program for {tag}");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    String::from_utf8(exec.stdout).expect("stdout must be utf-8")
}

fn parse_ndjson(out: &std::process::Output) -> Vec<Value> {
    let raw = if !out.stderr.is_empty() {
        String::from_utf8(out.stderr.clone()).expect("UTF-8 stderr")
    } else {
        String::from_utf8(out.stdout.clone()).expect("UTF-8 stdout")
    };
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l.trim()).expect("NDJSON line invalid"))
        .collect()
}

fn primary_span(diag: &Value) -> &Value {
    diag["spans"]
        .as_array()
        .expect("spans array")
        .iter()
        .find(|s| s["is_primary"] == true)
        .expect("missing primary span")
}

/// k27 (linux include/uapi/const.h:48): ALIGN(sizeof(...)) expands
/// `__typeof__(x)` with x = `sizeof(struct D)` — a sizeof expression operand.
/// clang -std=gnu11 -O0 x86_64: 4096 (probe 2026-12-18).
#[test]
fn k27_align_macro_sizeof_typeof_chain() {
    let src = "\
#include <stdio.h>
struct D { char buf[64]; };
#define __ALIGN_KERNEL_MASK(x, mask) (((x) + (mask)) & ~(mask))
#define __ALIGN_KERNEL(x, a) __ALIGN_KERNEL_MASK(x, (__typeof__(x))(a) - 1)
#define ALIGN(x, a) __ALIGN_KERNEL(x, a)
unsigned long f(void) { return ALIGN(sizeof(struct D), 4096UL); }
int main(void) { printf(\"%lu\\n\", f()); return 0; }
";
    assert_eq!(run_stdout("k27", "c11-native/0.5", src), "4096\n");
}

/// `typeof(call())` for int/long/struct/pointer return types: sizeof of the
/// synthesized variable type matches clang (4/8/16/8, probe 2026-12-18).
/// Guards the "treat every typeof(expr) as int" shortcut.
#[test]
fn typeof_call_result_sizes_match_clang() {
    let src = "\
#include <stdio.h>
struct P { int x; long y; };
int gi(void) { return 1; }
long gl(void) { return 1; }
struct P gp(void) { struct P p = {1, 2}; return p; }
int *gptr(void) { return 0; }
int main(void) {
    printf(\"%lu\\n\", (unsigned long)sizeof(typeof(gi())));
    printf(\"%lu\\n\", (unsigned long)sizeof(typeof(gl())));
    printf(\"%lu\\n\", (unsigned long)sizeof(typeof(gp())));
    printf(\"%lu\\n\", (unsigned long)sizeof(typeof(gptr())));
    return 0;
}
";
    assert_eq!(run_stdout("gtypes", "c11-native/0.5", src), "4\n8\n16\n8\n");
}

/// The typeof operand is never evaluated: `typeof(g()) v = 0;` leaves the
/// call counter at 0 (clang probe 2026-12-18: f()==0, g_calls==0).
#[test]
fn typeof_call_operand_is_not_evaluated() {
    let src = "\
#include <stdio.h>
int g_calls = 0;
int g(void) { g_calls++; return 42; }
long f(void) { typeof(g()) v = 0; return v; }
int main(void) {
    printf(\"%d\\n\", (int)f());
    printf(\"%d\\n\", g_calls);
    return 0;
}
";
    assert_eq!(run_stdout("noeval", "c11-native/0.5", src), "0\n0\n");
}

/// k74 pointer/array/element operand forms in one function (clang probe
/// 2026-12-18: 22): `typeof(&arr[0])`, `typeof(&arr)`, `typeof(arr[0])`.
#[test]
fn typeof_pointer_array_element_forms() {
    let src = "\
#include <stdio.h>
int arr[4];
long f(void) {
    typeof(&arr[0]) p = &arr[1];
    typeof(&arr) q = &arr;
    typeof(arr[0]) e = 7;
    *p = 9;
    arr[0] = 5;
    return (*q)[0] + e + *p + (long)(p - arr);
}
int main(void) { printf(\"%ld\\n\", f()); return 0; }
";
    assert_eq!(run_stdout("k74", "c11-native/0.5", src), "22\n");
}

/// `typeof(((struct S*)0)->m)` keeps the member's size AND alignment
/// (clang probe 2026-12-18: 8/8). Guards "evaluate to get the type" — the
/// null pointer must never be dereferenced.
#[test]
fn typeof_member_via_null_pointer_cast() {
    let src = "\
#include <stdio.h>
struct S { char a; long m; };
int main(void) {
    printf(\"%lu\\n\", (unsigned long)sizeof(typeof(((struct S*)0)->m)));
    printf(\"%lu\\n\", (unsigned long)_Alignof(typeof(((struct S*)0)->m)));
    return 0;
}
";
    assert_eq!(run_stdout("member", "c11-native/0.5", src), "8\n8\n");
}

/// k72b (hand-copied include/linux/overflow.h): the struct_size chain folds
/// through typeof operands inside `__builtin_types_compatible_p` in a
/// bit-field width constant context. clang: 40 (probe 2026-12-18).
#[test]
fn k72b_struct_size_flex_array_chain() {
    let src = "\
#include <stdio.h>
struct bb { int nr_pages; unsigned long buf[]; };
#define __is_constexpr(x) \\
\t(sizeof(int) == sizeof(*(8 ? ((void *)((long)(x) * 0l)) : (int *)8)))
#define __same_type(a, b) __builtin_types_compatible_p(typeof(a), typeof(b))
#define BUILD_BUG_ON_ZERO(e) (sizeof(struct { int:(-!!(e)); }))
#define __must_be_array(a) BUILD_BUG_ON_ZERO(__same_type((a), &(a)[0]))
#define flex_array_size(p, member, count) \\
\t__builtin_choose_expr(__is_constexpr(count), \\
\t\t(count) * sizeof(*(p)->member) + __must_be_array((p)->member), \\
\t\t(unsigned long)count * sizeof(*(p)->member))
#define struct_size(p, member, count) \\
\t__builtin_choose_expr(__is_constexpr(count), \\
\t\tsizeof(*(p)) + flex_array_size(p, member, count), \\
\t\t(unsigned long)0)
unsigned long k(void) { struct bb *bb = 0; return struct_size(bb, buf, 4); }
int main(void) { printf(\"%lu\\n\", k()); return 0; }
";
    assert_eq!(run_stdout("k72b", "c11-native/0.5", src), "40\n");
}

/// k40b verbatim (include/linux/container_of.h): statement expression with a
/// _Static_assert declaration, `typeof_member` via null-pointer cast, and
/// the void* arithmetic of the container_of subtraction. The exact kernel TU
/// must pass check (build) unchanged.
#[test]
fn k40b_container_of_kernel_exact_form_checks() {
    let src = "\
#define __same_type(a, b) __builtin_types_compatible_p(typeof(a), typeof(b))
#define static_assert(expr, ...) __static_assert(expr, ##__VA_ARGS__, #expr)
#define __static_assert(expr, msg, ...) _Static_assert(expr, msg)
#define typeof_member(T, m)	typeof(((T*)0)->m)
#define offsetof(type, member) __builtin_offsetof(type, member)
#define container_of(ptr, type, member) ({				\\
	static_assert(__same_type(*(ptr), typeof_member(type, member)) || \\
		      __same_type(*(ptr), void),			\\
		      \"pointer type mismatch in container_of()\");	\\
	(type *)((void *)(ptr) - offsetof(type, member)); })
struct device { void *driver_data; };
struct pmu { int x; };
struct intel_uncore_pmu { struct pmu pmu; int unit; };
static void *dev_get_drvdata(struct device *dev) { return dev->driver_data; }
static struct intel_uncore_pmu *dev_to_uncore_pmu(struct device *dev)
{
	return container_of(dev_get_drvdata(dev), struct intel_uncore_pmu, pmu);
}
";
    let p = TempProject::new("k40b");
    p.write("main.c", src);
    let input = manifest(&p, "c11-native/0.5");
    let res = Session::new().check(&input);
    assert!(
        res.ok,
        "k40b verbatim TU must pass check:\n{}",
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// k40b with a driver: container_of pointer arithmetic matches the clang
/// host run (probe 2026-12-18: ->unit == 7).
#[test]
fn k40b_container_of_run_matches_clang() {
    let src = "\
#include <stdio.h>
#define __same_type(a, b) __builtin_types_compatible_p(typeof(a), typeof(b))
#define static_assert(expr, ...) __static_assert(expr, ##__VA_ARGS__, #expr)
#define __static_assert(expr, msg, ...) _Static_assert(expr, msg)
#define typeof_member(T, m)	typeof(((T*)0)->m)
#define offsetof(type, member) __builtin_offsetof(type, member)
#define container_of(ptr, type, member) ({				\\
	static_assert(__same_type(*(ptr), typeof_member(type, member)) || \\
		      __same_type(*(ptr), void),			\\
		      \"pointer type mismatch in container_of()\");	\\
	(type *)((void *)(ptr) - offsetof(type, member)); })
struct device { void *driver_data; };
struct pmu { int x; };
struct intel_uncore_pmu { struct pmu pmu; int unit; };
static void *dev_get_drvdata(struct device *dev) { return dev->driver_data; }
static struct intel_uncore_pmu *dev_to_uncore_pmu(struct device *dev)
{
	return container_of(dev_get_drvdata(dev), struct intel_uncore_pmu, pmu);
}
int main(void) {
    struct intel_uncore_pmu po;
    struct device dev;
    po.pmu.x = 1; po.unit = 7;
    dev.driver_data = &po;
    printf(\"%d\\n\", dev_to_uncore_pmu(&dev)->unit);
    return 0;
}
";
    assert_eq!(run_stdout("k40b-run", "c11-native/0.5", src), "7\n");
}

/// sizeof(g()) / typeof(g()) / types_compatible_p(typeof(g()), int) inside a
/// statement expression never call g (clang probe 2026-12-18: 4).
#[test]
fn unevaluated_contexts_do_not_call_function() {
    let src = "\
#include <stdio.h>
int g_calls = 0;
int g(void) { g_calls++; return 42; }
long f(void) {
    typeof(g()) a = 0;
    unsigned long b = sizeof(g());
    _Static_assert(__builtin_types_compatible_p(typeof(g()), int), \"t\");
    return a + (long)b + g_calls * 100;
}
int main(void) { printf(\"%ld\\n\", f()); return 0; }
";
    assert_eq!(run_stdout("uneval", "c11-native/0.5", src), "4\n");
}

/// Spellings and previously-working forms must not regress: `__typeof__`,
/// `typeof(fn_name)` (function type), `__typeof_unqual__`, global member.
#[test]
fn typeof_spellings_and_function_type_form() {
    let src = "\
#include <stdio.h>
struct GS { int b; long c; };
struct GS gs;
unsigned long g2(void) { return 8; }
int gv = 3;
int main(void) {
    __typeof__(gs.b) a = 1;
    typeof(g2) fp = 0;
    __typeof_unqual__(gv) b = 2;
    printf(\"%lu\\n\", (unsigned long)sizeof(a));
    printf(\"%lu\\n\", (unsigned long)sizeof(fp));
    printf(\"%d\\n\", b);
    return 0;
}
";
    assert_eq!(run_stdout("spell", "c11-native/0.5", src), "4\n8\n2\n");
}

/// `typeof()` reports a syntax diagnostic anchored at the closing paren of
/// the empty operand (the offending token inside the operand), not at the
/// end of the line. NDJSON line/column asserted via the CLI.
#[test]
fn neg_typeof_empty_operand_points_at_close_paren() {
    let p = TempProject::new("e1");
    p.write("main.c", "long f(void) { typeof() v = 0; return 0; }\n");
    err_manifest(&p);
    let out = p.run_cli(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "json",
        "--max-errors",
        "20",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let diags = parse_ndjson(&out);
    let d = diags
        .iter()
        .find(|d| d["code"] == "E-C11-SYNTAX")
        .expect("E-C11-SYNTAX diagnostic for empty typeof operand");
    let sp = primary_span(d);
    assert_eq!(sp["line_start"], 1, "span: {sp}");
    assert_eq!(
        sp["column_start"], 23,
        "the ')' of typeof() is column 23: {sp}"
    );
    assert!(
        d["message"].as_str().unwrap().contains("typeof"),
        "message: {d}"
    );
}

/// `typeof(1 +)` (missing operand) anchors at the ')' token, not at the
/// start of the operand.
#[test]
fn neg_typeof_trailing_operator_points_at_close_paren() {
    let p = TempProject::new("e3");
    p.write("main.c", "long f(void) { typeof(1 +) v = 0; return 0; }\n");
    err_manifest(&p);
    let out = p.run_cli(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "json",
        "--max-errors",
        "20",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let diags = parse_ndjson(&out);
    let d = diags
        .iter()
        .find(|d| d["code"] == "E-C11-SYNTAX")
        .expect("E-C11-SYNTAX diagnostic for trailing operator");
    let sp = primary_span(d);
    assert_eq!(sp["line_start"], 1, "span: {sp}");
    assert_eq!(
        sp["column_start"], 26,
        "the ')' after '1 +' is column 26: {sp}"
    );
    assert!(
        d["message"].as_str().unwrap().contains("expression"),
        "message: {d}"
    );
}

/// `typeof(undeclared_name)` must not silently fall back to `int`
/// (baseline folded it to int and compiled, rc=0); it reports a declaration
/// diagnostic anchored at the identifier.
#[test]
fn neg_typeof_undeclared_identifier_reports() {
    let p = TempProject::new("e2");
    p.write(
        "main.c",
        "long f(void) { typeof(undeclared_name) v = 0; return 0; }\n",
    );
    err_manifest(&p);
    let out = p.run_cli(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "json",
        "--max-errors",
        "20",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let diags = parse_ndjson(&out);
    let d = diags
        .iter()
        .find(|d| d["code"] == "E-C11-DECLARATION")
        .expect("E-C11-DECLARATION diagnostic for undeclared typeof operand");
    let sp = primary_span(d);
    assert_eq!(sp["line_start"], 1, "span: {sp}");
    assert_eq!(
        sp["column_start"], 23,
        "the identifier starts at column 23: {sp}"
    );
    assert!(
        d["message"].as_str().unwrap().contains("undeclared_name"),
        "message: {d}"
    );
}

/// ISO `c11/0.3` keeps rejecting `typeof(expr)`: typeof is not a keyword
/// there and must stay rejected (strict-profile regression lock).
#[test]
fn iso_c11_profile_keeps_rejecting_typeof_expression() {
    let p = TempProject::new("iso");
    p.write(
        "main.c",
        "int g(void); long f(void) { typeof(g()) v = 0; return v; }\n",
    );
    let input = manifest(&p, "c11/0.3");
    match Session::new().build(&input) {
        Ok(_) => panic!("ISO c11/0.3 must keep rejecting typeof(expr)"),
        Err(e) => assert!(!e.diagnostics.is_empty(), "expected a diagnostic"),
    }
}
