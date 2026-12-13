//! M2 Strict `rustc`-Grade Static Checks & Diagnostics Acceptance Suite (`SPEC-CHECK-001`).
//! Covers:
//! - TEST-CHK-FLOW-01: E-CHECK-MISSING-RETURN, W-UNREACHABLE-CODE, W-CONST-CONDITION
//! - TEST-CHK-UNINIT-01: E-CHECK-UNINIT-READ (C11 & minilang; Go zero-value safe)
//! - TEST-CHK-UNUSED-01: E-GO1-UNUSED-LOCAL, E-GO1-UNUSED-IMPORT, W-UNUSED-LOCAL, W-UNUSED-PARAM,
//!   W-WRITE-ONLY-LOCAL, W-UNUSED-INCLUDE, --deny-warnings promotion
//! - TEST-CHK-C11-STRICT-01: W-C11-IMPLICIT-NARROWING, W-C11-SIGN-COMPARE, E-CHECK-CONST-OVERFLOW,
//!   W-C11-SWITCH-DEFAULT, W-C11-SWITCH-FALLTHROUGH
//! - TEST-CHK-GO1-IFACE-01: E-TYPE-INTERFACE-IMPL with per-method diff + interface/struct spans
//! - TEST-CHK-MEM-CONC-01: E-CHECK-ESCAPING-LOCAL, E-CHECK-NULL-DEREF, E-CHECK-ARRAY-BOUNDS,
//!   E-CHECK-DIV-ZERO, E-TYPE-CONST-WRITE, E-TYPE-QUALIFIER-DISCARD,
//!   E-CHECK-CHAN-CLOSED-SEND, E-TYPE-CHAN-DIR
//! - TEST-CHK-TYPO-01: Levenshtein typo help + candidate decl related span (C11, Go1, minilang)
//! - TEST-CHK-JSON-EXPLAIN-01: 100% --explain coverage + pure diagnostic JSON (zero Agent keys)
//! - TEST-CHK-PARITY-01: --jobs 1/2/4/8 & incremental vs --full parity with errors+warnings+--deny-warnings

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use utiny_compiler::{ProjectInput, Session};

const FORBIDDEN_AGENT_KEYS: &[&str] = &[
    "request_id",
    "coverage",
    "action_plan",
    "loop_delta",
    "stop_signal",
    "next_actions",
    "overlay_result",
    "preconditions",
    "hypothetical_snapshot_id",
];

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-m2-chk-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write fixture");
        full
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

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .parent()
            .and_then(Path::parent)
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("build utiny");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn parse_ndjson_stderr(out: &Output) -> Vec<Value> {
    let raw = String::from_utf8_lossy(&out.stderr);
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let v: Value =
                serde_json::from_str(l).unwrap_or_else(|e| panic!("invalid NDJSON ({e}):\n{l}"));
            let obj = v.as_object().expect("json object");
            for key in FORBIDDEN_AGENT_KEYS {
                assert!(!obj.contains_key(*key), "forbidden key `{key}` in {v}");
            }
            v
        })
        .collect()
}

fn check_single_file(
    tag: &str,
    profile: &str,
    filename: &str,
    src: &str,
    deny_warnings: bool,
) -> utiny_compiler::CheckOutcome {
    let _ = Session::new();
    let p = TempProject::new(tag);
    p.write(filename, src);
    p.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"{profile}","target":"utiny-vm64-v2","files":["{filename}"]}}"#
        ),
    );
    let inp = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
    Session::new().with_deny_warnings(deny_warnings).check(&inp)
}

