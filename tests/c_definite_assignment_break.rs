//! W5-P: definite-assignment analysis must treat `break`/`continue` as path
//! terminators (SPEC-STD-001 AC-STD-NATIVE-24).
//! W5-P2: the loop-exit merge must only fold in the sequential fall-through
//! state when that exit is actually reachable (loop condition not a
//! compile-time constant true); otherwise the exit state comes from the
//! `break` snapshots alone.
//!
//! - TEST-C-DEFASSIGN-01: linux memparse shape (`else break;` chain) accepts.
//! - TEST-C-DEFASSIGN-02: nested `if` with `break` accepts.
//! - TEST-C-DEFASSIGN-03: `continue` isomorph accepts.
//! - TEST-C-DEFASSIGN-04: partial branch init still reports (regression).
//! - TEST-C-DEFASSIGN-05: plain uninitialized read still reports (regression).
//! - TEST-C-DEFASSIGN-06: unassigned-before-break path reaching a read after
//!   the loop still reports ("may be uninitialized" semantics preserved).
//! - TEST-C-DEFASSIGN-07: `while (1)` whose only exit is a `break` taken
//!   after `v` was assigned accepts (wp19 shape, W5-P2).
//! - TEST-C-DEFASSIGN-08: same shape with `for (;;)` accepts.
//! - TEST-C-DEFASSIGN-09: same shape with `do { ... } while (1);` accepts.
//! - TEST-C-DEFASSIGN-10: second `break` taken before any assignment — a
//!   read after the loop still reports (regression).
//! - TEST-C-DEFASSIGN-11: non-constant condition keeps `break` snapshots in
//!   the exit merge — unassigned-before-`break` still reports (regression).
//! - TEST-C-DEFASSIGN-12: `do { v = 1; } while (0)` — the sequential exit is
//!   the only exit and stays in the merge.
//!
//! clang oracle (Ubuntu clang, `-std=gnu11 -O0 -Wall`, 2026-12-19): cases
//! 07/08/09/12 compile warning-free and run rc=1; cases 10/11 at most warn
//! (strict `SPEC-CHECK-001` rules keep rejecting them).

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

/// TEST-C-DEFASSIGN-07 (W5-P2, wp19 shape): `while (1)` — the only path
/// reaching the post-loop read is the `break`, and `v` is assigned before it.
/// A wrong implementation that merges the unreachable sequential fall-through
/// state (where `v` is `MaybeInit` because the `if` has no `else`)
/// false-positives here (2026-12-19 misreport).
#[test]
fn test_defassign_07_while1_break_only_exit_accepts() {
    let res = check_single_file(
        "07",
        r#"int f(int c) { unsigned v; while (1) { if (c) { v = 1; break; } c = 1; } return (int)v; }
int main(void) { return f(0); }
"#,
    );
    assert!(
        res.ok,
        "while (1) break-only-exit shape must accept, got: {:#?}",
        res.diagnostics
    );
    assert_eq!(
        uninit_read_count(&res),
        0,
        "no E-CHECK-UNINIT-READ expected: {:#?}",
        res.diagnostics
    );
}

/// TEST-C-DEFASSIGN-08 (W5-P2): `for (;;)` — the condition is absent, so the
/// sequential exit does not exist and the exit state must come from the
/// `break` snapshot alone.
#[test]
fn test_defassign_08_forever_break_only_exit_accepts() {
    let res = check_single_file(
        "08",
        r#"int f(int c) { unsigned v; for (;;) { if (c) { v = 1; break; } c = 1; } return (int)v; }
int main(void) { return f(0); }
"#,
    );
    assert!(
        res.ok,
        "for (;;) break-only-exit shape must accept, got: {:#?}",
        res.diagnostics
    );
    assert_eq!(
        uninit_read_count(&res),
        0,
        "no E-CHECK-UNINIT-READ expected: {:#?}",
        res.diagnostics
    );
}

/// TEST-C-DEFASSIGN-09 (W5-P2): `do { ... } while (1);` — same wp19 shape;
/// the trailing constant-true condition removes the sequential exit, so the
/// post-loop read is fed by the `break` snapshot only.
#[test]
fn test_defassign_09_do_while1_break_only_exit_accepts() {
    let res = check_single_file(
        "09",
        r#"int f(int c) { unsigned v; do { if (c) { v = 1; break; } c = 1; } while (1); return (int)v; }
int main(void) { return f(0); }
"#,
    );
    assert!(
        res.ok,
        "do-while (1) break-only-exit shape must accept, got: {:#?}",
        res.diagnostics
    );
    assert_eq!(
        uninit_read_count(&res),
        0,
        "no E-CHECK-UNINIT-READ expected: {:#?}",
        res.diagnostics
    );
}

/// TEST-C-DEFASSIGN-10 (negative, W5-P2): two `break`s — the first leaves `v`
/// assigned, the second leaves it unassigned, so even a break-only exit merge
/// must yield `MaybeInit` and report. Guards against fixes that drop exit
/// merges entirely or treat the presence of any `break` as proof of
/// initialization.
#[test]
fn test_defassign_10_forever_two_breaks_still_reports() {
    let res = check_single_file(
        "10",
        r#"int f(int c) { unsigned v; for (;;) { if (c) { v = 1; break; } break; } return (int)v; }
int main(void) { return f(2); }
"#,
    );
    assert!(
        !res.ok,
        "unassigned second break path must still be rejected: {:#?}",
        res.diagnostics
    );
    assert!(
        uninit_read_count(&res) > 0,
        "expected E-CHECK-UNINIT-READ: {:#?}",
        res.diagnostics
    );
}

/// TEST-C-DEFASSIGN-11 (negative, W5-P2): non-constant loop condition — the
/// sequential exit is reachable, so it stays in the exit merge, and the
/// `break` snapshot with `v` unassigned still forces a report. Guards against
/// fixes that drop the sequential fall-through state for every loop instead
/// of only for constant-true conditions.
#[test]
fn test_defassign_11_non_const_cond_break_uninit_still_reports() {
    let res = check_single_file(
        "11",
        r#"int f(int c) { unsigned v; while (c) { if (c == 5) break; v = 1; } return (int)v; }
int main(void) { return f(5); }
"#,
    );
    assert!(
        !res.ok,
        "break snapshot with v unassigned must still be rejected: {:#?}",
        res.diagnostics
    );
    assert!(
        uninit_read_count(&res) > 0,
        "expected E-CHECK-UNINIT-READ: {:#?}",
        res.diagnostics
    );
}

/// TEST-C-DEFASSIGN-12 (W5-P2): `do { v = 1; } while (0);` — the body runs at
/// least once, no `break` exists, and the only exit is the sequential one;
/// the exit state must come from the fall-through. A wrong fix that drops the
/// fall-through state for every loop (not only constant-true conditions) has
/// no snapshot to merge here and would wrongly reject.
#[test]
fn test_defassign_12_do_while0_fallthrough_exit_accepts() {
    let res = check_single_file(
        "12",
        r#"int f(void) { unsigned v; do { v = 1; } while (0); return (int)v; }
int main(void) { return f(); }
"#,
    );
    assert!(
        res.ok,
        "do-while (0) fall-through-exit shape must accept, got: {:#?}",
        res.diagnostics
    );
    assert_eq!(
        uninit_read_count(&res),
        0,
        "no E-CHECK-UNINIT-READ expected: {:#?}",
        res.diagnostics
    );
}
