mod common_bin;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

struct Project(PathBuf);

impl Project {
    fn new(profile: &str, filename: &str, source: &str) -> Self {
        Self::with_manifest(profile, filename, source, "native", false)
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
        let output = Command::new(common_bin::utiny_bin())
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
            "c11/0.3",
            "main.c",
            "int main(void) { return 6; }\n",
            "6",
            "int main(void) { return 6 }",
            "syntax.return_semicolon",
        ),
        (
            "go1/0.3",
            "main.go",
            "package main\nfunc main() {}\n",
            "unit",
            "package main\nfunc main() { var n int = true; _ = n }\n",
            "E-TYPE-ASSIGN",
        ),
    ] {
        let project = Project::new(profile, file, valid);
        let build = ["build", "--manifest", "project.json", "--out", "main.bin"];
        assert!(!project.0.join(".utiny").exists());
        let built = project.command(&build, 0);
        let built_out = String::from_utf8(built.stdout).unwrap();
        assert!(built_out.contains("target: native"), "{built_out}");
        if profile.starts_with("c11") {
            assert!(project.0.join(".utiny/cache/parse-v1").is_dir());
        }
        let executed = Command::new(project.0.join("main.bin")).output().unwrap();
        if expected == "unit" {
            assert_eq!(executed.status.code(), Some(0));
        } else {
            assert_eq!(executed.status.code(), expected.parse::<i32>().ok());
        }

        let artifact = fs::read(project.0.join("main.bin")).unwrap();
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
        assert_eq!(fs::read(project.0.join("main.bin")).unwrap(), artifact);
    }
}

