use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

struct Project(PathBuf);

impl Project {
    fn new(profile: &str, filename: &str, source: &str) -> Self {
        Self::with_manifest(profile, filename, source, "utiny-vm32-v1", false)
    }

    fn with_manifest(
        profile: &str,
        filename: &str,
        source: &str,
        target: &str,
        stdlib: bool,
    ) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "utiny-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let project = Self(path);
        fs::write(project.0.join(filename), source).unwrap();
        let mut manifest = serde_json::json!({
            "language_profile": profile,
            "target": target,
            "files": [filename],
        });
        if stdlib {
            manifest["stdlib"] = serde_json::json!(true);
        }
        fs::write(project.0.join("project.json"), manifest.to_string()).unwrap();
        project
    }

    fn command(&self, args: &[&str], expected_exit: i32) -> Output {
        let output = Command::new(env!("CARGO_BIN_EXE_utiny"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(expected_exit),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn both_profiles_compile_and_run_from_a_cold_cache() {
    for (profile, file, valid, expected, invalid, diagnostic) in [
        (
            "c0-safe/0.1",
            "main.c0",
            include_str!("../../../docs/examples/c0/main.c0"),
            "6",
            "int main(void) { return 6 }",
            "syntax.return_semicolon",
        ),
        (
            "go0/0.1",
            "main.go0",
            include_str!("../../../docs/examples/go0/main.go0"),
            "unit",
            "package main\nfunc main() { var n int = true }",
            "E-GO0-TYPE",
        ),
    ] {
        let project = Project::new(profile, file, valid);
        let build = ["build", "--manifest", "project.json", "--out", "main.utir"];
        assert!(!project.0.join(".utiny").exists());
        let built = project.command(&build, 0);
        assert!(
            String::from_utf8(built.stdout)
                .unwrap()
                .contains("target: utiny-vm32-v1")
        );
        assert!(project.0.join(".utiny/cache/parse-v1").is_dir());
        let executed = project.command(&["run", "--artifact", "main.utir"], 0);
        assert!(
            String::from_utf8(executed.stdout)
                .unwrap()
                .lines()
                .any(|line| line == format!("language_result: {expected}"))
        );

        let artifact = fs::read(project.0.join("main.utir")).unwrap();
        fs::write(project.0.join(file), invalid).unwrap();
        for args in [&["check", "--manifest", "project.json"][..], &build[..]] {
            let failed = project.command(args, 1);
            let stderr = String::from_utf8(failed.stderr).unwrap();
            assert!(stderr.contains("error["), "{stderr}");
            assert!(stderr.contains(&format!("--> {file}:")), "{stderr}");
            assert!(
                stderr.contains(diagnostic)
                    || stderr.contains("expected `;`")
                    || stderr.contains("expected"),
                "{stderr}"
            );
        }
        assert_eq!(fs::read(project.0.join("main.utir")).unwrap(), artifact);
    }
}

#[test]
fn command_help_and_usage_errors_keep_stdout_and_stderr_separate() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 0; }");
    let help = project.command(&["--help"], 0);
    let help_text = String::from_utf8(help.stdout).unwrap();
    assert!(help_text.contains("Usage:"));
    for flag in ["--target native", "--backend", "--emit", "--safety-checks"] {
        assert!(
            help_text.contains(flag),
            "help does not mention {flag}: {help_text}"
        );
    }
    assert!(help.stderr.is_empty());
    for (args, message) in [
        (
            &["--error-format", "xml"][..],
            "--error-format accepts short, human, json or json-compact",
        ),
        (&["check", "--full", "--full"], "duplicate argument: --full"),
        (
            &["run", "--max-frames", "0", "--artifact", "missing.utir"],
            "--max-frames requires an integer",
        ),
        (&["check", "--manifest"], "missing value for --manifest"),
        (
            &["build", "--manifest", "project.json"],
            "missing required argument --out",
        ),
    ] {
        let failed = project.command(args, 2);
        assert!(failed.stdout.is_empty());
        let stderr = String::from_utf8(failed.stderr).unwrap();
        assert!(stderr.contains(message), "{stderr}");
        assert!(stderr.contains("Usage:"), "{stderr}");
    }
}

/// Drift guard: the USAGE triple list must cover every entry of
/// `utiny_core::abi::SUPPORTED_TARGET_TRIPLES` (contract order).
#[test]
fn help_target_triple_list_matches_abi_contract() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 0; }");
    let help = project.command(&["--help"], 0);
    let help_text = String::from_utf8(help.stdout).unwrap();
    for triple in utiny_core::abi::SUPPORTED_TARGET_TRIPLES {
        assert!(
            help_text.contains(triple),
            "help does not mention supported triple {triple}: {help_text}"
        );
    }
}

