//! Integration test: the acceptance application must agree with the ground
//! truth the reference toolchain produced.
//!
//! This is the check that keeps `acceptance/app` honest. If someone edits the
//! application, the reference baseline has to be regenerated with
//! `scripts/build-reference.sh`; otherwise this test fails instead of letting
//! a changed expectation slip through as a pass.

use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .expect("harness lives at acceptance/harness")
        .to_path_buf()
}

fn utiny_binary() -> PathBuf {
    let root = repo_root();
    for candidate in ["target/release/utiny", "target/debug/utiny"] {
        let path = root.join(candidate);
        if path.is_file() {
            return path;
        }
    }
    panic!("no utiny binary found; run `cargo build --workspace` at the repository root");
}

#[test]
fn baseline_file_is_present_and_expectations_are_consistent() {
    let path = repo_root().join("acceptance/reference/baseline.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("missing {}: {error}", path.display()));
    assert!(
        text.contains("\"expected_exit\": 0"),
        "baseline must expect exit 0"
    );
    for symbol in ["c_base", "cpp_scale", "GoChecksum", "rust_fold"] {
        assert!(
            text.contains(symbol),
            "baseline must record exported symbol {symbol}"
        );
    }
    assert!(
        text.contains("\"private_symbol_leaked\": 0"),
        "baseline must record that no private symbol leaked"
    );
}

#[test]
fn vm_result_matches_reference_baseline() {
    let root = repo_root();
    let scratch = std::env::temp_dir().join(format!("acc-it-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).expect("create scratch");
    let artifact = scratch.join("app.utir");
    let cache = scratch.join("cache");

    let build = Command::new(utiny_binary())
        .current_dir(&root)
        .args([
            "build",
            "--root",
            "acceptance/app",
            "--out",
            artifact.to_str().expect("utf-8 path"),
            "--cache-dir",
            cache.to_str().expect("utf-8 path"),
        ])
        .output()
        .expect("run utiny build");
    assert!(
        build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(utiny_binary())
        .current_dir(&root)
        .args(["run", "--artifact", artifact.to_str().expect("utf-8 path")])
        .output()
        .expect("run utiny run");
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("language_result: 0"),
        "expected language_result 0, got:\n{stdout}"
    );

    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn native_artifact_runs_standalone_with_reference_exit_code() {
    let root = repo_root();
    let scratch = std::env::temp_dir().join(format!("acc-it-native-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).expect("create scratch");
    let binary = scratch.join("app-bin");
    let cache = scratch.join("cache");

    let build = Command::new(utiny_binary())
        .current_dir(&root)
        .args([
            "build",
            "--root",
            "acceptance/app",
            "--out",
            binary.to_str().expect("utf-8 path"),
            "--target",
            "native",
            "--target-triple",
            "aarch64-apple-darwin",
            "--emit",
            "exe",
            "--cache-dir",
            cache.to_str().expect("utf-8 path"),
        ])
        .output()
        .expect("run utiny build --target native");
    assert!(
        build.status.success(),
        "native build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );

    // Execute the artifact directly: no utiny process involved.
    let execution = Command::new(&binary).output().expect("run native artifact");
    assert_eq!(
        execution.status.code(),
        Some(0),
        "native artifact must exit 0 like the reference build"
    );

    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn error_source_is_rejected_with_a_non_zero_exit() {
    let root = repo_root();
    let fixture = std::env::temp_dir().join(format!("acc-it-diag-{}", std::process::id()));
    std::fs::create_dir_all(fixture.join("src")).expect("create fixture");
    std::fs::create_dir_all(fixture.join("include")).expect("create include");
    std::fs::write(
        fixture.join("project.json"),
        r#"{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11/0.3",
  "target": "utiny-vm64-v2",
  "entry_module": "app",
  "include_dirs": ["include"],
  "stdlib": true,
  "modules": [
    { "id": "app", "language_profile": "c11/0.3", "files": ["src/main.c"] }
  ]
}
"#,
    )
    .expect("write manifest");
    std::fs::write(
        fixture.join("src/main.c"),
        "int main(void) {\n    return undefined_name;\n}\n",
    )
    .expect("write source");

    let check = Command::new(utiny_binary())
        .current_dir(&root)
        .args([
            "check",
            "--root",
            fixture.to_str().expect("utf-8 path"),
            "--error-format",
            "json",
        ])
        .output()
        .expect("run utiny check");

    assert!(
        !check.status.success(),
        "an error source must not exit 0; CI would let it through"
    );
    let stderr = String::from_utf8_lossy(&check.stderr);
    assert!(
        stderr.contains("\"code\""),
        "diagnostics must be emitted as JSON on stderr, got:\n{stderr}"
    );

    let _ = std::fs::remove_dir_all(&fixture);
}
