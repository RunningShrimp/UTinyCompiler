//! Strict TDD Acceptance Suite for `utiny-bridge-python` (Milestone 3B.4).
//! Covers `TEST-V2-BRIDGE-PY-01..08`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend_llvm::spi::EmitKind;
use utiny_compiler::driver::artifact_io::NativeBuildRequest;
use utiny_compiler::{ProjectInput, Session};

const HOST_TRIPLE: &str = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (true, true) => "aarch64-apple-darwin",
    (false, true) => "aarch64-unknown-linux-gnu",
    (true, false) => "x86_64-apple-darwin",
    (false, false) => "x86_64-unknown-linux-gnu",
};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-bridge-py-test-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, content).expect("write file");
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

fn py_manifest(files: &[&str]) -> String {
    let list: Vec<String> = files.iter().map(|f| format!("\"{f}\"")).collect();
    format!(
        r#"{{"language_profile":"python","target":"native","files":[{}],"stdlib":false}}"#,
        list.join(",")
    )
}

fn mixed_manifest(entry: &str, modules: &str) -> String {
    format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"{entry}","stdlib":true,"modules":{modules}}}"#
    )
}

fn load_input(p: &TempProject, manifest_json: &str) -> ProjectInput {
    let m = p.write("project.json", manifest_json);
    ProjectInput::from_manifest_file(&m).expect("load project manifest")
}

fn build_req(emit: EmitKind, lto: bool, opt_level: u8, cache: &Path) -> NativeBuildRequest {
    NativeBuildRequest {
        emit,
        lto,
        opt_level,
        cache_dir: Some(cache.to_path_buf()),
        ..NativeBuildRequest::default()
    }
}

fn py_ext_suffix() -> String {
    let out = Command::new("python3")
        .args([
            "-c",
            "import sysconfig; print(sysconfig.get_config_var('EXT_SUFFIX') or '.so', end='')",
        ])
        .output()
        .expect("query EXT_SUFFIX");
    assert!(out.status.success(), "python3 EXT_SUFFIX failed");
    String::from_utf8(out.stdout).expect("utf8 EXT_SUFFIX")
}

fn run_py_check(script: &str, dir: &Path) -> (i32, String, String) {
    let out = Command::new("python3")
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .output()
        .expect("run python3 script");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn test_v2_bridge_py_01_diagnostics_and_explain_parity() {
    let sess = Session::new();
    let expected_codes = [
        "E-PY-LEX",
        "E-PY-INDENT",
        "E-PY-SYNTAX",
        "E-PY-BIND",
        "E-PY-NONLOCAL",
        "E-PY-TYPE",
        "E-PY-CALL-ARGS",
        "E-PY-RETURN-TYPE",
        "E-PY-IMPORT-NOT-FOUND",
        "E-PY-IMPORT-CYCLE",
        "E-PY-CONST-DIV-ZERO",
        "E-PY-AOT-UNSUPPORTED",
        "E-PY-ABI-UNSUPPORTED",
        "E-PY-TOOLCHAIN",
        "W-PY-UNUSED-LOCAL",
        "W-PY-UNUSED-PARAM",
        "W-PY-UNUSED-IMPORT",
        "W-PY-UNREACHABLE",
        "W-PY-CONST-CONDITION",
        "W-PY-DEFAULT-MUTABLE",
    ];
    let mut seen = BTreeSet::new();
    for code in expected_codes {
        assert!(seen.insert(code), "duplicate code {code}");
        let rule = sess
            .explain(code, Some("python"))
            .unwrap_or_else(|| panic!("missing explain rule for {code}"));
        assert_eq!(rule.code, code);
        assert!(!rule.summary.is_empty());
        assert!(!rule.examples.is_empty());
    }
    let all_rules = sess
        .registry()
        .get("python")
        .expect("python registered")
        .explain_rules();
    let mut unique_ids = BTreeSet::new();
    for r in &all_rules {
        assert!(
            unique_ids.insert(r.explain_id.as_str()),
            "duplicate explain id {}",
            r.explain_id
        );
    }

    let cases: &[(&[(&str, &str)], &str)] = &[
        (&[("main.py", "msg = \"unterminated\n")], "E-PY-LEX"),
        (
            &[("main.py", "def f():\n    x = 1\n  return x\n")],
            "E-PY-INDENT",
        ),
        (&[("main.py", "if True\n    print(1)\n")], "E-PY-SYNTAX"),
        (
            &[("main.py", "def f():\n    total = 10\n    return totla\n")],
            "E-PY-BIND",
        ),
        (
            &[(
                "main.py",
                "def outer():\n    def inner():\n        nonlocal missing\n        missing = 1\n",
            )],
            "E-PY-NONLOCAL",
        ),
        (&[("main.py", "count: int = \"bad\"\n")], "E-PY-TYPE"),
        (
            &[("main.py", "def f(x: int) -> int:\n    return x\nf(\"s\")\n")],
            "E-PY-CALL-ARGS",
        ),
        (
            &[("main.py", "def f(x: int) -> int:\n    return \"s\"\n")],
            "E-PY-RETURN-TYPE",
        ),
        (
            &[("main.py", "import nonexistent_utiny_pkg_999\n")],
            "E-PY-IMPORT-NOT-FOUND",
        ),
        (
            &[("a.py", "import b\n"), ("b.py", "import a\n")],
            "E-PY-IMPORT-CYCLE",
        ),
        (&[("main.py", "x = 1 // 0\n")], "E-PY-CONST-DIV-ZERO"),
    ];
    for (idx, (files, want)) in cases.iter().enumerate() {
        let p = TempProject::new(&format!("diag-e-{idx}"));
        let mut names = Vec::new();
        for (name, src) in *files {
            p.write(name, src);
            names.push(*name);
        }
        let input = load_input(&p, &py_manifest(&names));
        let out = sess.check(&input);
        assert!(!out.ok, "case {idx} ({want}) must fail");
        let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(
            codes.contains(want),
            "case {idx} expected {want}, got {codes:?}: {:#?}",
            out.diagnostics
        );
        if *want == "E-PY-BIND" {
            let bind = out
                .diagnostics
                .iter()
                .find(|d| d.code == "E-PY-BIND")
                .expect("E-PY-BIND diag");
            let hay = format!("{:?}", bind);
            assert!(
                hay.contains("total"),
                "E-PY-BIND should suggest `total`: {hay}"
            );
        }
    }

    // Warnings + non-warning idioms (`while True:` and `if __name__ == "__main__":`).
    let p_warn = TempProject::new("diag-w");
    let warn_src = r#"import math

def foo(unused_param: int, buf=[]) -> int:
    unused_local = 99
    if True:
        return 1
    return 2

def loop_ok() -> int:
    while True:
        return 7

if __name__ == "__main__":
    print(foo(1), loop_ok())
"#;
    p_warn.write("main.py", warn_src);
    let input = load_input(&p_warn, &py_manifest(&["main.py"]));
    let out = sess.check(&input);
    assert!(out.ok, "warnings alone should pass: {:#?}", out.diagnostics);
    let wcodes: BTreeSet<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
    for want in [
        "W-PY-UNUSED-LOCAL",
        "W-PY-UNUSED-PARAM",
        "W-PY-UNUSED-IMPORT",
        "W-PY-UNREACHABLE",
        "W-PY-CONST-CONDITION",
        "W-PY-DEFAULT-MUTABLE",
    ] {
        assert!(
            wcodes.contains(want),
            "missing warning {want}, got {wcodes:?}"
        );
    }
    let const_conds: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.code == "W-PY-CONST-CONDITION")
        .collect();
    assert_eq!(
        const_conds.len(),
        1,
        "only `if True:` should warn, not `while True:` or `if __name__ == '__main__':`: {const_conds:#?}"
    );

    // --deny-warnings rejects and publishes zero artifact.
    let deny_sess = Session::new().with_deny_warnings(true);
    let deny_exe = p_warn.path("should_not_exist.bin");
    let deny_res = deny_sess.build_native_artifact(
        &input,
        &deny_exe,
        &build_req(EmitKind::Executable, false, 0, &p_warn.path("cache")),
    );
    assert!(deny_res.is_err(), "--deny-warnings must fail build");
    assert!(
        !deny_exe.exists(),
        "must not publish artifact on --deny-warnings"
    );
}