#[test]
fn command_help_and_usage_errors_keep_stdout_and_stderr_separate() {
    let project = Project::new("c11/0.3", "main.c", "int main(void) { return 0; }");
    let help = project.command(&["--help"], 0);
    let help_text = String::from_utf8(help.stdout).unwrap();
    assert!(help_text.contains("Usage:"));
    for flag in [
        "--target native",
        "--backend",
        "--emit",
        "--safety-checks",
        "--sanitize",
    ] {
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
/// `utiny_abi::SUPPORTED_TARGET_TRIPLES` (contract order).
#[test]
fn help_target_triple_list_matches_abi_contract() {
    let project = Project::new("c11/0.3", "main.c", "int main(void) { return 0; }");
    let help = project.command(&["--help"], 0);
    let help_text = String::from_utf8(help.stdout).unwrap();
    for triple in utiny_abi::SUPPORTED_TARGET_TRIPLES {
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
    let project = Project::with_manifest("go1/0.3", "main.go", MULTI_ERROR_GO1, "native", true);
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
        message.contains("showing 1 of 3 total diagnostic(s)"),
        "note must carry the total count: {message}"
    );
}

#[test]
fn json_compact_format_shrinks_output_at_least_35_percent() {
    let project = Project::with_manifest("go1/0.3", "main.go", MULTI_ERROR_GO1, "native", true);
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
    let project = Project::new("c11/0.3", "main.c", "int main(void) { return 0; }");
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
// T19 (OPT-06): `explain` subcommand form and per-subcommand help
// (post-adr-018 DAG T19). `info` was removed in v2 Task 1.2.
// ---------------------------------------------------------------------------

/// T19-EXPLAIN-01: `utiny explain CODE` (subcommand form) renders byte-identical
/// text to `utiny --explain CODE` (flag form).
#[test]
fn t19_explain_subcommand_matches_flag_form() {
    let project = Project::new("c11/0.3", "main.c", "int main(void) { return 0; }\n");
    let flag = project.command(&["--explain", "E-C11-SYNTAX"], 0);
    let sub = project.command(&["explain", "E-C11-SYNTAX"], 0);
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
    for subcmd in ["check", "build", "graph", "abi", "explain"] {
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

/// Removed legacy `run` subcommand and `--emit utir` must fail with exit 2.
#[test]
fn removed_run_subcommand_and_emit_utir_are_rejected() {
    let project = Project::with_manifest(
        "c11/0.3",
        "main.c",
        "int main(void) { return 42; }\n",
        "native",
        false,
    );
    let emit_out = project.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--emit",
            "utir",
            "--out",
            "prog.bin",
        ],
        2,
    );
    let stderr = String::from_utf8(emit_out.stderr).unwrap();
    assert!(
        stderr.contains("llvm-ir") || stderr.contains("accepts"),
        "expected --emit usage error: {stderr}"
    );
    let run_out = project.command(&["run", "--artifact", "prog.bin"], 2);
    assert!(run_out.stdout.is_empty());
}

/// G6-A-LINKER-01: `--linker` must be honored — a missing explicit linker fails
/// the toolchain probe (mirrors `--cc`), it is never silently ignored.
#[test]
fn build_native_missing_explicit_linker_fails_toolchain_probe() {
    let project = Project::with_manifest(
        "c11/0.3",
        "main.c",
        "int main(void) { return 42; }\n",
        "native",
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
        "native",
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

/// TEST-V2-DENY-WARN-01: `--safety-checks off --deny-warnings --target native`
/// must fail with non-zero exit status, upgrade W-NATIVE-SAFETY-DISABLED to an
/// error, and leave `--out` absent.
#[test]
fn test_v2_deny_warn_01_safety_checks_off_blocks_publish() {
    let project = Project::with_manifest(
        "c11/0.3",
        "main.c",
        "int main(void) { return 0; }\n",
        "native",
        false,
    );
    let out = project.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--safety-checks",
            "off",
            "--deny-warnings",
            "--out",
            "prog",
        ],
        1,
    );
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("W-NATIVE-SAFETY-DISABLED"),
        "expected W-NATIVE-SAFETY-DISABLED diagnostic: {stderr}"
    );
    assert!(
        !project.0.join("prog").exists(),
        "--deny-warnings must block publishing --out artifact"
    );
}

/// TEST-V2-CLI-STD-SYSROOT: verify `--std` overrides the workspace standard
/// and changes the snapshot digest, and `--sysroot` is forwarded to the host
/// compiler driver (`--sysroot=<path>`).
#[test]
fn test_v2_cli_std_and_sysroot_flags_are_wired() {
    let project = Project::new("c", "main.c", "int main(void) { return 7; }\n");

    let default_check = project.command(&["check", "--manifest", "project.json"], 0);
    let c23_check = project.command(&["check", "--manifest", "project.json", "--std", "c23"], 0);
    let default_out = String::from_utf8(default_check.stdout).unwrap();
    let c23_out = String::from_utf8(c23_check.stdout).unwrap();
    assert_ne!(
        default_out.trim(),
        c23_out.trim(),
        "--std c23 must produce a distinct snapshot_id: default={default_out:?} c23={c23_out:?}"
    );

    let gnu11_build = project.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--std",
            "gnu11",
            "--out",
            "gnu11.bin",
        ],
        0,
    );
    assert!(
        String::from_utf8(gnu11_build.stdout)
            .unwrap()
            .contains("target: native")
    );
    let executed = Command::new(project.0.join("gnu11.bin")).output().unwrap();
    assert_eq!(executed.status.code(), Some(7));

    // Confirm `--sysroot` forwards `--sysroot=<path>` to the compiler driver by
    // checking that a fake `--cc` wrapper records the argument.
    let log_path = project.0.join("cc-args.txt");
    let fake_cc = project.0.join("fake-cc.sh");
    fs::write(
        &fake_cc,
        format!(
            "#!/usr/bin/env bash\nprintf '%s\\n' \"$@\" >> '{}'\nexec clang \"$@\"\n",
            log_path.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&fake_cc).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_cc, perms).unwrap();
    }
    let fake_sysroot = project.0.join("custom-sysroot");
    let _ = project.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--cc",
            fake_cc.to_str().unwrap(),
            "--sysroot",
            fake_sysroot.to_str().unwrap(),
            "--emit",
            "obj",
            "--out",
            "main.o",
        ],
        0,
    );
    let logged = fs::read_to_string(&log_path).unwrap_or_default();
    let expected_flag = format!("--sysroot={}", fake_sysroot.display());
    assert!(
        logged.lines().any(|line| line == expected_flag),
        "expected {expected_flag} in compiler invocations, got:\n{logged}"
    );
}

