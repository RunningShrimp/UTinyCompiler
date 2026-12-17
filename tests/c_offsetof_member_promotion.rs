//! K-07 / TEST-C-OFFSETOF-01..06: `__builtin_offsetof` inside constant
//! expressions (`_Static_assert`, file scope) must resolve members through
//! C11 anonymous struct/union promotion (C11 6.7.2.1p13-16) and nested
//! member paths, with the diagnostic span pointing at the real trigger
//! token instead of byte 0 of the expanded translation unit.
//!
//! Kernel evidence (58 TUs, L1 reprobe #2): the first failure is
//! `offsetof(struct folio, flags)` expanded by `FOLIO_MATCH(flags, flags)`
//! at include/linux/mm_types.h:514, where `flags` sits inside an
//! anonymous union > anonymous struct of `struct folio` (mm_types.h:404).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-c-offsetof-member-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&full, contents).expect("write file");
        full
    }

    fn check(&self) -> utiny_driver::CheckOutcome {
        let input =
            ProjectInput::from_manifest_file(self.0.join("project.json")).expect("manifest");
        Session::new().check(&input)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// c11-native/0.5 manifest with no includes: the expanded TU buffer is the
/// source file itself, so span byte offsets map 1:1 to source lines.
fn manifest_native(files: &[&str], forced: &[&str]) -> String {
    let files = files
        .iter()
        .map(|f| format!("\"{f}\""))
        .collect::<Vec<_>>()
        .join(",");
    let forced = forced
        .iter()
        .map(|f| format!("\"{f}\""))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":[{files}],"include_dirs":[],"defines":{{}},"forced_includes":[{forced}],"stdlib":false}}"#
    )
}