// ============================================================================
// TEST-CHK-FLOW-01: Missing return, unreachable code, constant condition
// ============================================================================
#[test]
fn test_chk_flow_01_missing_return_unreachable_and_const_condition() {
    // 1. C11: missing return + unreachable code + const condition (while(1) exempt)
    let c_res = check_single_file(
        "flow-c11",
        "c11/0.3",
        "main.c",
        r#"int sign(int x) {
    if (x > 0) {
        return 1;
    }
}

int helper(int x) {
    if (1) {
        return x;
        int dead = 42;
        return dead;
    }
    while (1) {
        break;
    }
    return 0;
}

int main(void) { return sign(1) + helper(2); }
"#,
        false,
    );
    assert!(!c_res.ok);
    let miss = c_res
        .diagnostics
        .iter()
        .find(|d| d.code == "E-CHECK-MISSING-RETURN")
        .unwrap_or_else(|| panic!("expected E-CHECK-MISSING-RETURN: {:#?}", c_res.diagnostics));
    assert!(
        !miss.related.is_empty(),
        "E-CHECK-MISSING-RETURN must point to return signature: {miss:#?}"
    );
    assert!(
        c_res
            .diagnostics
            .iter()
            .any(|d| d.code == "W-UNREACHABLE-CODE" && d.is_warning()),
        "expected W-UNREACHABLE-CODE warning: {:#?}",
        c_res.diagnostics
    );
    let const_conds: Vec<_> = c_res
        .diagnostics
        .iter()
        .filter(|d| d.code == "W-CONST-CONDITION" && d.is_warning())
        .collect();
    assert_eq!(
        const_conds.len(),
        1,
        "if (1) warns W-CONST-CONDITION, while (1) is exempt: {const_conds:#?}"
    );

    // 2. Go1: missing return + unreachable code + const condition
    let go_res = check_single_file(
        "flow-go1",
        "go1/0.3",
        "main.go",
        r#"package main

func sign(x int) int {
    if x > 0 {
        return 1
    }
}

func helper(x int) int {
    if false {
        return 0
    }
    return x
    y := x + 1
    return y
}

func main() {
    _ = sign(1) + helper(2)
}
"#,
        false,
    );
    assert!(!go_res.ok);
    let go_miss = go_res
        .diagnostics
        .iter()
        .find(|d| d.code == "E-CHECK-MISSING-RETURN")
        .unwrap_or_else(|| {
            panic!(
                "expected Go E-CHECK-MISSING-RETURN: {:#?}",
                go_res.diagnostics
            )
        });
    assert!(!go_miss.related.is_empty());
    assert!(
        go_res
            .diagnostics
            .iter()
            .any(|d| d.code == "W-UNREACHABLE-CODE" && d.is_warning()),
        "expected Go W-UNREACHABLE-CODE: {:#?}",
        go_res.diagnostics
    );
    assert!(
        go_res
            .diagnostics
            .iter()
            .any(|d| d.code == "W-CONST-CONDITION" && d.is_warning()),
        "expected Go W-CONST-CONDITION: {:#?}",
        go_res.diagnostics
    );

    // 3. MiniLang: missing return + unreachable code + const condition
    let ml_res = check_single_file(
        "flow-ml",
        "minilang/0.1",
        "main.mlang",
        r#"module main;

fn sign(x: i32) -> i32 {
    if x > 0 {
        return 1;
    }
}

fn helper(x: i32) -> i32 {
    if true {
        return x;
        let dead: i32 = 1;
        return dead;
    }
    return 0;
}

pub fn main() -> i32 {
    return sign(1) + helper(2);
}
"#,
        false,
    );
    assert!(!ml_res.ok);
    assert!(
        ml_res
            .diagnostics
            .iter()
            .any(|d| d.code == "E-CHECK-MISSING-RETURN"),
        "expected MiniLang E-CHECK-MISSING-RETURN: {:#?}",
        ml_res.diagnostics
    );
    assert!(
        ml_res
            .diagnostics
            .iter()
            .any(|d| d.code == "W-UNREACHABLE-CODE" && d.is_warning()),
        "expected MiniLang W-UNREACHABLE-CODE: {:#?}",
        ml_res.diagnostics
    );
    assert!(
        ml_res
            .diagnostics
            .iter()
            .any(|d| d.code == "W-CONST-CONDITION" && d.is_warning()),
        "expected MiniLang W-CONST-CONDITION: {:#?}",
        ml_res.diagnostics
    );
}

// ============================================================================
// TEST-CHK-UNINIT-01: Definite initialization in C11 & MiniLang; Go zero-value safe
// ============================================================================
#[test]
fn test_chk_uninit_01_definite_init_and_branch_coverage() {
    // 1. C11 direct uninitialized read + partial-branch initialization
    let c_bad = check_single_file(
        "uninit-c11",
        "c11/0.3",
        "main.c",
        r#"int direct_uninit(void) {
    int y;
    return y;
}

int branch_uninit(int cond) {
    int v;
    if (cond) {
        v = 10;
    }
    return v;
}

int both_branches_ok(int cond) {
    int ok;
    if (cond) {
        ok = 1;
    } else {
        ok = 2;
    }
    return ok;
}

int main(void) { return direct_uninit() + branch_uninit(1) + both_branches_ok(1); }
"#,
        false,
    );
    assert!(!c_bad.ok);
    let uninits: Vec<_> = c_bad
        .diagnostics
        .iter()
        .filter(|d| d.code == "E-CHECK-UNINIT-READ")
        .collect();
    assert_eq!(
        uninits.len(),
        2,
        "expected 2 E-CHECK-UNINIT-READ (direct + partial branch), got: {uninits:#?}"
    );
    for d in &uninits {
        assert!(
            !d.related.is_empty(),
            "must link to variable declaration: {d:#?}"
        );
    }

    // 2. C11 static local + address-taken out-param must NOT false positive
    let c_ok = check_single_file(
        "uninit-c11-ok",
        "c11/0.3",
        "main.c",
        // R2-02 stopgap: mutable static locals are hard-rejected; the
        // const static keeps the static-storage + address-taken shape.
        r#"void fill(int *out) { *out = 7; }
int main(void) {
    static const int s = 0;
    int x;
    fill(&x);
    return s + x;
}
"#,
        false,
    );
    assert!(
        c_ok.ok,
        "unexpected error on valid C11 init: {:#?}",
        c_ok.diagnostics
    );

    // 3. Go zero-value variables must NEVER trigger E-CHECK-UNINIT-READ
    let go_ok = check_single_file(
        "uninit-go-ok",
        "go1/0.3",
        "main.go",
        "package main\nfunc main() { var x int; _ = x }\n",
        false,
    );
    assert!(
        go_ok.ok,
        "Go zero value must pass: {:#?}",
        go_ok.diagnostics
    );
}