#[test]
fn test_v2_3a4_26_runtime_offsetof_and_compound_literal_native_exec() {
    // TEST-V2-3A4-26: End-to-end native execution via `utiny --std gnu11` verifying
    // runtime `__builtin_offsetof` container_of recovery and compound-literal global init.
    // Note: placed in utiny-cli/tests/compiler_cli.rs because utiny-backend-llvm has no
    // dependency on utiny-frontend-c or utiny-cli (R5 forbids editing Cargo.toml).
    let src = r#"
struct hlist_node { void *next, *pprev; };
struct task { long pad[4]; struct hlist_node pid_links[4]; };
struct inner { short x; int arr[3]; };
struct outer { int a; struct inner items[4]; };

static unsigned long off_fn(int type) {
    return __builtin_offsetof(struct task, pid_links[(type)]);
}

static struct task *recover(struct hlist_node *n, int type) {
    return (struct task *)((char *)n - off_fn(type));
}

static unsigned long nested_off(int i, int j) {
    return __builtin_offsetof(struct outer, items[i].arr[j]);
}

static void cb(void *p) {
    int *out = (int *)p;
    *out += 13;
}

struct work { int flags; void (*func)(void *); };
struct work g_work = (struct work){ .flags = 7, .func = cb };

struct bwork { unsigned a:3; void (*func)(void *); };
struct bwork g_bwork = (struct bwork){ .a = 5, .func = cb };

int *p_cl = (int[]){ 1, 2 };

int main(void) {
    struct task t;
    for (int i = 0; i < 4; i++) {
        if (recover(&t.pid_links[i], i) != &t) {
            return 10 + i;
        }
    }
    struct outer o;
    for (int i = 0; i < 4; i++) {
        for (int j = 0; j < 3; j++) {
            unsigned long want = (unsigned long)((char *)&o.items[i].arr[j] - (char *)&o);
            if (nested_off(i, j) != want) {
                return 20 + i * 3 + j;
            }
        }
    }
    if (g_work.flags != 7 || g_work.func != cb) {
        return 40;
    }
    int acc = 0;
    g_work.func(&acc);
    if (acc != 13) {
        return 41;
    }
    if (g_bwork.a != 5 || g_bwork.func != cb) {
        return 42;
    }
    g_bwork.func(&acc);
    if (acc != 26) {
        return 43;
    }
    if (p_cl[0] != 1 || p_cl[1] != 2) {
        return 44;
    }
    return 0;
}
"#;
    let project = Project::new("c11/0.3", "main.c", src);
    let _ = project.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--std",
            "gnu11",
            "--out",
            "b26.bin",
        ],
        0,
    );
    let executed = Command::new(project.0.join("b26.bin")).output().unwrap();
    assert_eq!(
        executed.status.code(),
        Some(0),
        "b26.bin exited with {:?} (stderr: {})",
        executed.status.code(),
        String::from_utf8_lossy(&executed.stderr)
    );
}

#[test]
fn test_v2_3a4_27_wider_tied_asm_input_native_exec() {
    let src = r#"
#include <stdint.h>

__attribute__((noinline))
static int check_tied_ptr(void *ptr, unsigned long *observed_out) {
    int ret;
    unsigned long observed = 0;
    asm volatile("movq %%rcx, %1"
                 : "=c"(ret), "=r"(observed)
                 : "0"(ptr));
    *observed_out = observed;
    return ret;
}

__attribute__((noinline))
static int check_tied_u64(unsigned long x, unsigned long *observed_out) {
    int ret;
    unsigned long observed = 0;
    asm volatile("movq %%rax, %1"
                 : "=a"(ret), "=r"(observed)
                 : "0"(x));
    *observed_out = observed;
    return ret;
}

int main(void) {
    unsigned long raw = 0x00007ffc12345678ULL;
    unsigned long observed = 0;
    int ret = check_tied_ptr((void *)(uintptr_t)raw, &observed);
    if (observed != 0x00007ffc12345678ULL) {
        return 1;
    }
    if (ret != 0x12345678) {
        return 2;
    }
    unsigned long observed2 = 0;
    int ret2 = check_tied_u64(raw, &observed2);
    if (observed2 != 0x00007ffc12345678ULL) {
        return 3;
    }
    if (ret2 != 0x12345678) {
        return 4;
    }
    return 0;
}
"#;
    let project = Project::new("c11/0.3", "main.c", src);
    let _ = project.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--std",
            "gnu11",
            "--out",
            "b27.bin",
        ],
        0,
    );
    let executed = Command::new(project.0.join("b27.bin")).output().unwrap();
    assert_eq!(
        executed.status.code(),
        Some(0),
        "b27.bin exited with {:?} (stderr: {})",
        executed.status.code(),
        String::from_utf8_lossy(&executed.stderr)
    );
}