fn line_of(source: &str, byte: usize) -> usize {
    source[..byte.min(source.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1
}

/// TEST-C-OFFSETOF-01: member of a plain anonymous union promotes to the
/// enclosing struct (C11 6.7.2.1p15). gcc: A.u2 == 8, B.f2 == 0.
#[test]
fn test_c_offsetof_member_01_anon_union_member() {
    let p = TempProject::new("01");
    let src = r#"struct A { int x; union { int u1; long u2; }; };
struct B { union { int f1; long f2; }; int y; };
_Static_assert(__builtin_offsetof(struct A, u2) == 8, "anon union member");
_Static_assert(__builtin_offsetof(struct B, f2) == 0, "anon union at start");
int main(void) { return 0; }
"#;
    p.write("main.c", src);
    p.write("project.json", &manifest_native(&["main.c"], &[]));
    let out = p.check();
    assert!(
        out.ok,
        "TEST-C-OFFSETOF-01: anonymous union member must promote: {:?}",
        out.diagnostics
            .iter()
            .map(|d| (&d.code, &d.message))
            .collect::<Vec<_>>()
    );
}

/// TEST-C-OFFSETOF-02: anonymous struct members and double nesting
/// (anonymous struct inside anonymous union), the exact shapes of
/// `struct folio` / `struct page` in include/linux/mm_types.h.
/// gcc: P.c == 16, F.g2 == 8, R.r2 == 24.
#[test]
fn test_c_offsetof_member_02_anon_struct_and_double_nesting() {
    let p = TempProject::new("02");
    let src = r#"struct P { int a; struct { int b; long c; }; };
struct F { union { struct { int g1; long g2; }; struct { char pad[16]; }; }; int z; };
struct R { int a; union { int r1; struct { char p[12]; long r2; }; }; };
_Static_assert(__builtin_offsetof(struct P, c) == 16, "anon struct member");
_Static_assert(__builtin_offsetof(struct F, g2) == 8, "anon struct in anon union");
_Static_assert(__builtin_offsetof(struct R, r2) == 24, "deep anon chain");
int main(void) { return 0; }
"#;
    p.write("main.c", src);
    p.write("project.json", &manifest_native(&["main.c"], &[]));
    let out = p.check();
    assert!(
        out.ok,
        "TEST-C-OFFSETOF-02: anonymous struct members must promote: {:?}",
        out.diagnostics
            .iter()
            .map(|d| (&d.code, &d.message))
            .collect::<Vec<_>>()
    );
}

/// TEST-C-OFFSETOF-03: nested member path `a.b` (C11 7.19 member-designator).
/// gcc: N.q.q2 == 8. Before the fix this crashed into
/// "requires a struct or union type" because the walk never advanced the
/// base type past `q`.
#[test]
fn test_c_offsetof_member_03_nested_member_path() {
    let p = TempProject::new("03");
    let src = r#"struct N { int a; struct Q { int q1; int q2; } q; };
_Static_assert(__builtin_offsetof(struct N, q.q2) == 8, "nested path");
_Static_assert(__builtin_offsetof(struct N, q.q1) == 4, "nested path first step");
int main(void) { return 0; }
"#;
    p.write("main.c", src);
    p.write("project.json", &manifest_native(&["main.c"], &[]));
    let out = p.check();
    assert!(
        out.ok,
        "TEST-C-OFFSETOF-03: nested member path must resolve: {:?}",
        out.diagnostics
            .iter()
            .map(|d| (&d.code, &d.message))
            .collect::<Vec<_>>()
    );
}

/// TEST-C-OFFSETOF-04: the flexible-array-member case from 95dd1bf
/// (offsetof(struct setup_data, data) == 16) must keep working in constant
/// expressions, and must coexist with anonymous members in the same struct.
#[test]
fn test_c_offsetof_member_04_flex_array_coexists() {
    let p = TempProject::new("04");
    let src = r#"struct setup_data { unsigned long long next; unsigned int type; unsigned int len; unsigned char data[]; };
struct mixed { union { int m1; long m2; }; unsigned long tail; unsigned char blob[]; };
_Static_assert(__builtin_offsetof(struct setup_data, data) == 16, "FAM offset");
_Static_assert(__builtin_offsetof(struct mixed, blob) == 16, "FAM after anon union");
int main(void) { return 0; }
"#;
    p.write("main.c", src);
    p.write("project.json", &manifest_native(&["main.c"], &[]));
    let out = p.check();
    assert!(
        out.ok,
        "TEST-C-OFFSETOF-04: flexible array member must fold in const context: {:?}",
        out.diagnostics
            .iter()
            .map(|d| (&d.code, &d.message))
            .collect::<Vec<_>>()
    );
}

/// TEST-C-OFFSETOF-05: plain member and array-subscript member designators
/// keep their pre-existing semantics; the `[idx]` stride is the element
/// size (sizeof), not the alignment. gcc: T.y == 4, T.arr[1].b == 16.
#[test]
fn test_c_offsetof_member_05_plain_and_subscript() {
    let p = TempProject::new("05");
    let src = r#"struct S { int x; int y; };
struct T { char c; struct U { int a; int b; } arr[2]; };
_Static_assert(__builtin_offsetof(struct S, y) == 4, "plain member");
_Static_assert(__builtin_offsetof(struct T, arr[1].b) == 16, "subscript stride is sizeof");
int main(void) { return 0; }
"#;
    p.write("main.c", src);
    p.write("project.json", &manifest_native(&["main.c"], &[]));
    let out = p.check();
    assert!(
        out.ok,
        "TEST-C-OFFSETOF-05: plain/subscript designators must keep folding: {:?}",
        out.diagnostics
            .iter()
            .map(|d| (&d.code, &d.message))
            .collect::<Vec<_>>()
    );
}

/// TEST-C-OFFSETOF-06: when the member genuinely does not exist the
/// diagnostic stays E-TYPE-STRUCT-FIELD but its primary span must point at
/// the real `offsetof` trigger (the member token), not at byte 0 of the
/// expanded TU. With a forced include, that used to render as the first
/// line of the forced header (compiler-version.h:1:1 in the kernel L1 run).
#[test]
fn test_c_offsetof_member_06_missing_member_span_points_at_trigger() {
    let p = TempProject::new("06");
    let header = "#pragma once\n/* fake forced header line 2 */\n/* line 3 */\n";
    let src = "struct S { int x; };\n\nint main(void) {\n    _Static_assert(__builtin_offsetof(struct S, nosuch) == 0, \"x\");\n    return 0;\n}\n";
    p.write("fake_header.h", header);
    p.write("main.c", src);
    p.write(
        "project.json",
        &manifest_native(&["main.c"], &["fake_header.h"]),
    );
    let out = p.check();
    let diag = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-TYPE-STRUCT-FIELD")
        .expect("E-TYPE-STRUCT-FIELD must still fire for a missing member");
    assert!(
        diag.message
            .contains("struct has no member for __builtin_offsetof"),
        "message contract must be kept: {}",
        diag.message
    );
    let primary = diag.primary.as_ref().expect("primary span");
    assert_eq!(
        primary.file, "main.c",
        "span must point at the TU file that triggered offsetof, got {primary:?}"
    );
    let line = line_of(src, primary.start);
    assert_eq!(
        line, 4,
        "span must point at the offsetof trigger line, got line {line} span {primary:?}"
    );
    assert!(
        primary.start > 0,
        "span must not fall back to byte 0 of the expanded TU"
    );
}