// ============================================================================
// TEST-CHK-UNUSED-01: Unused locals/params/imports/includes, write-only, --deny-warnings
// ============================================================================
#[test]
fn test_chk_unused_01_unused_symbols_write_only_and_deny_warnings() {
    // 1. Go1 unused local -> ERROR (E-GO1-UNUSED-LOCAL), `_` exempt
    let go_unused_local = check_single_file(
        "unused-go-local",
        "go1/0.3",
        "main.go",
        r#"package main
func main() {
    x := 10
    _ = 20
}
"#,
        false,
    );
    assert!(!go_unused_local.ok);
    assert!(
        go_unused_local
            .diagnostics
            .iter()
            .any(|d| d.code == "E-GO1-UNUSED-LOCAL" && d.is_error()),
        "expected E-GO1-UNUSED-LOCAL: {:#?}",
        go_unused_local.diagnostics
    );

    // 2. Go1 unused import -> ERROR (E-GO1-UNUSED-IMPORT), blank `_` exempt.
    //    Superseded by P3.2d: go1/0.3 now compiles ModularV2 units, and
    //    cross-workspace-package imports are unit out-of-scope (SPEC-ABI-001
    //    11.2), so the unused import is exercised against the deterministic
    //    virtual stdlib ("math" unused; "strings" blank-exempt) instead of a
    //    workspace sub-package.
    let p_go = TempProject::new("unused-go-import");
    p_go.write("go.mod", "module example.com/uimp\ngo 1.22\n");
    p_go.write(
        "main.go",
        r#"package main
import (
    "math"
    _ "strings"
)
func main() {}
"#,
    );
    let inp_go = ProjectInput::from_go_mod_root(p_go.0.clone()).expect("discover");
    let go_imp_res = Session::new().check(&inp_go);
    assert!(!go_imp_res.ok);
    assert!(
        go_imp_res
            .diagnostics
            .iter()
            .any(|d| d.code == "E-GO1-UNUSED-IMPORT" && d.is_error()),
        "expected E-GO1-UNUSED-IMPORT: {:#?}",
        go_imp_res.diagnostics
    );

    // 3. C11 unused local, unused param, write-only local, unused #include -> WARNING, promoted by --deny-warnings
    let p_c = TempProject::new("unused-c11");
    p_c.write(
        "inc/unused_hdr.h",
        "#pragma once\nint never_called(void);\n",
    );
    p_c.write("inc/used_hdr.h", "#pragma once\n#define GOOD_VAL 7\n");
    p_c.write(
        "main.c",
        r#"#include "unused_hdr.h"
#include "used_hdr.h"
int compute(int used_p, int unused_p, int _ignored_p) {
    int unused_var = 1;
    int write_only = 2;
    write_only = 3;
    int suppressed = 4;
    (void)suppressed;
    return used_p + GOOD_VAL;
}
int main(void) { return compute(1, 2, 3); }
"#,
    );
    p_c.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","include_dirs":["inc"],"files":["main.c"]}"#,
    );
    let inp_c = ProjectInput::from_manifest_file(p_c.path("project.json")).expect("manifest");
    let c_warn = Session::new().check(&inp_c);
    assert!(
        c_warn.ok,
        "warnings alone must succeed by default: {:#?}",
        c_warn.diagnostics
    );
    assert!(
        c_warn
            .diagnostics
            .iter()
            .any(|d| d.code == "W-UNUSED-LOCAL" && d.is_warning()),
        "expected W-UNUSED-LOCAL: {:#?}",
        c_warn.diagnostics
    );
    assert!(
        c_warn
            .diagnostics
            .iter()
            .any(|d| d.code == "W-UNUSED-PARAM" && d.is_warning()),
        "expected W-UNUSED-PARAM: {:#?}",
        c_warn.diagnostics
    );
    assert!(
        c_warn
            .diagnostics
            .iter()
            .any(|d| d.code == "W-WRITE-ONLY-LOCAL" && d.is_warning()),
        "expected W-WRITE-ONLY-LOCAL: {:#?}",
        c_warn.diagnostics
    );
    assert!(
        c_warn
            .diagnostics
            .iter()
            .any(|d| d.code == "W-UNUSED-INCLUDE" && d.is_warning()),
        "expected W-UNUSED-INCLUDE: {:#?}",
        c_warn.diagnostics
    );
    // Ensure suppressed `(void)suppressed` and `_ignored_p` were NOT warned!
    assert!(
        c_warn
            .diagnostics
            .iter()
            .all(|d| !d.message.contains("suppressed") && !d.message.contains("_ignored_p")),
        "suppressed vars should not warn: {:#?}",
        c_warn.diagnostics
    );

    // CLI `--deny-warnings` promotes warnings to errors and prevents `.utir` creation
    let out_utir = p_c.path("blocked.utir");
    let cli_deny = run_cli(
        &p_c.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            out_utir.to_str().unwrap(),
            "--deny-warnings",
        ],
    );
    assert_eq!(cli_deny.status.code(), Some(1));
    assert!(
        !out_utir.exists(),
        "--deny-warnings must prevent publishing .utir"
    );

    // 4. MiniLang unused local/param/write-only warnings
    let ml_warn = check_single_file(
        "unused-ml",
        "minilang/0.1",
        "main.mlang",
        r#"module main;
fn calc(used: i32, unused_param: i32, _ok: i32) -> i32 {
    let dead: i32 = 5;
    let wo: i32 = 1;
    wo = 2;
    return used;
}
pub fn main() -> i32 { return calc(1, 2, 3); }
"#,
        false,
    );
    assert!(ml_warn.ok);
    assert!(
        ml_warn
            .diagnostics
            .iter()
            .any(|d| d.code == "W-UNUSED-LOCAL")
    );
    assert!(
        ml_warn
            .diagnostics
            .iter()
            .any(|d| d.code == "W-UNUSED-PARAM")
    );
    assert!(
        ml_warn
            .diagnostics
            .iter()
            .any(|d| d.code == "W-WRITE-ONLY-LOCAL")
    );
    let ml_deny = check_single_file(
        "unused-ml-deny",
        "minilang/0.1",
        "main.mlang",
        "module main;\npub fn main() -> i32 { let dead: i32 = 5; return 0; }\n",
        true,
    );
    assert!(!ml_deny.ok);
}