#[test]
fn test_v2_bridge_py_02_tier1_aot_cdylib_differential() {
    let p = TempProject::new("aot-cdylib");
    let src = r#"def fib(n: int) -> int:
    if n <= 1:
        return n
    a: int = 0
    b: int = 1
    for _ in range(2, n + 1):
        tmp: int = a + b
        a = b
        b = tmp
    return b

def count_primes(limit: int) -> int:
    total: int = 0
    for n in range(2, limit):
        is_p: bool = True
        d: int = 2
        while d * d <= n:
            if n % d == 0:
                is_p = False
                break
            d += 1
        if is_p:
            total += 1
    return total

def poly_score(x: float, y: float, bonus: bool) -> float:
    base: float = (x * x - y * 0.5) / 2.0
    return base + (10.0 if bonus else -3.0)

def fdiv(a: int, b: int) -> int:
    return a // b

def fmod(a: int, b: int) -> int:
    return a % b

def tdiv(a: float, b: float) -> float:
    return a / b

def range_step(start: int, stop: int, step: int) -> int:
    acc: int = 0
    for i in range(start, stop, step):
        if i == 3:
            continue
        acc += i
    return acc

def shift_left(a: int, b: int) -> int:
    return a << b

def shift_right(a: int, b: int) -> int:
    return a >> b

def chained(x: int) -> bool:
    return 0 <= x < 10

def short_and(a: int, b: int) -> int:
    return 1 if (a != 0 and (b // a) > 2) else 0

def short_or(a: int, b: int) -> int:
    return 1 if (a == 0 or (b // a) > 2) else 0

def power_int(a: int, b: int) -> int:
    return a ** b

def power_flt(a: float, b: float) -> float:
    return a ** b

def bits_and_builtins(a: int, b: int) -> int:
    c: int = abs(a) + min(a, b) + max(a, b) + int(2.9) + int(True)
    return (c ^ (~b)) & 0xFFFF

def rec_fact(n: int) -> int:
    if n <= 1:
        return 1
    return n * rec_fact(n - 1)

def ret_none(flag: bool) -> None:
    if flag:
        return
    return None
"#;
    p.write("compute.py", src);
    let input = load_input(&p, &py_manifest(&["compute.py"]));
    let ext = py_ext_suffix();
    let so_path = p.path(&format!("compute{ext}"));
    Session::new()
        .build_native_artifact(
            &input,
            &so_path,
            &build_req(EmitKind::SharedLib, false, 2, &p.path("cache")),
        )
        .expect("build compute cdylib");
    assert!(so_path.is_file(), "shared library must exist");

    let verify_script = r#"
import importlib.util, json, math, sys
so_path = sys.argv[1]
py_path = sys.argv[2]

def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod

nat = load("compute", so_path)
ref = load("compute_ref", py_path)

for args in [(0,), (1,), (10,), (25,)]:
    assert nat.fib(*args) == ref.fib(*args), ("fib", args)
for n in [2, 20, 500]:
    assert nat.count_primes(n) == ref.count_primes(n), ("primes", n)
for args in [(3.5, 2.0, True), (-1.25, 4.0, False)]:
    assert math.isclose(nat.poly_score(*args), ref.poly_score(*args), rel_tol=1e-12), ("score", args)
for a, b in [(-7, 2), (7, -2), (-7, -2), (7, 2), (0, 5), (-8, 2)]:
    assert nat.fdiv(a, b) == ref.fdiv(a, b), ("fdiv", a, b, nat.fdiv(a, b), ref.fdiv(a, b))
    assert nat.fmod(a, b) == ref.fmod(a, b), ("fmod", a, b, nat.fmod(a, b), ref.fmod(a, b))
assert math.isclose(nat.tdiv(7.0, 2.0), ref.tdiv(7.0, 2.0))
for args in [(0, 10, 2), (10, 0, -2), (0, 6, 1), (5, 5, 1)]:
    assert nat.range_step(*args) == ref.range_step(*args), ("range_step", args)
assert nat.shift_left(3, 4) == ref.shift_left(3, 4)
assert nat.shift_left(3, 64) == 0
assert nat.shift_left(3, 100) == 0
assert nat.shift_right(-16, 2) == ref.shift_right(-16, 2)
assert nat.shift_right(-16, 64) == -1
assert nat.shift_right(16, 64) == 0
for x in [-1, 0, 5, 9, 10]:
    assert nat.chained(x) is ref.chained(x), ("chained", x)
assert nat.short_and(0, 10) == ref.short_and(0, 10) == 0
assert nat.short_and(2, 10) == ref.short_and(2, 10) == 1
assert nat.short_or(0, 10) == ref.short_or(0, 10) == 1
assert nat.short_or(2, 4) == ref.short_or(2, 4) == 0
assert nat.power_int(2, 10) == ref.power_int(2, 10)
assert nat.power_int(5, 0) == 1
assert math.isclose(nat.power_flt(2.0, 0.5), ref.power_flt(2.0, 0.5))
assert nat.bits_and_builtins(-5, 3) == ref.bits_and_builtins(-5, 3)
assert nat.rec_fact(10) == ref.rec_fact(10)
assert nat.ret_none(True) is None
assert nat.ret_none(False) is None

def expect_exc(exc_ty, fn, *args):
    try:
        fn(*args)
    except exc_ty:
        return
    raise AssertionError(f"expected {exc_ty.__name__} for {fn.__name__}{args}")

expect_exc(ZeroDivisionError, nat.fdiv, 10, 0)
expect_exc(ZeroDivisionError, nat.fmod, 10, 0)
expect_exc(ZeroDivisionError, nat.tdiv, 10.0, 0.0)
expect_exc(OverflowError, nat.fdiv, -(1 << 63), -1)
expect_exc(OverflowError, nat.fmod, -(1 << 63), -1)
expect_exc(ValueError, nat.range_step, 0, 10, 0)
expect_exc(ValueError, nat.shift_left, 1, -1)
expect_exc(ValueError, nat.shift_right, 1, -1)
expect_exc(TypeError, nat.fib, "bad")
expect_exc(TypeError, nat.fib, 1, 2)
print("PY_AOT_PARITY_OK")
"#;
    let out = Command::new("python3")
        .arg("-c")
        .arg(verify_script)
        .arg(&so_path)
        .arg(p.path("compute.py"))
        .output()
        .expect("run differential python3 check");
    assert!(
        out.status.success(),
        "differential failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("PY_AOT_PARITY_OK"));
}

#[test]
fn test_v2_bridge_py_03_bidirectional_c_python_cross_lto_and_abi() {
    // Direction 1: C main() calls Python py_compute(10) -> folds to ret i32 37.
    let p1 = TempProject::new("lto-c-calls-py");
    p1.write(
        "main.c",
        "extern long long py_compute(long long x);\nint main(void) { return (int)py_compute(10); }\n",
    );
    p1.write(
        "pymod.py",
        "def py_compute(x: int) -> int:\n    return x * 3 + 7\n",
    );
    let m1 = mixed_manifest(
        "c_app",
        r#"[{"id":"c_app","language_profile":"c","files":["main.c"]},{"id":"py_mod","language_profile":"python","files":["pymod.py"]}]"#,
    );
    let in1 = load_input(&p1, &m1);
    let ll1 = p1.path("merged.ll");
    Session::new()
        .build_native_artifact(
            &in1,
            &ll1,
            &build_req(EmitKind::LlvmIr, true, 0, &p1.path("cache")),
        )
        .expect("C->Python LTO llvm-ir");
    let ir1 = fs::read_to_string(&ll1).expect("read merged.ll");
    assert!(
        !ir1.contains("call i64 @py_compute"),
        "expected Cross-LTO to eliminate call i64 @py_compute:\n{ir1}"
    );
    assert!(
        ir1.contains("ret i32 37"),
        "expected Cross-LTO constant fold to `ret i32 37`:\n{ir1}"
    );
    let exe1 = p1.path("app.bin");
    Session::new()
        .build_native_artifact(
            &in1,
            &exe1,
            &build_req(EmitKind::Executable, true, 0, &p1.path("cache")),
        )
        .expect("C->Python LTO exe");
    let run1 = Command::new(&exe1).output().expect("run exe1");
    assert_eq!(run1.status.code(), Some(37), "exe1 exit code must be 37");

    // Direction 2: Python py_run(6) calls C c_kernel(6, 7) via `...` stub -> 47.
    let p2 = TempProject::new("lto-py-calls-c");
    p2.write(
        "c_accel.c",
        "long long c_kernel(long long a, long long b) { return a * b; }\n",
    );
    p2.write(
        "mixed_compute.py",
        "def c_kernel(a: int, b: int) -> int: ...\n\ndef py_run(x: int) -> int:\n    return c_kernel(x, 7) + 5\n",
    );
    let m2 = mixed_manifest(
        "py_mod",
        r#"[{"id":"c_mod","language_profile":"c","files":["c_accel.c"]},{"id":"py_mod","language_profile":"python","files":["mixed_compute.py"]}]"#,
    );
    let in2 = load_input(&p2, &m2);
    let ll2 = p2.path("mixed.ll");
    Session::new()
        .build_native_artifact(
            &in2,
            &ll2,
            &build_req(EmitKind::LlvmIr, true, 0, &p2.path("cache")),
        )
        .expect("Python->C LTO llvm-ir");
    let ir2 = fs::read_to_string(&ll2).expect("read mixed.ll");
    assert!(
        !ir2.contains("call i64 @c_kernel"),
        "expected Cross-LTO to inline call i64 @c_kernel:\n{ir2}"
    );
    let so2 = p2.path(&format!("mixed_compute{}", py_ext_suffix()));
    Session::new()
        .build_native_artifact(
            &in2,
            &so2,
            &build_req(EmitKind::SharedLib, true, 2, &p2.path("cache")),
        )
        .expect("Python->C LTO cdylib");
    let (rc, stdout, stderr) = run_py_check(
        &format!(
            "import importlib.util; s=importlib.util.spec_from_file_location('mixed_compute', r'{}'); m=importlib.util.module_from_spec(s); s.loader.exec_module(m); assert m.py_run(6)==47; print('OK')",
            so2.display()
        ),
        &p2.0,
    );
    assert_eq!(rc, 0, "stdout={stdout}\nstderr={stderr}");

    // Deterministic ABI header and manifest (`utiny.abi.v1`).
    let sess = Session::new();
    let hdr_a = sess.abi_header(&in1).expect("abi_header a");
    let hdr_b = sess.abi_header(&in1).expect("abi_header b");
    assert_eq!(hdr_a, hdr_b, "abi_header must be deterministic");
    assert!(
        hdr_a.contains("py_compute"),
        "abi_header missing py_compute:\n{hdr_a}"
    );
    let man_a = sess.abi_manifest(&in1).expect("abi_manifest a");
    let man_b = sess.abi_manifest(&in1).expect("abi_manifest b");
    assert_eq!(man_a, man_b, "abi_manifest must be deterministic");
    assert!(
        man_a.contains("py_compute"),
        "abi_manifest missing py_compute:\n{man_a}"
    );

    // Signature mismatch emits E-ABI-SIGNATURE-MISMATCH.
    let p_bad = TempProject::new("abi-mismatch");
    p_bad.write(
        "main.c",
        "extern double py_compute(int x);\nint main(void) { return (int)py_compute(10); }\n",
    );
    p_bad.write(
        "pymod.py",
        "def py_compute(x: int) -> int:\n    return x * 3 + 7\n",
    );
    let in_bad = load_input(&p_bad, &m1);
    let chk_bad = sess.check(&in_bad);
    assert!(!chk_bad.ok, "signature mismatch must fail");
    assert!(
        chk_bad
            .diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-SIGNATURE-MISMATCH"),
        "expected E-ABI-SIGNATURE-MISMATCH, got: {:#?}",
        chk_bad.diagnostics
    );
}

#[test]
fn test_v2_bridge_py_04_fastapi_starlette_pydantic_uvicorn_differential() {
    let p = TempProject::new("fastapi-diff");
    let compute_py = r#"def fib(n: int) -> int:
    if n <= 1:
        return n
    a: int = 0
    b: int = 1
    for _ in range(2, n + 1):
        c: int = a + b
        a = b
        b = c
    return b

def count_primes(limit: int) -> int:
    total: int = 0
    for n in range(2, limit):
        is_p: bool = True
        d: int = 2
        while d * d <= n:
            if n % d == 0:
                is_p = False
                break
            d += 1
        if is_p:
            total += 1
    return total

def score(x: float, y: float, bonus: bool) -> float:
    return (x * 2.5 + y) + (10.0 if bonus else 0.0)

def safe_div(a: int, b: int) -> int:
    return a // b
"#;
    p.write("compute.py", compute_py);
    let input = load_input(&p, &py_manifest(&["compute.py"]));
    let so_path = p.path(&format!("compute{}", py_ext_suffix()));
    Session::new()
        .build_native_artifact(
            &input,
            &so_path,
            &build_req(EmitKind::SharedLib, false, 2, &p.path("cache")),
        )
        .expect("build compute.so for fastapi");

    let harness = r#"
import importlib.util, json, socket, sys, threading, time, urllib.error, urllib.request
from fastapi import FastAPI, HTTPException
from pydantic import BaseModel
import uvicorn

so_path, py_path = sys.argv[1], sys.argv[2]

def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod

class ScoreReq(BaseModel):
    x: float
    y: float
    bonus: bool = False

def make_app(mod):
    app = FastAPI()

    @app.get("/fib/{n}")
    def get_fib(n: int):
        return {"value": mod.fib(n)}

    @app.get("/primes/{limit}")
    def get_primes(limit: int):
        return {"count": mod.count_primes(limit)}

    @app.post("/score")
    def post_score(body: ScoreReq):
        return {"score": mod.score(body.x, body.y, body.bonus)}

    @app.get("/div/{a}/{b}")
    def get_div(a: int, b: int):
        try:
            return {"q": mod.safe_div(a, b)}
        except ZeroDivisionError:
            raise HTTPException(status_code=400, detail="ZeroDivisionError")

    return app

def start_server(app):
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.bind(("127.0.0.1", 0))
    sock.listen(16)
    port = sock.getsockname()[1]
    cfg = uvicorn.Config(app, log_level="critical", lifespan="off")
    srv = uvicorn.Server(cfg)
    t = threading.Thread(target=srv.run, kwargs={"sockets": [sock]}, daemon=True)
    t.start()
    while not srv.started:
        time.sleep(0.01)
    return srv, t, port

def req(port, method, path, payload=None):
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    headers = {"Content-Type": "application/json"} if data is not None else {}
    r = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(r, timeout=10) as resp:
            return resp.status, resp.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()

nat_srv, nat_t, nat_port = start_server(make_app(load("compute", so_path)))
ref_srv, ref_t, ref_port = start_server(make_app(load("compute_ref", py_path)))
try:
    cases = [
        ("GET", "/fib/25", None, 200),
        ("GET", "/primes/2000", None, 200),
        ("POST", "/score", {"x": 4.0, "y": 1.5, "bonus": True}, 200),
        ("GET", "/div/10/0", None, 400),
        ("POST", "/score", {"x": "not-a-float", "y": 1.0}, 422),
    ]
    for method, path, payload, expect_status in cases:
        s_nat, b_nat = req(nat_port, method, path, payload)
        s_ref, b_ref = req(ref_port, method, path, payload)
        assert s_nat == expect_status == s_ref, (path, s_nat, s_ref, expect_status)
        assert b_nat == b_ref, (path, b_nat, b_ref)
    print("FASTAPI_DIFF_OK")
finally:
    nat_srv.should_exit = True
    ref_srv.should_exit = True
    nat_t.join(timeout=5)
    ref_t.join(timeout=5)
"#;
    let out = Command::new("python3")
        .arg("-c")
        .arg(harness)
        .arg(&so_path)
        .arg(p.path("compute.py"))
        .output()
        .expect("run fastapi differential");
    assert!(
        out.status.success(),
        "FastAPI diff failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("FASTAPI_DIFF_OK"));
}

#[test]
fn test_v2_bridge_py_05_standalone_exe_dynamic_python() {
    let p = TempProject::new("standalone-exe");
    p.write(
        "helper.py",
        r#"def make_adder(k):
    def add(x):
        return x + k
    return add

def squares(n):
    for i in range(n):
        yield i * i
"#,
    );
    p.write(
        "main.py",
        r#"import collections, json, os, re, sys
from helper import make_adder, squares

class Box:
    def __init__(self, v):
        self.v = v

add10 = make_adder(10)
c = collections.Counter(re.findall(r"[a-z]+", "alpha beta alpha gamma"))
b = Box(add10(sum(squares(5))))
payload = {"box": b.v, "alpha": c["alpha"], "sep": os.sep, "n": len(c)}
print(json.dumps(payload, sort_keys=True))
sys.exit(0)
"#,
    );
    let input = load_input(&p, &py_manifest(&["helper.py", "main.py"]));
    let py_ref = Command::new("python3")
        .arg(p.path("main.py"))
        .current_dir(&p.0)
        .output()
        .expect("run ref python3");
    assert!(py_ref.status.success());

    let exe = p.path("app.bin");
    Session::new()
        .build_native_artifact(
            &input,
            &exe,
            &build_req(EmitKind::Executable, false, 0, &p.path("cache")),
        )
        .expect("build standalone python exe");

    // Delete original sources to prove embedding works offline.
    fs::remove_file(p.path("helper.py")).expect("remove helper.py");
    fs::remove_file(p.path("main.py")).expect("remove main.py");

    let nat = Command::new(&exe).output().expect("run standalone exe");
    assert_eq!(nat.status.code(), py_ref.status.code());
    assert_eq!(nat.stdout, py_ref.stdout);
}

#[test]
fn test_v2_bridge_py_06_fail_closed_aot_boundary() {
    let sess = Session::new();

    // 1. Non-scalar def in cdylib -> E-PY-AOT-UNSUPPORTED.
    let p1 = TempProject::new("fail-nonscalar");
    p1.write(
        "mod_ok.py",
        "def f(xs: list[int]) -> int:\n    return len(xs)\n",
    );
    let in1 = load_input(&p1, &py_manifest(&["mod_ok.py"]));
    let out1 = p1.path("mod_ok.so");
    let err1 = sess
        .build_native_artifact(
            &in1,
            &out1,
            &build_req(EmitKind::SharedLib, false, 0, &p1.path("c")),
        )
        .expect_err("non-scalar def must fail AOT cdylib");
    assert!(
        err1.diagnostics
            .iter()
            .any(|d| d.code == "E-PY-AOT-UNSUPPORTED"),
        "{err1:#?}"
    );
    assert!(!out1.exists());

    // 2. Invalid module stem -> E-PY-ABI-UNSUPPORTED.
    let p2 = TempProject::new("fail-stem");
    p2.write(
        "bad-name.py",
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    );
    let in2 = load_input(&p2, &py_manifest(&["bad-name.py"]));
    let out2 = p2.path("bad.so");
    let err2 = sess
        .build_native_artifact(
            &in2,
            &out2,
            &build_req(EmitKind::SharedLib, false, 0, &p2.path("c")),
        )
        .expect_err("invalid stem must fail");
    assert!(
        err2.diagnostics
            .iter()
            .any(|d| d.code == "E-PY-ABI-UNSUPPORTED"),
        "{err2:#?}"
    );
    assert!(!out2.exists());

    // 3. PyInit_<mod> collision -> E-PY-ABI-UNSUPPORTED.
    let p3 = TempProject::new("fail-pyinit");
    p3.write("demo.py", "def PyInit_demo() -> int:\n    return 1\n");
    let in3 = load_input(&p3, &py_manifest(&["demo.py"]));
    let out3 = p3.path("demo.so");
    let err3 = sess
        .build_native_artifact(
            &in3,
            &out3,
            &build_req(EmitKind::SharedLib, false, 0, &p3.path("c")),
        )
        .expect_err("PyInit collision must fail");
    assert!(
        err3.diagnostics
            .iter()
            .any(|d| d.code == "E-PY-ABI-UNSUPPORTED"),
        "{err3:#?}"
    );
    assert!(!out3.exists());

    // 4. Zero functions in cdylib -> E-PY-ABI-UNSUPPORTED.
    let p4 = TempProject::new("fail-empty");
    p4.write("empty.py", "\"\"\"just a docstring\"\"\"\n");
    let in4 = load_input(&p4, &py_manifest(&["empty.py"]));
    let out4 = p4.path("empty.so");
    let err4 = sess
        .build_native_artifact(
            &in4,
            &out4,
            &build_req(EmitKind::SharedLib, false, 0, &p4.path("c")),
        )
        .expect_err("empty cdylib must fail");
    assert!(
        err4.diagnostics
            .iter()
            .any(|d| d.code == "E-PY-ABI-UNSUPPORTED"),
        "{err4:#?}"
    );
    assert!(!out4.exists());

    // 5. wasm32 target -> E-PY-ABI-UNSUPPORTED.
    let p5 = TempProject::new("fail-wasm");
    p5.write(
        "ok.py",
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    );
    let in5 = load_input(&p5, &py_manifest(&["ok.py"]));
    let out5 = p5.path("ok.wasm");
    let mut req5 = build_req(EmitKind::SharedLib, false, 0, &p5.path("c"));
    req5.target_triple = Some("wasm32-unknown-unknown".to_owned());
    let err5 = sess
        .build_native_artifact(&in5, &out5, &req5)
        .expect_err("wasm32 target must fail");
    assert!(
        err5.diagnostics
            .iter()
            .any(|d| d.code == "E-PY-ABI-UNSUPPORTED"),
        "{err5:#?}"
    );
    assert!(!out5.exists());

    // 6. Mismatched host triple -> E-ABI-TARGET-UNSUPPORTED.
    let p6 = TempProject::new("fail-triple");
    p6.write(
        "ok.py",
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    );
    let in6 = load_input(&p6, &py_manifest(&["ok.py"]));
    let out6 = p6.path("ok.so");
    let mut req6 = build_req(EmitKind::SharedLib, false, 0, &p6.path("c"));
    let other_triple = if HOST_TRIPLE.starts_with("x86_64") {
        "aarch64-unknown-linux-gnu"
    } else {
        "x86_64-unknown-linux-gnu"
    };
    req6.target_triple = Some(other_triple.to_owned());
    let err6 = sess
        .build_native_artifact(&in6, &out6, &req6)
        .expect_err("cross-arch host libpython must fail");
    assert!(
        err6.diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-TARGET-UNSUPPORTED"),
        "{err6:#?}"
    );
    assert!(!out6.exists());
}

#[test]
fn test_v2_bridge_py_07_graph_parallel_and_cache_warning_parity() {
    let p = TempProject::new("graph-par");
    p.write("pkg/__init__.py", "from .util import inc\n");
    p.write("pkg/util.py", "def inc(x: int) -> int:\n    return x + 1\n");
    p.write(
        "main.py",
        "import json\nfrom pkg import inc\n\ndef run() -> int:\n    dead = 1\n    return inc(41)\n\nprint(run())\n",
    );
    let input = load_input(
        &p,
        &py_manifest(&["pkg/__init__.py", "pkg/util.py", "main.py"]),
    );
    let g1 = Session::new().graph(&input).expect("graph 1");
    let g2 = Session::new().graph(&input).expect("graph 2");
    assert_eq!(g1.nodes, g2.nodes, "graph nodes must be deterministic");
    assert_eq!(g1.edges, g2.edges, "graph edges must be deterministic");
    assert!(
        g1.nodes.iter().any(|n| n.id == "py_import:json"),
        "expected external py_import:json node: {:?}",
        g1.nodes
    );
    assert!(
        g1.edges
            .iter()
            .any(|e| e.from == "file:main.py" && e.to == "file:pkg/__init__.py"),
        "expected edge main.py -> pkg/__init__.py: {:?}",
        g1.edges
    );

    let cache = p.path("cache");
    let s1 = Session::with_cache_dir(cache.clone()).with_jobs(1);
    let s4 = Session::with_cache_dir(cache).with_jobs(4);
    let c1 = s1.check(&input);
    let c4 = s4.check(&input);
    let c_cached = s1.check(&input);
    assert_eq!(
        c1.diagnostics, c4.diagnostics,
        "--jobs 1 vs --jobs 4 must match"
    );
    assert_eq!(
        c1.diagnostics, c_cached.diagnostics,
        "cached re-check must preserve warnings"
    );
    assert!(
        c1.diagnostics.iter().any(|d| d.code == "W-PY-UNUSED-LOCAL"),
        "expected W-PY-UNUSED-LOCAL: {:?}",
        c1.diagnostics
    );
}

fn utiny_cli_bin() -> PathBuf {
    let exe = std::env::current_exe().expect("current_exe");
    let profile_dir = exe
        .ancestors()
        .find(|d| d.file_name().is_some_and(|n| n == "deps" || n == "build"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug"));
    let bin = profile_dir.join(if cfg!(windows) { "utiny.exe" } else { "utiny" });
    if !bin.is_file() {
        let status = Command::new("cargo")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("CARGO_INCREMENTAL", "0")
            .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
            .status()
            .expect("build utiny cli");
        assert!(status.success(), "failed to build utiny cli");
    }
    bin
}

#[test]
fn test_v2_bridge_py_08_pure_compiler_cli_contract() {
    let bin = utiny_cli_bin();
    let p = TempProject::new("cli-contract");
    p.write("main.py", "def f() -> int:\n    abc = 1\n    return abd\n");
    let manifest = p.write("project.json", &py_manifest(&["main.py"]));

    let chk = Command::new(&bin)
        .args(["check", "--manifest"])
        .arg(&manifest)
        .args(["--error-format", "json"])
        .output()
        .expect("run utiny check");
    assert!(
        !chk.status.success(),
        "utiny check must fail on undefined name"
    );
    let chk_err = String::from_utf8(chk.stderr).expect("utf8 stderr");
    let lines: Vec<&str> = chk_err.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(!lines.is_empty(), "expected NDJSON diagnostic line");
    let mut saw_bind = false;
    for line in lines {
        let obj: serde_json::Value = serde_json::from_str(line).expect("valid NDJSON object");
        assert!(
            obj.is_object(),
            "diagnostic JSON line must be object: {line}"
        );
        if obj.get("code").and_then(|v| v.as_str()) == Some("E-PY-BIND") {
            saw_bind = true;
        }
        for banned in ["agent", "mcp", "tool_call", "next_action"] {
            assert!(
                obj.get(banned).is_none(),
                "unexpected agent field `{banned}` in {line}"
            );
        }
    }
    assert!(saw_bind, "expected E-PY-BIND in NDJSON: {chk_err}");

    let exp = Command::new(&bin)
        .args(["--explain", "E-PY-BIND"])
        .output()
        .expect("run utiny --explain");
    assert!(
        exp.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&exp.stderr)
    );
    let exp_out = String::from_utf8_lossy(&exp.stdout);
    assert!(exp_out.contains("E-PY-BIND"), "explain stdout: {exp_out}");

    p.write("ok.py", "print(123)\n");
    let ok_manifest = p.write("ok.json", &py_manifest(&["ok.py"]));
    let grp = Command::new(&bin)
        .args(["graph", "--manifest"])
        .arg(&ok_manifest)
        .args(["--format", "json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run utiny graph");
    assert!(
        grp.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&grp.stderr)
    );

    let exe = p.path("ok.bin");
    let bld = Command::new(&bin)
        .args(["build", "--manifest"])
        .arg(&ok_manifest)
        .args(["--emit", "exe", "--out"])
        .arg(&exe)
        .output()
        .expect("run utiny build");
    assert!(
        bld.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&bld.stderr)
    );
    let run = Command::new(&exe).output().expect("run built exe");
    assert_eq!(String::from_utf8_lossy(&run.stdout), "123\n");
}

#[test]
fn test_v2_bridge_py_09_audit_regressions() {
    let sess = Session::new();
    let ext = py_ext_suffix();

    // --- P0-1: non-int existing loop variable must fail closed (zero misaligned store/load) ---
    for (tag, src) in [
        (
            "p0-bool-loop",
            "def bad(i: bool) -> int:\n    for i in range(5):\n        pass\n    return i\n",
        ),
        (
            "p0-float-loop",
            "def bad() -> int:\n    i: float = 1.5\n    for i in range(3):\n        pass\n    return int(i)\n",
        ),
        (
            "p0-bool-empty-loop",
            "def bad() -> int:\n    i: bool = True\n    for i in range(0):\n        pass\n    return 1 if i else 0\n",
        ),
    ] {
        let p = TempProject::new(tag);
        p.write("m.py", src);
        let input = load_input(&p, &py_manifest(&["m.py"]));
        let out = p.path(&format!("m{ext}"));
        let err = sess
            .build_native_artifact(
                &input,
                &out,
                &build_req(EmitKind::SharedLib, false, 0, &p.path("c")),
            )
            .expect_err("non-int existing loop variable must fail");
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.code == "E-PY-AOT-UNSUPPORTED"),
            "{tag} expected E-PY-AOT-UNSUPPORTED, got {err:#?}"
        );
        assert!(!out.exists());
    }

    // --- P1-6: reserved `__utiny_py*` and `PyInit_*` prefixes rejected with E-PY-ABI-UNSUPPORTED ---
}

#[test]
fn test_v2_bridge_py_10_reserved_prefixes_and_int_only_ops() {
    let sess = Session::new();
    let ext = py_ext_suffix();

    for (tag, src) in [
        (
            "p1-6-impl-prefix",
            "def __utiny_py_impl_foo(x: int) -> int:\n    return x\n",
        ),
        (
            "p1-6-wrap-prefix",
            "def __utiny_pywrap_bar(x: int) -> int:\n    return x\n",
        ),
        (
            "p1-6-pyinit-other",
            "def PyInit_other() -> int:\n    return 1\n",
        ),
    ] {
        let p = TempProject::new(tag);
        p.write("demo.py", src);
        let input = load_input(&p, &py_manifest(&["demo.py"]));
        let out = p.path(&format!("demo{ext}"));
        let err = sess
            .build_native_artifact(
                &input,
                &out,
                &build_req(EmitKind::SharedLib, false, 0, &p.path("c")),
            )
            .expect_err("reserved prefix must fail");
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.code == "E-PY-ABI-UNSUPPORTED"),
            "{tag} expected E-PY-ABI-UNSUPPORTED, got {err:#?}"
        );
        assert!(!out.exists());
    }

    // --- P2-5: float/non-int implicit coercion rejected in range(), shifts, bitwise ---
    for (tag, src) in [
        (
            "p2-5-range-flt",
            "def bad(x: float) -> int:\n    s: int = 0\n    for i in range(x):\n        s += i\n    return s\n",
        ),
        (
            "p2-5-lshift-flt",
            "def bad(x: float) -> int:\n    return x << 1\n",
        ),
        (
            "p2-5-bitand-flt",
            "def bad(x: float) -> int:\n    return x & 1\n",
        ),
        (
            "p2-5-invert-flt",
            "def bad(x: float) -> int:\n    return ~x\n",
        ),
    ] {
        let p = TempProject::new(tag);
        p.write("m.py", src);
        let input = load_input(&p, &py_manifest(&["m.py"]));
        let out = p.path(&format!("m{ext}"));
        let err = sess
            .build_native_artifact(
                &input,
                &out,
                &build_req(EmitKind::SharedLib, false, 0, &p.path("c")),
            )
            .expect_err("float in int-only op must fail");
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.code == "E-PY-AOT-UNSUPPORTED"),
            "{tag} expected E-PY-AOT-UNSUPPORTED, got {err:#?}"
        );
        assert!(!out.exists());
    }
}