/// TEST-V2-W4-SANITIZE-01: `utiny build --sanitize address,undefined` compiles
/// and runs a clean C program (exit 0), catches a heap-buffer-overflow under
/// ASan on C11 (`sanitize_address`), and catches signed integer overflow under
/// UBSan on `cpp20/0.1` (forwarded to `clang++`; note C11 IR lowering does not
/// yet emit frontend `__ubsan_handle_*` instrumentation).
#[test]
fn test_v2_w4_sanitize_01_asan_ubsan_clean_and_fault_detection() {
    let clean = Project::new(
        "c11/0.3",
        "main.c",
        "#include <stdlib.h>\nint main(void) {\n    int *p = (int *)malloc(4 * sizeof(int));\n    if (!p) return 2;\n    p[0] = 40;\n    p[3] = 2;\n    int res = (p[0] + p[3] == 42) ? 0 : 1;\n    free(p);\n    return res;\n}\n",
    );
    let _ = clean.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--sanitize",
            "address,undefined",
            "--out",
            "clean.bin",
        ],
        0,
    );
    let clean_run = Command::new(clean.0.join("clean.bin"))
        .env("ASAN_OPTIONS", "detect_leaks=0:symbolize=0")
        .output()
        .expect("run clean sanitized binary");
    assert_eq!(
        clean_run.status.code(),
        Some(0),
        "clean sanitized binary failed: stderr={}",
        String::from_utf8_lossy(&clean_run.stderr)
    );

    let heap_oob = Project::new(
        "c11/0.3",
        "main.c",
        "#include <stdlib.h>\nint main(void) {\n    volatile int *p = (volatile int *)malloc(2 * sizeof(int));\n    if (!p) return 2;\n    p[0] = 1;\n    int v = p[5];\n    free((void *)p);\n    return v;\n}\n",
    );
    let _ = heap_oob.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--sanitize",
            "address,undefined",
            "--out",
            "oob.bin",
        ],
        0,
    );
    let oob_run = Command::new(heap_oob.0.join("oob.bin"))
        .env("ASAN_OPTIONS", "detect_leaks=0:symbolize=0")
        .output()
        .expect("run oob sanitized binary");
    assert!(
        !oob_run.status.success(),
        "ASan must fail on heap-buffer-overflow, got exit {:?}",
        oob_run.status.code()
    );
    let oob_err = String::from_utf8_lossy(&oob_run.stderr);
    assert!(
        oob_err.contains("AddressSanitizer") && oob_err.contains("heap-buffer-overflow"),
        "expected AddressSanitizer heap-buffer-overflow report, got: {oob_err}"
    );

    let ub_overflow = Project::new(
        "cpp20/0.1",
        "main.cpp",
        "int add_signed(int a, int b) { return a + b; }\nint main() {\n    volatile int a = 2147483647;\n    volatile int b = 1;\n    return add_signed(a, b) == 0 ? 1 : 0;\n}\n",
    );
    let _ = ub_overflow.command(
        &[
            "build",
            "--manifest",
            "project.json",
            "--sanitize",
            "address,undefined",
            "--out",
            "ub.bin",
        ],
        0,
    );
    let ub_run = Command::new(ub_overflow.0.join("ub.bin"))
        .env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=0")
        .env("ASAN_OPTIONS", "detect_leaks=0:symbolize=0")
        .output()
        .expect("run ub sanitized binary");
    assert!(
        !ub_run.status.success(),
        "UBSan must fail on signed integer overflow, got exit {:?}",
        ub_run.status.code()
    );
    let ub_err = String::from_utf8_lossy(&ub_run.stderr);
    assert!(
        ub_err.contains("runtime error:") && ub_err.contains("signed integer overflow"),
        "expected UBSan signed integer overflow report, got: {ub_err}"
    );
}

// TEST-V2-W10-10D-COV-CLI-01
#[test]
fn test_v2_w10_10d_cov_cli_usage_edges() {
    let bin = env!("CARGO_BIN_EXE_utiny");

    // 1. --explain combined with a subcommand
    let out = Command::new(bin)
        .args(["--explain", "E-C-TYPE", "check"])
        .output()
        .expect("run cli");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--explain cannot be combined"));

    // 2. No subcommand / no --explain
    let out = Command::new(bin).output().expect("run cli");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("expected check, build, graph"));

    // 3. --error-format json with usage error
    let out = Command::new(bin)
        .args(["--error-format", "json"])
        .output()
        .expect("run cli");
    assert_eq!(out.status.code(), Some(2));
    let err_json: serde_json::Value =
        serde_json::from_slice(&out.stderr).expect("json usage error");
    assert_eq!(err_json["level"], "error");

    // 4. Duplicate flag
    let out = Command::new(bin)
        .args(["check", "--manifest", "a.json", "--manifest", "b.json"])
        .output()
        .expect("run cli");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("duplicate argument"));

    // 5. Missing required argument (--out for build)
    let out = Command::new(bin)
        .args(["build", "--manifest", "a.json"])
        .output()
        .expect("run cli");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("missing required argument"));

    // 6. `utiny abi` missing subcommand
    let out = Command::new(bin).args(["abi"]).output().expect("run cli");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("expected abi header or dump"));

    // 7. `utiny abi bogus`
    let out = Command::new(bin)
        .args(["abi", "bogus"])
        .output()
        .expect("run cli");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("expected abi header or dump (got abi bogus)")
    );

    // 8. Removed `utiny run`
    let out = Command::new(bin).args(["run"]).output().expect("run cli");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("`utiny run` has been removed"));
}