// ============================================================================
// TEST-CHK-C11-STRICT-01: Narrowing, sign-compare, const overflow, switch checks
// ============================================================================
#[test]
fn test_chk_c11_strict_01_narrowing_sign_compare_overflow_and_switch() {
    let c_warn = check_single_file(
        "c11-strict-warn",
        "c11/0.3",
        "main.c",
        r#"int check_warns(long big, double fp, int s, unsigned int u) {
    int narrow_i = big;
    int narrow_f = fp;
    int explicit_ok = (int)big + (int)fp;
    int cmp_bad = (s < u);
    int cmp_lit_ok = (u > 0);
    int r = 0;
    switch (s) {
        case 0:
        case 1:
            r = 10;
        case 2:
            r = 20;
            /* fallthrough */
        case 3:
            r = 30;
            break;
    }
    return narrow_i + narrow_f + explicit_ok + cmp_bad + cmp_lit_ok + r;
}
int main(void) { return check_warns(10, 2.5, -1, 5u); }
"#,
        false,
    );
    assert!(
        c_warn.ok,
        "strict warnings default to warning: {:#?}",
        c_warn.diagnostics
    );
    let narrow_cnt = c_warn
        .diagnostics
        .iter()
        .filter(|d| d.code == "W-C11-IMPLICIT-NARROWING" && d.is_warning())
        .count();
    assert_eq!(
        narrow_cnt, 2,
        "expected 2 narrowing warnings: {:#?}",
        c_warn.diagnostics
    );
    let sign_cnt = c_warn
        .diagnostics
        .iter()
        .filter(|d| d.code == "W-C11-SIGN-COMPARE" && d.is_warning())
        .count();
    assert_eq!(
        sign_cnt, 1,
        "expected 1 sign-compare warning (u > 0 exempt): {:#?}",
        c_warn.diagnostics
    );
    assert!(
        c_warn
            .diagnostics
            .iter()
            .any(|d| d.code == "W-C11-SWITCH-DEFAULT" && d.is_warning()),
        "expected W-C11-SWITCH-DEFAULT: {:#?}",
        c_warn.diagnostics
    );
    let ft_cnt = c_warn
        .diagnostics
        .iter()
        .filter(|d| d.code == "W-C11-SWITCH-FALLTHROUGH" && d.is_warning())
        .count();
    assert_eq!(
        ft_cnt, 1,
        "expected 1 fallthrough warning (stacked case 0/1 and /* fallthrough */ exempt): {:#?}",
        c_warn.diagnostics
    );

    // Constant arithmetic overflow -> ERROR (E-CHECK-CONST-OVERFLOW) in C11 & Go1
    let c_ovf = check_single_file(
        "c11-const-ovf",
        "c11/0.3",
        "main.c",
        "int main(void) { int x = 2147483647 + 1; return x; }\n",
        false,
    );
    assert!(!c_ovf.ok);
    assert!(
        c_ovf
            .diagnostics
            .iter()
            .any(|d| d.code == "E-CHECK-CONST-OVERFLOW" && d.is_error()),
        "expected C11 E-CHECK-CONST-OVERFLOW: {:#?}",
        c_ovf.diagnostics
    );

    let go_ovf = check_single_file(
        "go1-const-ovf",
        "go1/0.3",
        "main.go",
        "package main\nfunc main() { var x int8 = 300; _ = x }\n",
        false,
    );
    assert!(!go_ovf.ok);
    assert!(
        go_ovf
            .diagnostics
            .iter()
            .any(|d| d.code == "E-CHECK-CONST-OVERFLOW" && d.is_error()),
        "expected Go1 E-CHECK-CONST-OVERFLOW: {:#?}",
        go_ovf.diagnostics
    );
}