/// Multi-error go1 source: three independent E-TYPE-ASSIGN diagnostics.
const MULTI_ERROR_GO1: &str = "package main\nfunc main() {\n    var a int32 = true\n    var b float32 = a\n    var c bool = 3.14\n    _ = b\n    _ = c\n}\n";

fn parse_json_lines(stderr: &str) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for line in stderr.lines().filter(|l| !l.trim().is_empty()) {
        let value: serde_json::Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("non-JSON diagnostic line {line:?}: {e}"));
        out.push(value);
    }
    out
}

#[test]
fn json_format_reports_truncation_as_note_line() {
    let project =
        Project::with_manifest("go1/0.3", "main.go", MULTI_ERROR_GO1, "utiny-vm64-v2", true);
    let output = project.command(
        &[
            "check",
            "--manifest",
            "project.json",
            "--max-errors",
            "1",
            "--error-format",
            "json",
        ],
        1,
    );
    assert!(output.stdout.is_empty(), "check must not print to stdout");
    let stderr = String::from_utf8(output.stderr).unwrap();
    let lines = parse_json_lines(&stderr);
    let total: usize = lines
        .iter()
        .filter(|v| v["code"] != "N-DIAG-TRUNCATED")
        .count();
    assert!(total < 3, "expected truncation, got {total} diagnostics");
    let note = lines
        .iter()
        .find(|v| v["code"] == "N-DIAG-TRUNCATED")
        .unwrap_or_else(|| panic!("json format must emit an N-DIAG-TRUNCATED note line: {stderr}"));
    assert_eq!(note["level"], "note");
    assert_eq!(note["stage"], "project_input");
    let message = note["message"].as_str().unwrap();
    assert!(
        message.contains("showing 1 of 2 total diagnostic(s) (1 cascade error(s) suppressed)"),
        "note must carry the total count and suppressed-cascade count: {message}"
    );
}

#[test]
fn json_compact_format_shrinks_output_at_least_35_percent() {
    let project =
        Project::with_manifest("go1/0.3", "main.go", MULTI_ERROR_GO1, "utiny-vm64-v2", true);
    let full = project.command(
        &[
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "json",
        ],
        1,
    );
    let compact = project.command(
        &[
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "json-compact",
        ],
        1,
    );
    let full_out = String::from_utf8(full.stderr).unwrap();
    let compact_out = String::from_utf8(compact.stderr).unwrap();
    let full_len = full_out.len() as f64;
    let compact_len = compact_out.len() as f64;
    assert!(
        compact_len <= full_len * 0.65,
        "json-compact must save >=35% bytes: full={full_len} compact={compact_len}"
    );
    let lines = parse_json_lines(&compact_out);
    assert!(!lines.is_empty());
    for value in &lines {
        assert_eq!(
            value["rendered"], "",
            "json-compact must omit the repeated rendered body"
        );
    }
    let rendered_lines = full_out.lines().filter(|l| !l.trim().is_empty()).count();
    assert!(
        rendered_lines >= lines.len(),
        "compact must keep one line per diagnostic"
    );
}

#[test]
fn json_format_routes_usage_errors_as_json_lines() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 0; }");
    let output = project.command(
        &[
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "json",
            "--full",
            "--full",
        ],
        2,
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    let lines = parse_json_lines(&stderr);
    assert!(
        lines
            .iter()
            .any(|v| v["code"] == "E-CLI-USAGE" && v["level"] == "error"),
        "usage errors must surface as JSON diagnostics when --error-format json: {stderr}"
    );
    let usage = lines.iter().find(|v| v["code"] == "E-CLI-USAGE").unwrap();
    assert_eq!(usage["stage"], "project_input");
    assert!(
        usage["message"]
            .as_str()
            .unwrap()
            .contains("duplicate argument"),
        "usage message must be preserved: {usage}"
    );
}

// ---------------------------------------------------------------------------
// T19 (OPT-06): read-only `utiny info` self-description, `explain` subcommand
// form, and per-subcommand help (post-adr-018 DAG T19).
// ---------------------------------------------------------------------------

