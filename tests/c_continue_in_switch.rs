//! W5-T (2026-12-19): `continue` inside a `switch` that is itself inside a
//! loop must jump to the innermost enclosing loop's continue point. Before
//! the fix, `switch` pushed its own `LoopCtx { continue_block: None }` onto
//! the loop stack, so `continue` resolved to the switch context and silently
//! fell through to the code following the switch (wrong values, not a
//! diagnostic). Expected values are pinned to `clang -std=gnu11 -O0`
//! (x86_64, 2026-12-19 probes). Strict TDD (R2): before the fix
//! TEST-C-CTRL-SWITCH-01/02/04/06 fail; 03/05/07 are anchors that must pass
//! before and after the fix.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-w5t-{tag}-{}", std::process::id()));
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

fn build_any(p: &TempProject, src: &str) -> Result<BuildOutcome, Vec<Diagnostic>> {
    p.write("main.c", src);
    let manifest = "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}";
    p.write("project.json", manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .map_err(|report| report.diagnostics)
}

fn run_vm_stdout(p: &TempProject, src: &str) -> String {
    let outcome = build_any(p, src).unwrap_or_else(|d| panic!("must build, diagnostics: {d:?}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    String::from_utf8(exec.stdout).expect("stdout must be utf-8")
}

fn assert_run(p: &TempProject, src: &str, expected: &str) {
    assert_eq!(run_vm_stdout(p, src), expected);
}

/// TEST-C-CTRL-SWITCH-01 (orchestrator probe wp15): `continue` in a switch
/// inside `while (1)` with a trailing `break;` after the switch. Round 1
/// takes `default` (c = 1) and must loop; round 2 takes `case 1` (v = 1),
/// breaks out of the switch, and the trailing `break;` leaves the loop.
/// clang -std=gnu11 -O0 rc: 1 (2026-12-19). The pre-fix behavior fell to the
/// switch exit, executed the trailing `break;`, and returned 9.
#[test]
fn test_switch_continue_while_trailing_break() {
    let p = TempProject::new("01");
    assert_run(
        &p,
        r#"#include <stdio.h>
int f(int c) { unsigned v = 9; while (1) { switch (c) { case 1: v = 1; break; default: c = 1; continue; } break; } return v; }
int main(void) { printf("%d\n", f(0)); return 0; }
"#,
        "1\n",
    );
}

/// TEST-C-CTRL-SWITCH-02: `continue` inside a switch inside `for` must run
/// the post expression `i++`; the program must terminate and skip
/// `x = x + 1` every round, so f(0) == 0*10+3 == 3 (clang -std=gnu11 -O0 rc:
/// 3, 2026-12-19). Wrong lowerings are distinguishable: falling to the
/// switch exit yields 33, treating `continue` as `break` out of the loop
/// yields 0, skipping the post expression would not terminate.
#[test]
fn test_switch_continue_for_runs_post_expression() {
    let p = TempProject::new("02");
    assert_run(
        &p,
        r#"#include <stdio.h>
int f(int c) { int x = 0; int i; for (i = 0; i < 3; i++) { switch (c) { default: continue; } x = x + 1; } return x * 10 + i; }
int main(void) { printf("%d\n", f(0)); return 0; }
"#,
        "3\n",
    );
}

/// TEST-C-CTRL-SWITCH-03 (orchestrator probe wp16, regression anchor): the
/// switch-internal `break` must keep exiting the switch, not the loop.
/// clang -std=gnu11 -O0 rc: 1 (2026-12-19). A wrong lowering that retargeted
/// switch `break` to the loop continue point would never terminate.
#[test]
fn test_switch_break_still_exits_switch() {
    let p = TempProject::new("03");
    assert_run(
        &p,
        r#"#include <stdio.h>
int f(int c) { unsigned v = 9; while (1) { switch (c) { case 1: v = 1; break; default: c = 1; } if (v != 9) break; } return v; }
int main(void) { printf("%d\n", f(0)); return 0; }
"#,
        "1\n",
    );
}

/// TEST-C-CTRL-SWITCH-04: two nested switches inside a loop; the inner
/// switch's `continue` must target the loop's continue point (skipping
/// `v = 5` and the outer `break`). clang -std=gnu11 -O0 rc: 1 (2026-12-19).
/// Falling to the inner switch exit would return 5; breaking the loop would
/// return 9.
#[test]
fn test_nested_switch_continue_targets_loop() {
    let p = TempProject::new("04");
    assert_run(
        &p,
        r#"#include <stdio.h>
int f(int c) { unsigned v = 9; while (1) { switch (c) { case 1: v = 1; break; default: switch (c) { default: c = 1; continue; } v = 5; break; } break; } return v; }
int main(void) { printf("%d\n", f(0)); return 0; }
"#,
        "1\n",
    );
}

/// TEST-C-CTRL-SWITCH-05 (orchestrator probe wp14, regression anchor): when
/// the switch is the last statement of the loop body, the pre-fix
/// fall-to-switch-exit behavior coincides with the correct semantics; this
/// must keep returning 3. clang -std=gnu11 -O0 rc: 3 (2026-12-19).
#[test]
fn test_switch_as_loop_tail_anchor() {
    let p = TempProject::new("05");
    assert_run(
        &p,
        r#"#include <stdio.h>
int f(int c) { int n = 0; while (n < 3) { switch (c) { case 1: return 7; default: n++; continue; } } return n; }
int main(void) { printf("%d\n", f(0)); return 0; }
"#,
        "3\n",
    );
}

/// TEST-C-CTRL-SWITCH-06: `continue;` wrapped only by a switch (no enclosing
/// loop) must still be rejected with the existing `E-C11-LOOP-CONTROL` code.
/// clang -std=gnu11 -O0: "'continue' statement not in loop statement", rc=1
/// (2026-12-19). Before the fix this compiled silently (fell to the switch
/// exit).
#[test]
fn test_bare_switch_continue_is_loop_control_error() {
    let p = TempProject::new("06");
    let diags = match build_any(
        &p,
        "int f(int c) { switch (c) { default: continue; } return 0; }\n",
    ) {
        Ok(_) => panic!("continue in a bare switch must not compile"),
        Err(d) => d,
    };
    assert!(
        diags.iter().any(|d| d.code == "E-C11-LOOP-CONTROL"),
        "expected E-C11-LOOP-CONTROL, got {diags:?}"
    );
}

/// TEST-C-CTRL-SWITCH-07 (regression anchor): `continue;` with no loop and
/// no switch keeps the existing `E-C11-LOOP-CONTROL` code unchanged.
/// clang -std=gnu11 -O0: "'continue' statement not in loop statement", rc=1
/// (2026-12-19).
#[test]
fn test_plain_continue_outside_loop_keeps_code() {
    let p = TempProject::new("07");
    let diags = match build_any(&p, "int f(void) { continue; return 0; }\n") {
        Ok(_) => panic!("continue outside any loop must not compile"),
        Err(d) => d,
    };
    assert!(
        diags.iter().any(|d| d.code == "E-C11-LOOP-CONTROL"),
        "expected E-C11-LOOP-CONTROL, got {diags:?}"
    );
}

/// TEST-C-CTRL-SWITCH-08 (W5-T2 regression, 2026-12-19): when an earlier
/// function in the TU already has an error, later function bodies are lowered
/// without IR (`new_reachable_block()` yields `None`), so every real loop's
/// `continue_block` is `None` too. W5-T mistook that for "no enclosing loop"
/// and misreported `E-C11-LOOP-CONTROL` on all of them (expat known-red
/// fixture grew 5 -> 7 errors in the 2026-12-19 r8 full run). The diagnostic
/// set must contain only the pre-existing error.
#[test]
fn test_continue_after_prior_error_not_misreported() {
    let p = TempProject::new("08");
    let diags = match build_any(
        &p,
        r#"int bad(void) { int x = "s"; return x; }
int later(int c) { int n = 0; for (;;) { if (c) continue; break; } n++; while (c) { c--; continue; } do { continue; } while (0); return n; }
int main(void) { return later(1); }
"#,
    ) {
        Ok(_) => panic!("TU with a pre-existing type error must not compile"),
        Err(d) => d,
    };
    assert!(
        diags.iter().all(|d| d.code != "E-C11-LOOP-CONTROL"),
        "continue after an unrelated earlier error must not be misreported: {diags:?}"
    );
    assert_eq!(
        diags.iter().filter(|d| d.code == "E-TYPE-ASSIGN").count(),
        1,
        "exactly the pre-existing E-TYPE-ASSIGN must remain: {diags:?}"
    );
}

/// TEST-C-CTRL-SWITCH-09 (W5-T2): `continue` in unreachable code (after
/// `return`) must be accepted; clang -std=gnu11 -O0 accepts it (rc=0,
/// 2026-12-19). The loop starts unreachable, so its `continue_block` is
/// `None`, and W5-T misreported `E-C11-LOOP-CONTROL` for it.
#[test]
fn test_unreachable_code_continue_is_accepted() {
    let p = TempProject::new("09");
    let outcome = build_any(
        &p,
        "int f(int c) { return 1; for (;;) { int i; if (c) continue; break; } }\nint main(void) { return f(0); }\n",
    )
    .unwrap_or_else(|d| panic!("unreachable continue must be accepted (clang does), got {d:?}"));
    assert!(
        matches!(outcome.program, CompiledProgram::V2(_)),
        "expected a V2 program"
    );
}

/// TEST-C-CTRL-SWITCH-10 (negative anchor): `continue` wrapped only by a
/// switch (with `case` labels, no enclosing loop) must still be rejected with
/// the existing `E-C11-LOOP-CONTROL` code. clang -std=gnu11 -O0: "'continue'
/// statement not in loop statement", rc=1 (2026-12-19).
#[test]
fn test_switch_only_continue_case_labels_still_rejected() {
    let p = TempProject::new("10");
    let diags = match build_any(
        &p,
        "int f(int c) { switch (c) { case 0: continue; default: break; } return 0; }\n",
    ) {
        Ok(_) => panic!("continue in a bare switch must not compile"),
        Err(d) => d,
    };
    assert!(
        diags.iter().any(|d| d.code == "E-C11-LOOP-CONTROL"),
        "expected E-C11-LOOP-CONTROL, got {diags:?}"
    );
}

/// TEST-C-CTRL-SWITCH-11 (wp15 shape, W5-T anchor): the original W5-T fix
/// must keep working — `continue` in a switch inside `while (1)` jumps to the
/// loop's continue point, so the `case 1` round exits with v = 1.
/// clang -std=gnu11 -O0 rc: 1 (2026-12-19).
#[test]
fn test_wp15_switch_continue_still_targets_loop() {
    let p = TempProject::new("11");
    assert_run(
        &p,
        r#"#include <stdio.h>
int f(int c) { unsigned v = 9; while (1) { switch (c) { case 1: v = 1; break; default: c = 1; continue; } break; } return v; }
int main(void) { printf("%d\n", f(1)); return 0; }
"#,
        "1\n",
    );
}