// ============================================================================
// TEST-CHK-GO1-IFACE-01: Go interface missing method & signature diff
// ============================================================================
#[test]
fn test_chk_go1_iface_01_lists_missing_and_mismatched_methods_with_both_spans() {
    let go_res = check_single_file(
        "go1-iface-diff",
        "go1/0.3",
        "main.go",
        r#"package main

type Speaker interface {
    Speak() string
    Name() string
}

type Dog struct {
    Age int
}

func (d Dog) Speak() int {
    return d.Age
}

func main() {
    var s Speaker = Dog{Age: 3}
    _ = s
}
"#,
        false,
    );
    assert!(!go_res.ok);
    let diag = go_res
        .diagnostics
        .iter()
        .find(|d| d.code == "E-TYPE-INTERFACE-IMPL")
        .unwrap_or_else(|| panic!("expected E-TYPE-INTERFACE-IMPL: {:#?}", go_res.diagnostics));
    let combined = format!(
        "{}\n{}\n{}",
        diag.message,
        diag.note.join("\n"),
        diag.help.join("\n")
    );
    assert!(
        combined.contains("Name") && combined.contains("Speak"),
        "expected both missing `Name` and signature-mismatched `Speak` listed:\n{combined}"
    );
    assert!(
        diag.related.len() >= 2,
        "expected related spans for BOTH interface and struct declarations: {diag:#?}"
    );
}