/// T19-INFO-01: `utiny info --format json` is a read-only, deterministic,
/// byte-stable self-description carrying profiles, target triples, backends,
/// emit forms, and the diagnostic schema version.
#[test]
fn t19_info_json_is_deterministic_capability_snapshot() {
    let project = Project::new("c11/0.3", "main.c", "int main(void) { return 0; }\n");
    let first = project.command(&["info", "--format", "json"], 0);
    let second = project.command(&["info", "--format", "json"], 0);
    let stdout = String::from_utf8(first.stdout).unwrap();
    assert!(
        !stdout.is_empty(),
        "info must print to stdout, stderr={}",
        String::from_utf8(first.stderr).unwrap()
    );
    assert_eq!(
        stdout,
        String::from_utf8(second.stdout).unwrap(),
        "info output must be byte-deterministic across runs"
    );
    let v: serde_json::Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("info --format json must be one JSON document: {e}: {stdout}"));
    let profiles = v["profiles"].as_array().expect("profiles array");
    assert_eq!(profiles.len(), 14, "14 registered profiles expected: {v}");
    assert!(
        profiles.iter().all(|p| p.is_string()),
        "profiles must be strings: {v}"
    );
    let triples = v["target_triples"].as_array().expect("triples array");
    assert_eq!(triples.len(), 4, "identity table has 4 triples: {v}");
    assert!(
        triples.iter().any(|t| t == "aarch64-apple-darwin")
            && triples.iter().any(|t| t == "wasm32-unknown-unknown")
            && triples.iter().any(|t| t == "x86_64-unknown-linux-gnu"),
        "identity triples expected: {v}"
    );
    let backends = v["backends"].as_array().expect("backends array");
    assert!(
        backends.contains(&serde_json::json!("llvm-ir"))
            && backends.contains(&serde_json::json!("c11-emit"))
            && backends.contains(&serde_json::json!("asm-emit")),
        "built-in backends expected: {v}"
    );
    let emit = v["emit_forms"].as_array().expect("emit forms array");
    for form in ["exe", "obj", "staticlib", "cdylib", "llvm-ir", "c11", "asm"] {
        assert!(
            emit.contains(&serde_json::json!(form)),
            "emit form {form} must be advertised: {v}"
        );
    }
    assert_eq!(v["diagnostic_schema"], "v1", "schema version: {v}");
}

/// T19-INFO-02: `utiny info` without `--format` defaults to the human form and
/// still succeeds; `--format json` is the only pinned machine form.
#[test]
fn t19_info_default_form_succeeds_readonly() {
    let project = Project::new("c11/0.3", "main.c", "int main(void) { return 0; }\n");
    let out = project.command(&["info"], 0);
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.contains("c11/0.3") && stdout.contains("aarch64-apple-darwin"),
        "human info must name profiles and triples: {stdout}"
    );
    let bad = project.command(&["info", "--format", "yaml"], 2);
    let bad_err = String::from_utf8(bad.stderr).unwrap();
    assert!(
        bad_err.contains("--error-format") || bad_err.contains("format"),
        "unknown info format must be a usage error: {bad_err}"
    );
}

/// T19-EXPLAIN-01: `utiny explain CODE` (subcommand form) renders byte-identical
/// text to `utiny --explain CODE` (flag form).
#[test]
fn t19_explain_subcommand_matches_flag_form() {
    let project = Project::new("c11/0.3", "main.c", "int main(void) { return 0; }\n");
    let flag = project.command(&["--explain", "E-C0-SYNTAX"], 0);
    let sub = project.command(&["explain", "E-C0-SYNTAX"], 0);
    let flag_out = String::from_utf8(flag.stdout).unwrap();
    let sub_out = String::from_utf8(sub.stdout).unwrap();
    assert!(!flag_out.is_empty(), "flag explain must render: {flag_out}");
    assert_eq!(
        flag_out, sub_out,
        "explain subcommand and --explain flag must be byte-identical"
    );
    let unknown_flag = project.command(&["--explain", "E-NOT-A-CODE"], 1);
    let unknown_sub = project.command(&["explain", "E-NOT-A-CODE"], 1);
    assert_eq!(
        String::from_utf8(unknown_flag.stderr).unwrap(),
        String::from_utf8(unknown_sub.stderr).unwrap(),
        "unknown-code diagnostics must match across both forms"
    );
}