#[test]
fn test_v2_bridge_py_11_aot_semantics_parity() {
    let sess = Session::new();
    let ext = py_ext_suffix();

    // --- Combined AOT cdylib runtime parity for P1-1, P1-2, P1-3, P1-4, P2-1, P2-2, P2-3, P2-4 ---
    let p_aot = TempProject::new("audit-aot");
    let aot_src = r#"def while_else_norm(n: int) -> int:
    i: int = 0
    while i < n:
        i += 1
    else:
        return i + 100
    return -1

def while_else_break(n: int, stop: int) -> int:
    i: int = 0
    res: int = 0
    while i < n:
        if i == stop:
            res = i
            break
        i += 1
    else:
        res = 999
    return res

def for_else_norm(n: int) -> int:
    acc: int = 0
    for i in range(n):
        acc += i
    else:
        acc += 1000
    return acc

def for_else_break(n: int, stop: int) -> int:
    last: int = -1
    for i in range(n):
        last = i
        if i == stop:
            break
    else:
        last = 999
    return last

def for_post_val_step(stop: int, step: int) -> int:
    i: int = 99
    for i in range(0, stop, step):
        pass
    return i

def for_empty_keeps_prior() -> int:
    i: int = 99
    for i in range(0):
        pass
    return i

def for_overflow_pos() -> int:
    s: int = 0
    last: int = 0
    for i in range(9223372036854775805, 9223372036854775807, 5):
        s += 1
        last = i
    return last - 9223372036854775800 + s * 10

def for_overflow_neg_min_step() -> int:
    s: int = 0
    last: int = 0
    for i in range(9223372036854775807, -9223372036854775808, -9223372036854775808):
        s += 1
        last = i
    return s * 100 + last

def boolop_true_and_int(a: bool, b: int) -> int:
    return a and b

def boolop_false_or_int(a: bool, b: int) -> int:
    return a or b

def boolop_int_or_flt(a: int, b: float) -> float:
    return a or b

def boolop_bool_and_flt(a: bool, b: float) -> float:
    return a and b

def flt_truthy(x: float) -> bool:
    return bool(x)

def ann_none() -> int:
    x: None = None
    return 7

def ret_none_helper() -> None:
    return None

def ret_none_calls_side() -> None:
    return ret_none_helper()

def flt_pow(a: float, b: float) -> float:
    return a ** b

def flt_min(a: float, b: float) -> float:
    return min(a, b)

def flt_max(a: float, b: float) -> float:
    return max(a, b)

def i64_min_lit() -> int:
    return -9223372036854775808
"#;
    p_aot.write("audit_mod.py", aot_src);
    let in_aot = load_input(&p_aot, &py_manifest(&["audit_mod.py"]));
    let so_aot = p_aot.path(&format!("audit_mod{ext}"));
    sess.build_native_artifact(
        &in_aot,
        &so_aot,
        &build_req(EmitKind::SharedLib, false, 2, &p_aot.path("c")),
    )
    .expect("build audit_mod cdylib");

    let script = r#"
import importlib.util, math, sys
so_path, py_path = sys.argv[1], sys.argv[2]
def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod
nat = load("audit_mod", so_path)
ref = load("audit_ref", py_path)

assert nat.while_else_norm(5) == ref.while_else_norm(5) == 105
assert nat.while_else_break(5, 3) == ref.while_else_break(5, 3) == 3
assert nat.while_else_break(5, 9) == ref.while_else_break(5, 9) == 999
assert nat.for_else_norm(5) == ref.for_else_norm(5) == 1010
assert nat.for_else_break(5, 2) == ref.for_else_break(5, 2) == 2
assert nat.for_else_break(5, 9) == ref.for_else_break(5, 9) == 999
assert nat.for_post_val_step(5, 1) == ref.for_post_val_step(5, 1) == 4
assert nat.for_post_val_step(10, 3) == ref.for_post_val_step(10, 3) == 9
assert nat.for_empty_keeps_prior() == ref.for_empty_keeps_prior() == 99
assert nat.for_overflow_pos() == ref.for_overflow_pos() == 15
assert nat.for_overflow_neg_min_step() == ref.for_overflow_neg_min_step() == 199
assert nat.boolop_true_and_int(True, 42) == 42
assert nat.boolop_false_or_int(False, 42) == 42
assert math.isclose(nat.boolop_int_or_flt(0, 3.5), 3.5)
assert math.isclose(nat.boolop_bool_and_flt(True, 0.5), 0.5)
nan = float("nan")
assert nat.flt_truthy(nan) is True
assert nat.flt_truthy(0.0) is False
assert nat.ann_none() == 7
assert nat.ret_none_calls_side() is None
assert math.isnan(nat.flt_min(nan, 1.0))
assert nat.flt_min(1.0, nan) == 1.0
assert math.isnan(nat.flt_max(nan, 1.0))
assert nat.flt_max(1.0, nan) == 1.0
assert nat.i64_min_lit() == -(1 << 63)
try:
    nat.flt_pow(0.0, -1.0)
    raise AssertionError("expected ZeroDivisionError for 0.0 ** -1.0")
except ZeroDivisionError:
    pass
print("AUDIT_AOT_OK")
"#;
    let out = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(&so_aot)
        .arg(p_aot.path("audit_mod.py"))
        .output()
        .expect("run audit_mod differential");
    assert!(
        out.status.success(),
        "audit_mod diff failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("AUDIT_AOT_OK"));
}

#[test]
fn test_v2_bridge_py_12_argv_discovery_and_bigint() {
    let sess = Session::new();

    // --- P1-5: standalone exe forwards sys.argv[1:] and preserves sys.exit(42) ---
    let p_exe = TempProject::new("p1-5-argv");
    p_exe.write(
        "main.py",
        "import json, sys\nprint(json.dumps(sys.argv[1:]))\nsys.exit(42)\n",
    );
    let in_exe = load_input(&p_exe, &py_manifest(&["main.py"]));
    let exe_bin = p_exe.path("argv_app.bin");
    sess.build_native_artifact(
        &in_exe,
        &exe_bin,
        &build_req(EmitKind::Executable, false, 0, &p_exe.path("c")),
    )
    .expect("build argv_app");
    let run_exe = Command::new(&exe_bin)
        .args(["alpha", "beta gamma", "123"])
        .output()
        .expect("run argv_app");
    assert_eq!(
        run_exe.status.code(),
        Some(42),
        "must preserve sys.exit(42)"
    );
    assert_eq!(
        String::from_utf8_lossy(&run_exe.stdout),
        "[\"alpha\", \"beta gamma\", \"123\"]\n"
    );

    // --- P2-10: WorkspaceDiscoverer handles `from importlib import util` and multiline `#` comments ---
    let p_disc = TempProject::new("p2-10-disc");
    p_disc.write("pkg/__init__.py", "");
    p_disc.write("pkg/alpha.py", "X = 1\n");
    p_disc.write("pkg/beta.py", "Y = 2\n");
    p_disc.write(
        "main.py",
        "from importlib import util\nfrom pkg import (\n    alpha,  # first comment\n    beta,   # second comment\n)\nprint(util, alpha.X, beta.Y)\n",
    );
    let in_disc = load_input(
        &p_disc,
        &py_manifest(&["pkg/__init__.py", "pkg/alpha.py", "pkg/beta.py", "main.py"]),
    );
    let graph = sess.graph(&in_disc).expect("graph for P2-10");
    assert!(
        graph.nodes.iter().any(|n| n.id == "py_import:importlib"),
        "expected py_import:importlib node, got: {:?}",
        graph.nodes
    );
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.from == "file:main.py" && e.to == "file:pkg/__init__.py"),
        "expected edge main.py -> pkg/__init__.py with multiline comment, got: {:?}",
        graph.edges
    );

    // --- P2-12: >4300-digit hex int literal does not crash AST bridge ---
    let p_big = TempProject::new("p2-12-bigint");
    let big_src = format!("BIG = 0x{}\nprint(BIG.bit_length())\n", "f".repeat(4000));
    p_big.write("main.py", &big_src);
    let in_big = load_input(&p_big, &py_manifest(&["main.py"]));
    let chk_big = sess.check(&in_big);
    assert!(
        chk_big.ok,
        ">4300-digit hex int literal must not crash AST bridge: {:#?}",
        chk_big.diagnostics
    );
}