// ============================================================================
// TEST-CHK-MEM-CONC-01: Escaping local, null deref, array bounds, div zero, const, chan
// ============================================================================
#[test]
fn test_chk_mem_conc_01_pointer_bounds_div_zero_const_and_chan_static_checks() {
    // 1. C11 escaping local pointer, obvious NULL deref, constant array OOB, constant div-zero, const write, qualifier discard
    let c_res = check_single_file(
        "c11-mem-checks",
        "c11/0.3",
        "main.c",
        r#"int *escape_local(void) {
    int x = 42;
    return &x;
}

int *static_ok(void) {
    static int s = 1;
    return &s;
}

int check_all(void) {
    int *np = 0;
    int v1 = *np;
    int arr[3] = { 1, 2, 3 };
    int v2 = arr[5];
    int v3 = 10 / 0;
    const int k = 9;
    k = 10;
    int *bad_q = &k;
    return v1 + v2 + v3 + *bad_q;
}

int main(void) { return *static_ok() + check_all(); }
"#,
        false,
    );
    assert!(!c_res.ok);
    let codes: Vec<&str> = c_res.diagnostics.iter().map(|d| d.code.as_str()).collect();
    for expected in [
        "E-CHECK-ESCAPING-LOCAL",
        "E-CHECK-NULL-DEREF",
        "E-CHECK-ARRAY-BOUNDS",
        "E-CHECK-DIV-ZERO",
        "E-TYPE-CONST-WRITE",
        "E-TYPE-QUALIFIER-DISCARD",
    ] {
        assert!(
            codes.contains(&expected),
            "missing C11 static check {expected}; got codes={codes:?}\nfull={:#?}",
            c_res.diagnostics
        );
    }

    // 2. Go1 obvious nil deref, constant array OOB, constant div zero, closed-chan send, directional chan misuse
    let go_res = check_single_file(
        "go1-mem-conc",
        "go1/0.3",
        "main.go",
        r#"package main

func sendOnly(ch chan<- int) int {
    return <-ch
}

func checkAll() int {
    var p *int = nil
    v1 := *p
    var arr [2]int
    v2 := arr[3]
    v3 := 9 / 0
    ch := make(chan int, 1)
    close(ch)
    ch <- 7
    return v1 + v2 + v3
}

func main() {
    ch := make(chan int, 1)
    _ = sendOnly(ch) + checkAll()
}
"#,
        false,
    );
    assert!(!go_res.ok);
    let gcodes: Vec<&str> = go_res.diagnostics.iter().map(|d| d.code.as_str()).collect();
    for expected in [
        "E-TYPE-CHAN-DIR",
        "E-CHECK-NULL-DEREF",
        "E-CHECK-ARRAY-BOUNDS",
        "E-CHECK-DIV-ZERO",
        "E-CHECK-CHAN-CLOSED-SEND",
    ] {
        assert!(
            gcodes.contains(&expected),
            "missing Go1 static check {expected}; got codes={gcodes:?}\nfull={:#?}",
            go_res.diagnostics
        );
    }

    // 3. MiniLang constant div zero
    let ml_div0 = check_single_file(
        "ml-div0",
        "minilang/0.1",
        "main.mlang",
        "module main;\npub fn main() -> i32 { return 10 / 0; }\n",
        false,
    );
    assert!(!ml_div0.ok);
    assert!(
        ml_div0
            .diagnostics
            .iter()
            .any(|d| d.code == "E-CHECK-DIV-ZERO"),
        "expected MiniLang E-CHECK-DIV-ZERO: {:#?}",
        ml_div0.diagnostics
    );
}

// ============================================================================
// TEST-CHK-TYPO-01: Typo suggestions across C11, Go1, and MiniLang (honest & bounded)
// ============================================================================
#[test]
fn test_chk_typo_01_similar_name_help_and_no_fabricated_guesses() {
    // 1. Go1 typo: `cont` -> `count`; distant `zzzzzz` -> NO similar-name guess
    let go_typo = check_single_file(
        "typo-go1",
        "go1/0.3",
        "main.go",
        r#"package main
func main() {
    count := 10
    _ = count
    _ = cont
    _ = zzzzzz
}
"#,
        false,
    );
    assert!(!go_typo.ok);
    let d_cont = go_typo
        .diagnostics
        .iter()
        .find(|d| d.message.contains("cont"))
        .expect("diag for cont");
    assert!(
        d_cont
            .help
            .iter()
            .any(|h| h.contains("similar name exists") && h.contains("count")),
        "expected similar name help for `cont` -> `count`: {d_cont:#?}"
    );
    assert!(
        !d_cont.related.is_empty(),
        "must link to `count` decl: {d_cont:#?}"
    );

    let d_far = go_typo
        .diagnostics
        .iter()
        .find(|d| d.message.contains("zzzzzz"))
        .expect("diag for zzzzzz");
    assert!(
        d_far.help.iter().all(|h| !h.contains("similar name")),
        "must NOT fabricate typo guess for distant `zzzzzz`: {d_far:#?}"
    );

    // 2. C11 typo: `totl` -> `total`
    let c_typo = check_single_file(
        "typo-c11",
        "c11/0.3",
        "main.c",
        "int main(void) { int total = 5; return total + totl; }\n",
        false,
    );
    assert!(!c_typo.ok);
    let d_totl = c_typo
        .diagnostics
        .iter()
        .find(|d| d.message.contains("totl"))
        .expect("diag for totl");
    assert!(
        d_totl
            .help
            .iter()
            .any(|h| h.contains("similar name exists") && h.contains("total")),
        "expected similar name help for `totl` -> `total`: {d_totl:#?}"
    );

    // 3. MiniLang typo: `valu` -> `value`
    let ml_typo = check_single_file(
        "typo-ml",
        "minilang/0.1",
        "main.mlang",
        "module main;\npub fn main() -> i32 { let value: i32 = 1; return value + valu; }\n",
        false,
    );
    assert!(!ml_typo.ok);
    let d_valu = ml_typo
        .diagnostics
        .iter()
        .find(|d| d.message.contains("valu"))
        .expect("diag for valu");
    assert!(
        d_valu
            .help
            .iter()
            .any(|h| h.contains("similar name exists") && h.contains("value")),
        "expected similar name help for `valu` -> `value`: {d_valu:#?}"
    );
}