/// T19-HELP-01: `utiny <subcmd> --help` prints a concise per-subcommand help and
/// exits 0 without touching the project.
#[test]
fn t19_subcommand_help_is_concise() {
    let project = Project::new("c11/0.3", "main.c", "int main(void) { return 0; }\n");
    for subcmd in ["check", "build", "run", "graph", "abi", "info", "explain"] {
        let out = project.command(&[subcmd, "--help"], 0);
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(
            !stdout.trim().is_empty(),
            "{subcmd} --help must print help, stderr={}",
            String::from_utf8(out.stderr).unwrap()
        );
        assert!(
            stdout.len() < 2000,
            "{subcmd} --help must stay concise (<2000 bytes): {}",
            stdout.len()
        );
        assert!(
            stdout.contains(subcmd),
            "{subcmd} --help must mention the subcommand: {stdout}"
        );
    }
}

/// G6-B-UTIR-01: `build --target native --emit utir` must emit the `.utir`
/// envelope (round-trippable via `run --artifact`), not a native binary.
#[test]
fn build_native_emit_utir_writes_utir_envelope() {
    let project = Project::with_manifest(
        "c11/0.3",
        "main.c",
        "int main(void) { return 42; }\n",
        "utiny-vm64-v2",
        false,
    );
    let out = project.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--emit",
            "utir",
            "--out",
            "prog.utir",
        ],
        0,
    );
    let bytes = fs::read(project.0.join("prog.utir"))
        .expect("build --target native --emit utir must write --out prog.utir");
    assert!(
        !bytes.starts_with(&[0xCF, 0xFA, 0xED, 0xFE]),
        "--emit utir produced a Mach-O binary, not a .utir envelope: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        bytes.starts_with(b"{"),
        "--emit utir must produce a JSON .utir envelope, got {:?}",
        &bytes[..bytes.len().min(16)]
    );
    let executed = project.command(&["run", "--artifact", "prog.utir"], 0);
    assert!(
        String::from_utf8(executed.stdout)
            .unwrap()
            .contains("language_result: 42"),
        "envelope must round-trip through run --artifact"
    );
}

/// G6-B-UTIR-02: native-codegen-only flags are rejected alongside
/// `--emit utir` instead of being silently dropped.
#[test]
fn build_native_emit_utir_rejects_codegen_only_flags() {
    let project = Project::with_manifest(
        "c11/0.3",
        "main.c",
        "int main(void) { return 42; }\n",
        "utiny-vm64-v2",
        false,
    );
    let out = project.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--emit",
            "utir",
            "--target-triple",
            "aarch64-apple-darwin",
            "--out",
            "prog.utir",
        ],
        2,
    );
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("--target-triple is not valid with --emit utir"),
        "must reject --target-triple alongside --emit utir: {stderr}"
    );
}

/// G6-A-LINKER-01: `--linker` must be honored — a missing explicit linker fails
/// the toolchain probe (mirrors `--cc`), it is never silently ignored.
#[test]
fn build_native_missing_explicit_linker_fails_toolchain_probe() {
    let project = Project::with_manifest(
        "c11/0.3",
        "main.c",
        "int main(void) { return 42; }\n",
        "utiny-vm64-v2",
        false,
    );
    let out = project.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--linker",
            "/nonexistent/utiny-fake-ld",
            "--out",
            "prog",
        ],
        1,
    );
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("E-NATIVE-TOOLCHAIN-NOT-FOUND"),
        "--linker /nonexistent/ld must fail the toolchain probe: {stderr}"
    );
    assert!(
        stderr.contains("/nonexistent/utiny-fake-ld"),
        "error must name the missing linker: {stderr}"
    );
}

/// G6-A-LINKER-04: an explicit linker that resolves on PATH is honored — the
/// build links through it and succeeds.
#[test]
fn build_native_explicit_linker_on_path_succeeds() {
    let project = Project::with_manifest(
        "c11/0.3",
        "main.c",
        "int main(void) { return 42; }\n",
        "utiny-vm64-v2",
        false,
    );
    let out = project.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--linker",
            "cc",
            "--out",
            "prog",
        ],
        0,
    );
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        !stderr.contains("E-NATIVE"),
        "explicit linker `cc` must not be rejected: {stderr}"
    );
    assert!(project.0.join("prog").exists(), "linked binary must exist");
}