#[test]
fn test_v2_w4_py_ssa_01_math_pow_and_nested_hotpath_parity() {
    let sess = Session::new();
    let ext = py_ext_suffix();

    let p = TempProject::new("w4-py-ssa-math");
    let src = r#"import math

def hyp_helper(a: float, b: float) -> float:
    return math.sqrt(pow(a, 2.0) + pow(b, 2.0))

def math_bundle(x: float, y: float) -> float:
    return math.fabs(math.sin(x)) + math.cos(y) + hyp_helper(x, y)

def math_floor_ceil(x: float) -> int:
    return math.floor(x) + math.ceil(x)

def math_floor_only(x: float) -> int:
    return math.floor(x)

def math_ceil_only(x: float) -> int:
    return math.ceil(x)

def math_floor_const_oob() -> int:
    return math.floor(1e20)

def math_floor_int(n: int) -> int:
    return math.floor(n) + math.ceil(n)

def math_sqrt_checked(x: float) -> float:
    return math.sqrt(x)

def pow_int_fn(a: int, b: int) -> int:
    return pow(a, b)

def pow_flt_fn(a: float, b: float) -> float:
    return pow(a, b)
"#;
    p.write("math_hot.py", src);
    let input = load_input(&p, &py_manifest(&["math_hot.py"]));

    // 1. Verify Tier-1 SSA IR v3 emits exported functions calling libm directly (not CPython fallback).
    let ll_path = p.path("math_hot.ll");
    sess.build_native_artifact(
        &input,
        &ll_path,
        &build_req(EmitKind::LlvmIr, false, 0, &p.path("c-ll")),
    )
    .expect("emit LLVM IR for Python math hot path");
    let ir = fs::read_to_string(&ll_path).expect("read emitted .ll");
    for sym in [
        "define ",
        "@math_bundle",
        "@math_floor_ceil",
        "@math_floor_only",
        "@math_ceil_only",
        "@math_floor_const_oob",
        "@math_sqrt_checked",
        "@pow_int_fn",
        "@pow_flt_fn",
        "@sqrt",
        "@floor",
        "@ceil",
        "@fabs",
        "@sin",
        "@cos",
        "@pow",
    ] {
        assert!(
            ir.contains(sym),
            "expected `{sym}` in emitted SSA LLVM IR:\n{ir}"
        );
    }

    // 2. Build CPython extension cdylib and verify exact parity vs host python3.
    let so_path = p.path(&format!("math_hot{ext}"));
    sess.build_native_artifact(
        &input,
        &so_path,
        &build_req(EmitKind::SharedLib, false, 2, &p.path("c-so")),
    )
    .expect("build math_hot cdylib");

    let script = r#"
import importlib.util, math, sys
so_path, py_path = sys.argv[1], sys.argv[2]
def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod
nat = load("math_hot", so_path)
ref = load("math_hot_ref", py_path)

for x, y in [(0.0, 0.0), (3.0, 4.0), (-3.0, 4.0), (1.25, -2.75), (-0.5, -1.5)]:
    got = nat.math_bundle(x, y)
    exp = ref.math_bundle(x, y)
    assert math.isclose(got, exp, rel_tol=1e-12, abs_tol=1e-12), (x, y, got, exp)

for x in [-3.7, -3.0, -0.0, 0.0, 0.1, 2.3, 4.0]:
    g = nat.math_floor_ceil(x)
    e = ref.math_floor_ceil(x)
    assert type(g) is int and g == e, (x, type(g), g, e)

assert nat.math_floor_only(-9223372036854775808.0) == -9223372036854775808
assert nat.math_ceil_only(-9223372036854775808.0) == -9223372036854775808
assert nat.math_floor_only(9223372036854774784.0) == 9223372036854774784
assert nat.math_ceil_only(9223372036854774784.0) == 9223372036854774784

for fn in (nat.math_floor_only, nat.math_ceil_only):
    try:
        fn(float("nan"))
        raise AssertionError(f"{fn} on NaN must raise ValueError")
    except ValueError:
        pass
    for bad in (float("inf"), float("-inf"), 1e20, -1e20, 9223372036854775808.0, -9223372036854777856.0):
        try:
            fn(bad)
            raise AssertionError(f"{fn}({bad}) must raise OverflowError")
        except OverflowError as exc:
            assert "division" not in str(exc) and "numeric overflow" in str(exc), str(exc)

try:
    nat.math_floor_const_oob()
    raise AssertionError("math.floor(1e20) must raise OverflowError")
except OverflowError as exc:
    assert "division" not in str(exc) and "numeric overflow" in str(exc), str(exc)

assert nat.math_floor_int(-7) == ref.math_floor_int(-7) == -14
assert math.isclose(nat.math_sqrt_checked(0.0), 0.0)
assert math.isnan(nat.math_sqrt_checked(float("nan")))
assert math.isclose(nat.math_sqrt_checked(9.0), 3.0)

try:
    nat.math_sqrt_checked(-1.0)
    raise AssertionError("math.sqrt(-1.0) must raise ValueError")
except ValueError:
    pass

for a, b in [(2, 0), (2, 10), (-3, 3), (0, 0)]:
    g = nat.pow_int_fn(a, b)
    e = ref.pow_int_fn(a, b)
    assert type(g) is int and g == e, (a, b, g, e)

for a, b in [(2.0, 3.0), (2.0, -1.0), (9.0, 0.5)]:
    g = nat.pow_flt_fn(a, b)
    e = ref.pow_flt_fn(a, b)
    assert math.isclose(g, e, rel_tol=1e-12, abs_tol=1e-12), (a, b, g, e)

try:
    nat.pow_flt_fn(0.0, -1.0)
    raise AssertionError("pow(0.0, -1.0) must raise ZeroDivisionError")
except ZeroDivisionError:
    pass

print("W4_PY_SSA_OK")
"#;
    let out = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(&so_path)
        .arg(p.path("math_hot.py"))
        .output()
        .expect("run python3 parity");
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("W4_PY_SSA_OK"),
        "parity failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    // 3. Shadowing and missing `import math` must NOT miscompile as stdlib math.*.
    for (tag, bad_src) in [
        (
            "shadow-param",
            "import math\ndef f(x: float, math: float) -> float:\n    return math.sqrt(x)\n",
        ),
        (
            "shadow-local",
            "import math\ndef f(x: float) -> float:\n    y: float = math.sqrt(x)\n    math: float = 1.0\n    return y + math\n",
        ),
        (
            "no-import",
            "def f(x: float) -> float:\n    return math.sqrt(x)\n",
        ),
    ] {
        let pb = TempProject::new(&format!("w4-py-{tag}"));
        pb.write("bad.py", bad_src);
        let bi = load_input(&pb, &py_manifest(&["bad.py"]));
        let out_so = pb.path(&format!("bad{ext}"));
        let res = sess.build_native_artifact(
            &bi,
            &out_so,
            &build_req(EmitKind::SharedLib, false, 0, &pb.path("c")),
        );
        assert!(
            res.is_err() && !out_so.exists(),
            "{tag} must fail closed instead of miscompiling as stdlib math.*"
        );
    }
}

