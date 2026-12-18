//! W5-P: definite-assignment analysis must treat `break`/`continue` as path
//! terminators (SPEC-STD-001 AC-STD-NATIVE-24).
//!
//! - TEST-C-DEFASSIGN-01: linux memparse shape (`else break;` chain) accepts.
//! - TEST-C-DEFASSIGN-02: nested `if` with `break` accepts.
//! - TEST-C-DEFASSIGN-03: `continue` isomorph accepts.
//! - TEST-C-DEFASSIGN-04: partial branch init still reports (regression).
//! - TEST-C-DEFASSIGN-05: plain uninitialized read still reports (regression).
//! - TEST-C-DEFASSIGN-06: unassigned-before-break path reaching a read after
//!   the loop still reports ("may be uninitialized" semantics preserved).
//!
//! clang oracle (Ubuntu clang 21.1.8, `-std=gnu11 -O0`, 2026-12-18): the
//! three accept cases compile with rc=0; the three reject cases are strict
//! `SPEC-CHECK-001` rules (clang at most warns, rc=0).

use std::fs;
use std::path::{Path, PathBuf};
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-w5p-defassign-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write fixture");
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_single_file(tag: &str, src: &str) -> utiny_compiler::CheckOutcome {
    let _ = Session::new();
    let p = TempProject::new(tag);
    p.write("main.c", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"]}"#,
    );
    let inp = ProjectInput::from_manifest_file(p.path().join("project.json")).expect("manifest");
    Session::new().check(&inp)
}

fn uninit_read_count(out: &utiny_compiler::CheckOutcome) -> usize {
    out.diagnostics
        .iter()
        .filter(|d| d.code == "E-CHECK-UNINIT-READ")
        .count()
}

/// TEST-C-DEFASSIGN-01: every path reaching the `val >= base` test has
/// assigned `val`; the unassigned paths all left via `break`.
#[test]
fn test_defassign_01_memparse_break_chain_accepts() {
    let res = check_single_file(
        "01",
        r#"int parse(const char *s, int base) {
	int res = 0;
	while (1) {
		unsigned int c = *s;
		unsigned int lc = c | 0x20;
		unsigned int val;
		if ('0' <= c && c <= '9')
			val = c - '0';
		else if ('a' <= lc && lc <= 'f')
			val = lc - 'a' + 10;
		else
			break;
		if (val >= (unsigned int)base)
			break;
		res = res * base + val;
		s++;
	}
	return res;
}
int main(void) { return parse("7", 10); }
"#,
    );
    assert!(
        res.ok,
        "memparse shape must accept, got: {:#?}",
        res.diagnostics
    );
    assert_eq!(
        uninit_read_count(&res),
        0,
        "no E-CHECK-UNINIT-READ expected: {:#?}",
        res.diagnostics
    );
}

/// TEST-C-DEFASSIGN-02: two-level nested `if` where the inner then and the
/// outer else both end in `break`; `x` is assigned on every fall-through path.
#[test]
fn test_defassign_02_nested_break_accepts() {
    let res = check_single_file(
        "02",
        r#"int f(int a, int b) {
	int r = 0;
	unsigned x;
	while (1) {
		if (a) {
			if (b)
				break;
			x = 5;
		} else
			break;
		if (x > 3u)
			break;
		r = (int)x;
		break;
	}
	return r;
}
int main(void) { return f(1, 0); }
"#,
    );
    assert!(
        res.ok,
        "nested break shape must accept, got: {:#?}",
        res.diagnostics
    );
    assert_eq!(
        uninit_read_count(&res),
        0,
        "no E-CHECK-UNINIT-READ expected: {:#?}",
        res.diagnostics
    );
}

/// TEST-C-DEFASSIGN-03: `continue` isomorph — the unassigned path leaves via
/// `continue`, every path reaching the use has assigned `v`.
/// A wrong implementation that keeps `continue` non-terminating would merge
/// the pre-`v = 1` unassigned state into the use and false-positive here.
#[test]
fn test_defassign_03_continue_isomorph_accepts() {
    let res = check_single_file(
        "03",
        r#"int f(int c) {
	int res = 0;
	int d = 0;
	while (d < 10) {
		unsigned v;
		if (c)
			continue;
		v = 1;
		res = res + (int)v;
		d = d + 1;
	}
	return res;
}
int main(void) { return f(0); }
"#,
    );
    assert!(
        res.ok,
        "continue isomorph must accept, got: {:#?}",
        res.diagnostics
    );
    assert_eq!(
        uninit_read_count(&res),
        0,
        "no E-CHECK-UNINIT-READ expected: {:#?}",
        res.diagnostics
    );
}

/// TEST-C-DEFASSIGN-04 (negative): branch assigns on one path only — must
/// still report. Guards against "check disabled everywhere" fixes.
#[test]
fn test_defassign_04_partial_branch_still_reports() {
    let res = check_single_file(
        "04",
        r#"int f(int c) { unsigned v; if (c) v = 1; return (int)v; }
int main(void) { return f(1); }
"#,
    );
    assert!(
        !res.ok,
        "partial branch init must be rejected: {:#?}",
        res.diagnostics
    );
    assert!(
        uninit_read_count(&res) > 0,
        "expected E-CHECK-UNINIT-READ: {:#?}",
        res.diagnostics
    );
}

/// TEST-C-DEFASSIGN-05 (negative): plain uninitialized read — must still
/// report. Guards against "check disabled everywhere" fixes.
#[test]
fn test_defassign_05_plain_uninit_still_reports() {
    let res = check_single_file(
        "05",
        r#"int f(void) { unsigned v; return (int)v; }
int main(void) { return f(); }
"#,
    );
    assert!(
        !res.ok,
        "plain uninitialized read must be rejected: {:#?}",
        res.diagnostics
    );
    assert!(
        uninit_read_count(&res) > 0,
        "expected E-CHECK-UNINIT-READ: {:#?}",
        res.diagnostics
    );
}

/// TEST-C-DEFASSIGN-06 (negative): `break` taken before any assignment is a
/// real path to the post-loop read — the "may be uninitialized" semantics
/// must still report here. Guards against fixes that treat every `break` as
/// proof of initialization or that drop loop-exit merges entirely.
#[test]
fn test_defassign_06_break_then_read_after_loop_still_reports() {
    let res = check_single_file(
        "06",
        r#"int f(int c) { unsigned v; while (1) { if (c) break; v = 1; } return (int)v; }
int main(void) { return f(1); }
"#,
    );
    assert!(
        !res.ok,
        "break path leaving v unassigned must still be rejected: {:#?}",
        res.diagnostics
    );
    assert!(
        uninit_read_count(&res) > 0,
        "expected E-CHECK-UNINIT-READ: {:#?}",
        res.diagnostics
    );
}
