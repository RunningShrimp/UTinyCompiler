//! W4-E: `__builtin_offsetof(TYPE, member-designator)` with dotted member
//! paths and constant array subscripts in every context (C11 7.19):
//! function bodies (parse-time fold feeding the LIR lowering of `check` and
//! `build`), and constant contexts (`_Static_assert`, array lengths, case
//! labels, global initializers). Expected values are clang 21.1.8
//! `-std=gnu11` x86_64 compile-and-run measurements (2026-12-18,
//! fix/w4e/logs/clang_values*.txt). Negative diagnostics follow clang
//! (rc=1); out-of-bounds and negative subscripts are accepted by clang
//! 21.1.8 (rc=0), so parity is asserted by value instead.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, RunOutput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-offsetof-path-{tag}-{}-{}",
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
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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

/// Builds and executes `main`, returning the process exit value.
fn run_main(tag: &str, profile: &str, code: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", code);
    let session = Session::new();
    let input = manifest(&p, profile);
    let build = session.build(&input).unwrap_or_else(|e| {
        panic!(
            "build failed for {tag}:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let out = build
        .program
        .execute_entry(RunLimitsV2::default())
        .unwrap_or_else(|d| {
            panic!(
                "run failed for {tag}: [{}] {}: {}",
                d.code, d.stage, d.message
            )
        });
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

/// Builds and executes `main`, returning the VM stdout.
fn run_stdout(tag: &str, profile: &str, code: &str) -> String {
    let p = TempProject::new(tag);
    p.write("main.c", code);
    let session = Session::new();
    let input = manifest(&p, profile);
    let outcome = session.build(&input).unwrap_or_else(|e| {
        panic!(
            "build failed for {tag}:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program for {tag}");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    String::from_utf8(exec.stdout).expect("stdout must be utf-8")
}

/// Asserts the source fails to compile (clang rc=1 cases) and returns the
/// diagnostic codes.
fn build_err_codes(tag: &str, profile: &str, code: &str) -> Vec<String> {
    let p = TempProject::new(tag);
    p.write("main.c", code);
    let session = Session::new();
    let input = manifest(&p, profile);
    match session.build(&input) {
        Ok(_) => panic!("{tag} must fail to compile (clang rc=1 reference)"),
        Err(e) => e.diagnostics.iter().map(|d| d.code.to_string()).collect(),
    }
}

fn assert_has_code(codes: &[String], want: &str) {
    assert!(
        codes.iter().any(|c| c == want),
        "expected diagnostic {want}, got {codes:?}"
    );
}

/// clang 2026-12-18: offsetof(struct outer, in.b) == 8.
#[test]
fn body_two_level_path_matches_clang() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct inner1 { char a; int b; };
struct outer { int pad; struct inner1 in; };
int main(void) {
    printf("%d\n", (int)offsetof(struct outer, in.b));
    return 0;
}
"#;
    assert_eq!(run_stdout("two-level", "c11-native/0.5", src), "8\n");
}

/// clang 2026-12-18: nest.mid.d == 4, nest.mid.e == 8.
#[test]
fn body_three_level_path_matches_clang() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct deep { int pad; struct { struct { int d; char e; } mid; } nest; };
int main(void) {
    printf("%d\n", (int)offsetof(struct deep, nest.mid.d));
    printf("%d\n", (int)offsetof(struct deep, nest.mid.e));
    return 0;
}
"#;
    assert_eq!(run_stdout("three-level", "c11-native/0.5", src), "4\n8\n");
}

/// clang 2026-12-18: promoted anonymous struct member c2 == 8; anonymous
/// union members u2 == 4, tail == 16.
#[test]
fn body_anonymous_struct_union_path_matches_clang() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct AS { int pad; struct { char c1; int c2; }; long tail; };
struct AU { int pad; union { int u1; char u2[8]; }; long tail; };
int main(void) {
    printf("%d\n", (int)offsetof(struct AS, c2));
    printf("%d\n", (int)offsetof(struct AU, u2));
    printf("%d\n", (int)offsetof(struct AU, tail));
    return 0;
}
"#;
    assert_eq!(run_stdout("anon", "c11-native/0.5", src), "8\n4\n16\n");
}

/// clang 2026-12-18: arr[2].b == 24, grid[2][1] == 9, rows[1].y == 32.
#[test]
fn body_array_subscript_path_matches_clang() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct inner1 { char a; int b; };
struct inner2 { short x; long y; };
struct AR { int pad; struct inner1 arr[4]; int tail; };
struct GR { char grid[3][4]; };
struct TR { int pad; struct inner2 rows[2]; };
int main(void) {
    printf("%d\n", (int)offsetof(struct AR, arr[2].b));
    printf("%d\n", (int)offsetof(struct GR, grid[2][1]));
    printf("%d\n", (int)offsetof(struct TR, rows[1].y));
    return 0;
}
"#;
    assert_eq!(run_stdout("arr-sub", "c11-native/0.5", src), "24\n9\n32\n");
}

/// clang 2026-12-18: offsetof(struct FLX, data[3]) == 32 (flexible array
/// member designator with constant subscript is accepted).
#[test]
fn body_flexible_array_member_subscript_matches_clang() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct FLX { int pad; long data[]; };
int main(void) {
    printf("%d\n", (int)offsetof(struct FLX, data[3]));
    return 0;
}
"#;
    assert_eq!(run_stdout("flex-sub", "c11-native/0.5", src), "32\n");
}

/// Constant contexts: _Static_assert, array length (typedef and object
/// declaration), global initializer and case label all fold the same path.
#[test]
fn constant_contexts_fold_path_offsets() {
    let src = r#"
#include <stddef.h>
struct inner1 { char a; int b; };
struct inner2 { short x; long y; };
struct AR { int pad; struct inner1 arr[4]; int tail; };
struct TR { int pad; struct inner2 rows[2]; };
_Static_assert(offsetof(struct AR, arr[2].b) == 24UL, "two-level with subscript");
_Static_assert(offsetof(struct TR, rows[1].y) == 32UL, "struct element member");
typedef char buf_t[offsetof(struct AR, arr[2].b)];
_Static_assert(sizeof(buf_t) == 24UL, "array length from offsetof path");
char gbuf[offsetof(struct AR, arr[2].b)];
size_t g_off = offsetof(struct AR, arr[2].b);
int main(void) {
    if (g_off != 24UL) return 1;
    gbuf[23] = 7;
    if (gbuf[23] != 7) return 2;
    long sel = 32;
    switch (sel) {
    case offsetof(struct TR, rows[1].y):
        return 0;
    }
    return 3;
}
"#;
    assert_eq!(run_main("const-ctx", "c11-native/0.5", src), 0);
}

/// The offset is usable inside statement bodies: `for` accumulation and a
/// `case` label returning the folded constant.
#[test]
fn body_offset_in_for_and_switch() {
    let src = r#"
#include <stddef.h>
struct inner1 { char a; int b; };
struct AR { int pad; struct inner1 arr[4]; int tail; };
int compute(void) {
    int acc = 0;
    for (int i = 0; i < 3; i++) { acc += 1; }
    switch (acc) {
    case 3:
        return (int)offsetof(struct AR, arr[2].b);
    default:
        return -1;
    }
}
int main(void) { return compute() == 24 ? 0 : 1; }
"#;
    assert_eq!(run_main("for-switch", "c11-native/0.5", src), 0);
}

/// clang 21.1.8 accepts out-of-bounds and negative subscripts in offsetof
/// (rc=0) and folds them with plain offset arithmetic: arr[9].b == 80,
/// arr[9] == 76, arr[4].b == 40, arr[-1].b == 0 (2026-12-18 run).
#[test]
fn body_odd_subscript_indices_match_clang() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct inner1 { char a; int b; };
struct AR { int pad; struct inner1 arr[4]; int tail; };
int main(void) {
    printf("%d\n", (int)offsetof(struct AR, arr[9].b));
    printf("%d\n", (int)offsetof(struct AR, arr[9]));
    printf("%d\n", (int)offsetof(struct AR, arr[4].b));
    printf("%d\n", (int)offsetof(struct AR, arr[-1].b));
    return 0;
}
"#;
    assert_eq!(
        run_stdout("odd-idx", "c11-native/0.5", src),
        "80\n76\n40\n0\n"
    );
}