#[test]
fn test_v2_w5_py_int_01_float_to_int_safe_range_guard() {
    let sess = Session::new();
    let ext = py_ext_suffix();
    let p = TempProject::new("w5-py-int-guard");
    let src = r#"def to_int(x: float) -> int:
    return int(x)

def to_int_ret(x: float) -> int:
    return x

def to_int_ann(x: float) -> int:
    y: int = x
    return y

def f_boolop(flag: bool, x: float) -> int:
    return flag or x

def f_aug(x: float) -> int:
    a: int = 0
    a += x
    return a

def f_rebind(x: float) -> int:
    y = 1
    y = x
    return 0

def f_for(x: float) -> int:
    for i in range(1):
        i = x
    return 0

def f_aug_lit(a: int) -> int:
    a += 1.0
    return a

def f_aug_div(a: int) -> int:
    a /= 2
    return a

def f_aug_div_one(a: int) -> int:
    a /= 1
    return a
"#;
    p.write("int_guard.py", src);
    let input = load_input(&p, &py_manifest(&["int_guard.py"]));
    let so_path = p.path(&format!("int_guard{ext}"));
    sess.build_native_artifact(
        &input,
        &so_path,
        &build_req(EmitKind::SharedLib, false, 2, &p.path("c-so")),
    )
    .expect("build int_guard cdylib");

    let script = r#"
import importlib.util, sys
so_path = sys.argv[1]
spec = importlib.util.spec_from_file_location("int_guard", so_path)
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

for fn_name in ("to_int", "to_int_ret", "to_int_ann"):
    fn = getattr(mod, fn_name)
    try:
        fn(float("nan"))
        raise AssertionError(f"{fn_name}(nan) must raise ValueError")
    except ValueError:
        pass
    for bad in (float("inf"), float("-inf"), 1e20, -1e20, 9223372036854775808.0, -9223372036854777856.0):
        try:
            fn(bad)
            raise AssertionError(f"{fn_name}({bad}) must raise OverflowError")
        except OverflowError as exc:
            assert "numeric overflow" in str(exc), f"{fn_name}({bad}): {exc}"
    assert fn(-9223372036854775808.0) == -9223372036854775808
    assert fn(9223372036854774784.0) == 9223372036854774784
    assert fn(-3.9) == -3
    assert fn(3.9) == 3

assert mod.f_boolop(False, 3.9) == 3
assert mod.f_boolop(True, 3.9) == 1
for bad_call in (
    lambda: mod.f_boolop(False, float("nan")),
    lambda: mod.f_aug(float("nan")),
    lambda: mod.f_rebind(float("nan")),
    lambda: mod.f_for(float("nan")),
):
    try:
        bad_call()
        raise AssertionError("expected ValueError on nan")
    except ValueError:
        pass
for bad_call in (
    lambda: mod.f_boolop(False, 1e20),
    lambda: mod.f_aug(1e20),
    lambda: mod.f_rebind(1e20),
    lambda: mod.f_for(1e20),
    lambda: mod.f_aug_lit(9223372036854775807),
    lambda: mod.f_aug_div_one(9223372036854775807),
):
    try:
        bad_call()
        raise AssertionError("expected OverflowError")
    except OverflowError:
        pass
assert mod.f_aug(3.9) == 3
assert mod.f_aug_lit(41) == 42
assert mod.f_aug_div(5) == 2
assert mod.f_aug_div_one(7) == 7
assert mod.f_rebind(3.5) == 0
assert mod.f_for(3.5) == 0

print("W5_PY_INT_OK")
"#;
    let out = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(&so_path)
        .output()
        .expect("run python3 int_guard check");
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("W5_PY_INT_OK"),
        "int(float) guard check failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn test_v2_w5_5d_pyast_01_match_call_sig_annotations_and_stmts() {
    let sess = Session::new();
    let p = TempProject::new("w5d-pyast");

    let good_src = r#"from __future__ import annotations
from typing import Optional, Union, Callable, TYPE_CHECKING, overload
import json as _json_alias
from math import sqrt as _sqrt

__all__ = ["matcher", "use_features", "stub_pass", "stub_ellipsis", "stub_nie"]

type Pair[T] = tuple[T, T]

if TYPE_CHECKING:
    import nonexistent_tc_only

class Box:
    def __init__(self, x: int, y: str = "ok") -> None:
        self.x = x
        self.y = y

def matcher(obj: object, lst: list[int], d: dict[str, int], s: set[str], t: tuple[int, str], b: bytes, cb: Callable[[int], int]) -> int:
    _ = (lst, d, s, t, b, cb, _json_alias, _sqrt)
    res: int = 0
    match obj:
        case [first, *rest] if first > 0:
            res = first + len(rest)
        case {"k": val, **extra}:
            res = val + len(extra)
        case Box(bx, y=by):
            res = bx + len(by)
        case 1 | 2 as num:
            res = num
        case other:
            res = 0 if other is None else 1
    return res

def sig_target(a: int, /, b: str, c: float = 1.0, *, d: bool, e: Optional[int] = None) -> Union[int, str]:
    _ = (a, b, c, d, e)
    return 1

@overload
def ov(x: int) -> int: ...
@overload
def ov(x: str) -> str: ...
def ov(x: int | str) -> int | str:
    return x

def use_features(items: list[int], flag: bool) -> int | str | None:
    g_holder: int | None = None
    assert flag, "flag must hold"
    p: Pair[int] = (1, 2)
    _ = p
    opt: Optional[int] = None
    uni: Union[int, str] = "hi"
    _ = (g_holder, opt, uni)
    x: int = 1
    if (w := len(items)) > 0:
        x += w
    comp = [i + j for i in items for j in (1, 2) if i > 0]
    scomp = {i for i in items}
    dcomp = {str(i): i for i in items}
    gexp = sum(i for i in items)
    lam = lambda a, b=1, *va, c=2, **kw: a + b + c + len(va) + len(kw)
    _ = (comp, scomp, dcomp, gexp, lam(1), ov(1))
    def outer(n: int) -> int:
        acc = n
        def inner() -> int:
            nonlocal acc
            acc += 1
            return acc
        return inner()
    x += outer(1)
    for k in items:
        x += k
    else:
        x += 0
    while False:
        x += 1
    if True:
        x += 1
    try:
        z = 1 / 0
        _ = z
    except ZeroDivisionError as exc:
        _ = exc
    else:
        x += 0
    finally:
        x += 0
    try:
        raise ValueError("boom") from None
    except ValueError:
        pass
    del x
    with open(__file__) as fh:
        _ = fh
    sig_target(1, "ok", 2.0, d=True)
    return 1

def stub_pass() -> None:
    """doc"""
    pass

def stub_ellipsis() -> None:
    """doc"""
    ...

def stub_nie() -> None:
    """doc"""
    raise NotImplementedError("todo")

def stub_nie_bare() -> None:
    raise NotImplementedError
"#;
    p.write("good.py", good_src);
    let good_input = load_input(&p, &py_manifest(&["good.py"]));
    let good_rep = sess.check(&good_input);
    let good_codes: BTreeSet<String> = good_rep
        .diagnostics
        .iter()
        .map(|d| d.code.clone())
        .collect();
    assert!(
        good_codes.contains("W-PY-CONST-CONDITION"),
        "expected W-PY-CONST-CONDITION, got {good_codes:?}"
    );
    assert!(
        !good_rep
            .diagnostics
            .iter()
            .any(|d| d.code == "E-PY-CONST-DIV-ZERO"),
        "division by zero inside except ZeroDivisionError must be suppressed"
    );

    let bad_src = r#"import no_such_pkg_xyz as nsp
from no_such_other_pkg import item
from .missing_rel import helper

def take(a: int, /, b: str, *, d: bool, e: int = 1) -> int:
    return a

def bad_calls() -> int:
    _ = (nsp, item, helper)
    take(1, "x", "extra", "more", d=True)
    take(a=1, b=123, d=True)
    take(1, "x", unknown_kw=5, d=True)
    take(1, "x", b="dup", d=True)
    take(1, d=True)
    take(1, "x")
    take("wrong", "x", d=True)
    return "nope"

def bad_misc(flag: bool) -> int:
    nonlocal ghost_nl
    bad_ann: int = "str"
    _ = (bad_ann, flag)
    x = 1
    x /= 0
    _ = 1 / 0
    def_mut = []
    _ = def_mut
    local_var = 1
    _ = local_var
    if flag:
        return
    return local_vr

def bad_async_and_trystar() -> None:
    async def inner(items):
        async for it in items:
            async with it as ctx:
                _ = ctx
    try:
        raise ExceptionGroup("eg", [ValueError("v")])
    except* ValueError as eg:
        _ = eg
    _ = inner

GLOBAL_COUNTER = 0

def bad_types_and_scopes(a: list, b: dict, c: set, d: tuple) -> int | str:
    from math import *
    global GLOBAL_COUNTER
    GLOBAL_COUNTER += 1
    _ = (a, b, c, d, sin(0.0))
    t_bytes: int = b"abc"
    t_list: dict = [1, 2]
    t_dict: set = {"k": 1}
    t_set: tuple = {1, 2}
    t_tuple: list = (1, 2)
    t_none: int = None
    t_str: bytes = "hi"
    _ = (t_bytes, t_list, t_dict, t_set, t_tuple, t_none, t_str)
    def with_mut(x: list[int] = []):
        return x
    _ = with_mut()
    return b"bad"

class Base:
    pass

def dec(cls):
    return cls

@dec
class Child(Base):
    def m(self) -> int:
        return 1
"#;
    p.write("bad.py", bad_src);
    let bad_input = load_input(&p, &py_manifest(&["bad.py"]));
    let bad_rep = sess.check(&bad_input);
    let bad_codes: BTreeSet<String> = bad_rep.diagnostics.iter().map(|d| d.code.clone()).collect();
    for expected in [
        "E-PY-IMPORT-NOT-FOUND",
        "E-PY-CALL-ARGS",
        "E-PY-NONLOCAL",
        "E-PY-TYPE",
        "E-PY-RETURN-TYPE",
        "E-PY-CONST-DIV-ZERO",
        "E-PY-BIND",
    ] {
        assert!(
            bad_codes.contains(expected),
            "missing {expected} in {bad_codes:?}"
        );
    }

    // Multi-file workspace import (valid + cycle) to cover extra_imports / import graph DFS.
    p.write("cyc_a.py", "from cyc_b import B_VAL\nA_VAL = B_VAL + 1\n");
    p.write("cyc_b.py", "from cyc_a import A_VAL\nB_VAL = A_VAL + 1\n");
    let cyc_input = load_input(&p, &py_manifest(&["cyc_a.py", "cyc_b.py"]));
    let cyc_rep = sess.check(&cyc_input);
    assert!(
        !cyc_rep.diagnostics.is_empty(),
        "cyclic workspace imports should emit diagnostics"
    );
}
