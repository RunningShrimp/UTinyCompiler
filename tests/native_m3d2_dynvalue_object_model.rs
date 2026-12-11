//! Phase 1 M3-d (second half) red tests: full `DynValue` object model native
//! lowering — scalars/str/list/dict/set/tuple/slice/BigInt/comparison/len/repr/
//! membership/object-attr/dynamic-call — via the 6 Dyn IR instructions
//! (`SPEC-NATIVE-001` AC-NATIVE-04/05, ADR-017 §2.2/§3, `tests/native_m3d2_dynvalue_object_model.rs`).
//!
//! Strict TDD (AGENTS.md R2): must FAIL before the DynValue native lowering and
//! PASS after. The py3 VM is the byte-exact determinism oracle.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend::pipeline::{NativeBuildOptions, build_native_executable};
use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-native-m3d2-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write");
        full
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct NativeRun {
    exit_code: i32,
    stdout: String,
    #[allow(dead_code)]
    stderr: String,
}

fn build_py3(p: &TempProject, src: &str) -> utiny_compiler::BuildOutcome {
    p.write("main.py", src);
    let manifest = p.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "files": ["main.py"]
}"#,
    );
    let input = ProjectInput::from_manifest_file(&manifest).expect("load manifest");
    Session::new()
        .build(&input)
        .expect("py3 frontend build must succeed")
}

fn verified_v2(outcome: &utiny_compiler::BuildOutcome) -> &utiny_compiler::ir::v2::VerifiedIrV2 {
    match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected V2 program"),
    }
}

fn vm_exec(outcome: &utiny_compiler::BuildOutcome) -> (i32, String) {
    let verified = verified_v2(outcome);
    // Low-level VM API has no auto-materialization; the driver does it at
    // publish time. Materialize here since this test calls the API directly.
    let verified = &utiny_compiler::ir::v2::materialize_lazy_functions(verified.clone())
        .expect("materialize lazy stubs");
    let result = execute_v2_with_output(verified, RunLimitsV2::default())
        .expect("VM execution must succeed");
    let exit = match result.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    };
    (exit, String::from_utf8(result.stdout).expect("utf8 stdout"))
}

fn native_build_run(p: &TempProject, outcome: &utiny_compiler::BuildOutcome) -> NativeRun {
    // Route C: the artifact may carry lazy stubs; native lowering consumes
    // real bodies, so materialize before handing the program to the backend.
    let verified = verified_v2(outcome);
    let verified = &utiny_compiler::ir::v2::materialize_lazy_functions(verified.clone())
        .expect("materialize lazy stubs");
    let opts = NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        debug: false,
        opt_level: 0,
        safety_checks: true,
        sources: outcome.sources.clone(),
        cc_override: None,
        ..Default::default()
    };
    let exe = p.0.join("app.bin");
    build_native_executable(verified, &exe, &opts).expect("native build must succeed");
    let out = Command::new(&exe).output().expect("run native exe");
    NativeRun {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn assert_parity(outcome: &utiny_compiler::BuildOutcome, native: &NativeRun) {
    let (vm_code, vm_stdout) = vm_exec(outcome);
    assert_eq!(native.exit_code, vm_code, "exit code parity");
    assert_eq!(native.stdout, vm_stdout, "stdout parity");
}

// M3-D2-01: scalar arithmetic + floor division/mod + str() + bigint.
#[test]
fn test_native_m3d2_01_scalar_arith_bigint() {
    let p = TempProject::new("scalar");
    let outcome = build_py3(
        &p,
        r#"big = 2 ** 100
print(big)
print(-7 // 2, -7 % 2)
print(7 / 2, 7 // 2.0)
print(1 + 2 * 3 - 4)
print(10 % 3, -10 % 3)
"#,
    );
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// M3-D2-02: string ops — concat/repeat/index/len/slice/eq.
#[test]
fn test_native_m3d2_02_string_ops() {
    let p = TempProject::new("str");
    let outcome = build_py3(
        &p,
        r#"s = "hello" + " " + "world"
print(s, len(s))
print(s[0], s[-1], s[6:])
print("ab" * 3)
print("abc" == "abc", "abc" < "abd")
"#,
    );
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// M3-D2-03: list — literal/index/append/slice/len/concat/repeat.
#[test]
fn test_native_m3d2_03_list_ops() {
    let p = TempProject::new("list");
    let outcome = build_py3(
        &p,
        r#"xs = [1, 2, 3]
xs.append(4)
print(xs, len(xs))
print(xs[0], xs[-1], xs[1:3])
print(xs + [5, 6])
print([0] * 3)
"#,
    );
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// M3-D2-04: dict — literal/get/set/len/keys/in.
#[test]
fn test_native_m3d2_04_dict_ops() {
    let p = TempProject::new("dict");
    let outcome = build_py3(
        &p,
        r#"d = {"a": 1, "b": 2}
d["c"] = 3
print(d, len(d))
print(d["a"], "b" in d, "z" in d)
print(sorted(d.keys()))
"#,
    );
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// M3-D2-05: tuple + set basics.
#[test]
fn test_native_m3d2_05_tuple_set() {
    let p = TempProject::new("tupset");
    let outcome = build_py3(
        &p,
        r#"t = (1, 2, 3)
print(t, len(t), t[1])
st = {1, 2, 2, 3}
print(len(st), 2 in st, 5 in st)
"#,
    );
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// M3-D2-06: comparison + bool + membership + str()/repr().
#[test]
fn test_native_m3d2_06_cmp_bool_str() {
    let p = TempProject::new("cmp");
    let outcome = build_py3(
        &p,
        r#"print(1 < 2, 3 == 3.0, "x" != "y")
print(True and False, not True, 5 in [1, 5, 9])
print(str(42), str([1, 2]), repr("a\nb"))
print(bool(0), bool(""), bool([1]))
"#,
    );
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// M3-D2-07: object attribute access (simple class).
#[test]
fn test_native_m3d2_07_object_attr() {
    let p = TempProject::new("obj");
    let outcome = build_py3(
        &p,
        r#"class P:
    def __init__(self, x, y):
        self.x = x
        self.y = y

p = P(3, 4)
print(p.x, p.y)
p.x = 30
print(p.x)
"#,
    );
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// M3-D2-08: dynamic call — function as first-class value.
#[test]
fn test_native_m3d2_08_dynamic_call() {
    let p = TempProject::new("dyncall");
    let outcome = build_py3(
        &p,
        r#"def add(a, b):
    return a + b

def sub(a, b):
    return a - b

fns = [add, sub]
for f in fns:
    print(f(10, 3))
"#,
    );
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}