/// Single-member form must keep working in bodies (both profiles).
#[test]
fn single_member_body_no_regression() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct inner1 { char a; int b; };
struct outer { int pad; struct inner1 in; };
int main(void) {
    printf("%d\n", (int)offsetof(struct outer, in));
    return 0;
}
"#;
    assert_eq!(run_stdout("single-native", "c11-native/0.5", src), "4\n");
    let iso = r#"
#include <stddef.h>
struct inner1 { char a; int b; };
struct outer { int pad; struct inner1 in; };
int main(void) { return (int)offsetof(struct outer, in) == 4 ? 0 : 1; }
"#;
    assert_eq!(run_main("single-iso", "c11/0.3", iso), 0);
}

/// Missing member inside a path: clang 21.1.8 rc=1 "no member named 'nope'
/// in 'inner1'"; utiny folds the existing prefix then rejects the segment.
#[test]
fn neg_missing_member_in_body_path() {
    let src = r#"
#include <stddef.h>
struct inner1 { char a; int b; };
struct outer { int pad; struct inner1 in; };
int f(void) { return (int)offsetof(struct outer, in.nope); }
"#;
    let codes = build_err_codes("neg-missing-path", "c11-native/0.5", src);
    assert_has_code(&codes, "E-TYPE-STRUCT-FIELD");
}

