//! M3-D3: sequence repetition (`seq * n`, `n * seq`) with a count whose result
//! cannot exist must fail cleanly matching CPython `OverflowError`/`MemoryError`
//! without corrupting memory, hanging, or crashing with SIGSEGV.

mod common;

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use common::native_testkit::{LLVM_IR_BACKEND, TempProject, native_request};
use utiny_compiler::{ProjectInput, Session};

const RUN_LIMIT: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
enum Run {
    Output(String),
    Fault(String),
    Crashed(String),
    Hung,
}

fn project(tag: &str, src: &str) -> TempProject {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let p = TempProject::new(&format!(
        "m3d3-{tag}-{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    p.write("main.py", src);
    p.write(
        "project.json",
        r#"{
  "language_profile": "python",
  "target": "native",
  "files": ["main.py"]
}"#,
    );
    p
}

fn repeat_len(expr: &str) -> String {
    format!("{expr}\nprint(len(x))\n")
}

fn native_run(src: &str) -> Run {
    let p = project("native", src);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let exe = p.0.join("app.bin");
    Session::new()
        .build_native_artifact(
            &input,
            &exe,
            &native_request(LLVM_IR_BACKEND, 0, true, &p.0.join("cache")),
        )
        .expect("native build must succeed");
    native_binary_run(&exe)
}

fn native_binary_run(exe: &Path) -> Run {
    let mut child = Command::new("/usr/bin/env")
        .arg(exe)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the native binary");
    let deadline = Instant::now() + RUN_LIMIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(err) => panic!("wait for the native binary: {err}"),
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Run::Hung;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let out = child.wait_with_output().expect("collect the native output");
    let stderr = String::from_utf8_lossy(&out.stderr);
    if status.code() == Some(1) {
        if stderr.contains("OverflowError") {
            return Run::Fault("OverflowError".to_owned());
        }
        if stderr.contains("MemoryError") {
            return Run::Fault("MemoryError".to_owned());
        }
    }
    match status.code() {
        Some(0) => Run::Output(String::from_utf8_lossy(&out.stdout).into_owned()),
        _ => Run::Crashed(format!("{status}: {stderr}")),
    }
}

fn assert_python_exc(src: &str) {
    let run = native_run(src);
    assert!(
        matches!(run, Run::Fault(ref s) if s == "OverflowError" || s == "MemoryError"),
        "expected OverflowError/MemoryError for `{src}`, got {run:?}"
    );
}

#[test]
fn test_native_m3d3_03_native_overflowing_count_traps() {
    for src in [
        "x = 'ab' * (2 ** 62 + 1)",
        "x = 'a' * 9223372036854775807",
        "x = [1, 2] * (2 ** 62 + 1)",
        "x = [1] * (2 ** 62)",
        "x = (2 ** 62 + 1) * (1, 2)",
    ] {
        assert_python_exc(&repeat_len(src));
    }
}

#[test]
fn test_native_m3d3_04_native_huge_count_traps() {
    for src in [
        "x = 'ab' * (2 ** 50)",
        "x = [1, 2] * (2 ** 50)",
        "x = (1, 2) * (2 ** 50)",
    ] {
        assert_python_exc(&repeat_len(src));
    }
}

#[test]
fn test_native_m3d3_05_count_beyond_64_bits_is_rejected() {
    for src in [
        "x = 'ab' * (2 ** 64)",
        "x = [1, 2] * (2 ** 64)",
        "x = (1, 2) * (2 ** 64)",
    ] {
        assert_python_exc(&repeat_len(src));
    }
}

#[test]
fn test_native_m3d3_06_empty_sequence_repeat_is_free() {
    for src in [
        "x = [] * (2 ** 62 + 1)",
        "x = () * (2 ** 62 + 1)",
        "x = '' * (2 ** 62 + 1)",
    ] {
        let src = repeat_len(src);
        assert_eq!(native_run(&src), Run::Output("0\n".to_owned()), "{src}");
    }
}

#[test]
fn test_native_m3d3_07_ordinary_repeat_matches_python() {
    let src = r#"xs = [1, 2]
print(xs * 3, 3 * xs, xs * 0, 0 * xs, xs * -2)
t = (1, 2)
print(t * 2, t * 0)
print("ab" * 3, 3 * "ab", "ab" * 0, "" * 5, [] * 5, () * 5)
print([0] * 4, len([7] * 1000))
print(len([0] * 500000), len("ab" * 200000))
"#;
    let py = Command::new("python3")
        .args(["-c", src])
        .output()
        .expect("run python3 ref");
    assert!(py.status.success());
    let expected = String::from_utf8(py.stdout).expect("utf8 stdout");
    assert_eq!(native_run(src), Run::Output(expected));
}