// ============================================================================
// TEST-CHK-JSON-EXPLAIN-01: 100% --explain coverage for all M2 codes + pure JSON
// ============================================================================
#[test]
fn test_chk_json_explain_01_all_m2_codes_explained_and_pure_json_output() {
    let session = Session::new();
    let m2_codes = [
        "E-CHECK-MISSING-RETURN",
        "E-CHECK-UNINIT-READ",
        "W-UNREACHABLE-CODE",
        "W-CONST-CONDITION",
        "E-GO1-UNUSED-LOCAL",
        "E-GO1-UNUSED-IMPORT",
        "W-UNUSED-LOCAL",
        "W-UNUSED-PARAM",
        "W-WRITE-ONLY-LOCAL",
        "W-UNUSED-INCLUDE",
        "W-C11-IMPLICIT-NARROWING",
        "W-C11-SIGN-COMPARE",
        "E-CHECK-CONST-OVERFLOW",
        "W-C11-SWITCH-DEFAULT",
        "W-C11-SWITCH-FALLTHROUGH",
        "E-TYPE-INTERFACE-IMPL",
        "E-CHECK-ESCAPING-LOCAL",
        "E-CHECK-NULL-DEREF",
        "E-CHECK-ARRAY-BOUNDS",
        "E-CHECK-DIV-ZERO",
        "E-TYPE-CONST-WRITE",
        "E-TYPE-QUALIFIER-DISCARD",
        "E-CHECK-CHAN-CLOSED-SEND",
        "E-TYPE-CHAN-DIR",
    ];
    for code in m2_codes {
        let rule = session
            .explain(code, None)
            .unwrap_or_else(|| panic!("missing --explain entry for M2 code {code}"));
        assert!(!rule.summary.is_empty(), "empty summary for {code}");
        assert!(!rule.rule.is_empty(), "empty rule for {code}");
        assert!(
            !rule.examples.is_empty(),
            "missing bad/good example for {code}"
        );
    }

    // Pure NDJSON format check on mixed error + warning
    let p = TempProject::new("json-mixed");
    p.write(
        "main.go",
        "package main\nfunc sign(x int) int {\n    if x > 0 { return 1 }\n}\nfunc main() {\n    if true { _ = sign(1) }\n}\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","files":["main.go"]}"#,
    );
    let out = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    let items = parse_ndjson_stderr(&out);
    assert!(
        items
            .iter()
            .any(|v| v["code"] == "E-CHECK-MISSING-RETURN" && v["level"] == "error")
    );
    assert!(
        items
            .iter()
            .any(|v| v["code"] == "W-CONST-CONDITION" && v["level"] == "warning")
    );
}

// ============================================================================
// TEST-CHK-PARITY-01: Multi-error + multi-warning + --deny-warnings parity across jobs & cache
// ============================================================================
#[test]
fn test_chk_parity_01_jobs_and_incremental_byte_identical_with_warnings_and_deny() {
    let p = TempProject::new("m2-parity");
    p.write("inc/unused.h", "#pragma once\nint nope(void);\n");
    p.write(
        "a.c",
        "#include \"unused.h\"\nint f1(int p_unused) { int dead = 1; long big = 5; int narrow = big; return narrow; }\n",
    );
    p.write(
        "b.c",
        "int main(void) { int u = 1; return 0; int after = 2; return after; }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","include_dirs":["inc"],"files":["a.c","b.c"]}"#,
    );

    let cache = p.path(".cache");
    for deny in [false, true] {
        for fmt in ["short", "human", "json"] {
            let mut baseline: Option<(Option<i32>, Vec<u8>)> = None;
            for jobs in ["1", "2", "4", "8"] {
                let mut args = vec![
                    "check",
                    "--manifest",
                    "project.json",
                    "--full",
                    "--jobs",
                    jobs,
                    "--error-format",
                    fmt,
                ];
                if deny {
                    args.push("--deny-warnings");
                }
                let out = run_cli(&p.0, &args);
                let expected_rc = if deny { Some(1) } else { Some(0) };
                assert_eq!(
                    out.status.code(),
                    expected_rc,
                    "deny={deny} fmt={fmt} jobs={jobs}"
                );
                assert!(
                    !out.stderr.is_empty(),
                    "expected diagnostics for deny={deny} fmt={fmt}"
                );
                if let Some((rc0, bytes0)) = &baseline {
                    assert_eq!(&out.status.code(), rc0);
                    assert_eq!(
                        &out.stderr, bytes0,
                        "jobs={jobs} mismatch for deny={deny} fmt={fmt}"
                    );
                } else {
                    baseline = Some((out.status.code(), out.stderr));
                }
            }
            // Incremental warm cache must match --full --jobs 1 byte-for-byte
            let mut inc_args = vec![
                "check",
                "--cache-dir",
                cache.to_str().unwrap(),
                "--manifest",
                "project.json",
                "--jobs",
                "4",
                "--error-format",
                fmt,
            ];
            if deny {
                inc_args.push("--deny-warnings");
            }
            let _warm_pop = run_cli(&p.0, &inc_args);
            let inc_out = run_cli(&p.0, &inc_args);
            let (rc0, bytes0) = baseline.unwrap();
            assert_eq!(inc_out.status.code(), rc0);
            assert_eq!(
                inc_out.stderr, bytes0,
                "incremental mismatch for deny={deny} fmt={fmt}"
            );
        }
    }
}