/// Missing member in a constant context keeps the shared fold contract.
#[test]
fn neg_missing_member_const_context() {
    let src = r#"
#include <stddef.h>
struct inner1 { char a; int b; };
struct outer { int pad; struct inner1 in; };
_Static_assert(offsetof(struct outer, nope) == 0UL, "missing member");
"#;
    let codes = build_err_codes("neg-missing-const", "c11-native/0.5", src);
    assert_has_code(&codes, "E-TYPE-STRUCT-FIELD");
}

/// Bit-field member stays rejected in bodies (clang rc=1 "cannot compute
/// offset of bit-field").
#[test]
fn neg_bitfield_member_body() {
    let src = r#"
#include <stddef.h>
struct BF { int pad; int bf : 3; int rest : 29; };
int f(void) { return (int)offsetof(struct BF, bf); }
"#;
    let codes = build_err_codes("neg-bitfield-body", "c11-native/0.5", src);
    assert_has_code(&codes, "E-TYPE-UNKNOWN-FIELD");
}

/// A path stepping through a bit-field member is rejected (clang rc=1).
#[test]
fn neg_bitfield_member_in_path() {
    let src = r#"
#include <stddef.h>
struct BF { int pad; int bf : 3; int rest : 29; };
int f(void) { return (int)offsetof(struct BF, bf.x); }
"#;
    let codes = build_err_codes("neg-bitfield-path", "c11-native/0.5", src);
    assert_has_code(&codes, "E-TYPE-STRUCT-FIELD");
}

/// Subscript on a non-array designator: clang 21.1.8 rc=1 "offsetof
/// requires array type, 'int' invalid"; utiny must not silently fold a
/// wrong value.
#[test]
fn neg_subscript_on_scalar_body() {
    let src = r#"
#include <stddef.h>
struct inner1 { char a; int b; };
struct outer { int pad; struct inner1 in; };
int f(void) { return (int)offsetof(struct outer, pad[1]); }
"#;
    let codes = build_err_codes("neg-sub-scalar-body", "c11-native/0.5", src);
    assert_has_code(&codes, "E-TYPE-STRUCT-FIELD");
}

/// Same rejection in a constant context: before the fix this silently folded
/// pad[1] to 4 and the (bogus) assert below would pass.
#[test]
fn neg_subscript_on_scalar_const() {
    let src = r#"
#include <stddef.h>
struct inner1 { char a; int b; };
struct outer { int pad; struct inner1 in; };
_Static_assert(offsetof(struct outer, pad[1]) == 4UL, "scalar subscript");
"#;
    let codes = build_err_codes("neg-sub-scalar-const", "c11-native/0.5", src);
    assert_has_code(&codes, "E-TYPE-STRUCT-FIELD");
}