// ============================================================================
// TEST-CHK-MEM-CONC-01 (store-target half): obvious-null deref as an
// ASSIGNMENT TARGET must be reported the same way as a load. Regression for
// the `*p = 1;` / `p->field = 1;` gaps found by probe (2026-12-10): the load
// path reported E-CHECK-NULL-DEREF while the mem-store lowering silently
// took the address of the deref without the null check.
// ============================================================================
#[test]
fn test_c11_null_deref_store_targets() {
    // 1. deref store target: `*p = 1` with p obviously null
    let res = check_single_file(
        "c11-null-store-deref",
        "c11/0.3",
        "main.c",
        r#"struct Pair { int a; int b; };

int main(void) {
    int *p = 0;
    *p = 1;
    return 0;
}
"#,
        false,
    );
    assert!(
        !res.ok,
        "obvious-null deref store target must fail the check; diagnostics={:#?}",
        res.diagnostics
    );
    let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        codes.contains(&"E-CHECK-NULL-DEREF"),
        "store-target null deref must report E-CHECK-NULL-DEREF; got codes={codes:?}"
    );

    // 2. arrow store target on a plain (non-bitfield) field: `p->a = 1`
    let res = check_single_file(
        "c11-null-store-arrow",
        "c11/0.3",
        "main.c",
        r#"struct Pair { int a; int b; };

int main(void) {
    struct Pair *q = 0;
    q->a = 1;
    return 0;
}
"#,
        false,
    );
    assert!(
        !res.ok,
        "obvious-null arrow store target must fail the check; diagnostics={:#?}",
        res.diagnostics
    );
    let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        codes.contains(&"E-CHECK-NULL-DEREF"),
        "arrow store-target null deref must report E-CHECK-NULL-DEREF; got codes={codes:?}"
    );
}

// ============================================================================
// TEST-CHK-MEM-CONC-01 (go1 store-target half): obvious-nil deref as an
// assignment target must be reported like a load. Regression for the
// `*p = 1;` / `*p += 1;` gaps found by probe (2026-12-10): parse_deref_assign
// emitted StorePtrAt without the nil check that primary_deref performs.
// ============================================================================
#[test]
fn test_go1_nil_deref_store_targets() {
    let res = check_single_file(
        "go1-nil-store-assign",
        "go1/0.3",
        "main.go",
        r#"package main

func main() {
	var p *int = nil
	*p = 1
}
"#,
        false,
    );
    assert!(
        !res.ok,
        "obvious-nil deref store target must fail the check; diagnostics={:#?}",
        res.diagnostics
    );
    let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        codes.contains(&"E-CHECK-NULL-DEREF"),
        "nil store target must report E-CHECK-NULL-DEREF; got codes={codes:?}"
    );

    let res = check_single_file(
        "go1-nil-store-incdec",
        "go1/0.3",
        "main.go",
        r#"package main

func main() {
	var p *int = nil
	*p++
}
"#,
        false,
    );
    assert!(
        !res.ok,
        "obvious-nil deref inc/dec target must fail the check; diagnostics={:#?}",
        res.diagnostics
    );
    let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        codes.contains(&"E-CHECK-NULL-DEREF"),
        "nil inc/dec target must report E-CHECK-NULL-DEREF; got codes={codes:?}"
    );
}
