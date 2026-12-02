use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_PROJECT: AtomicU64 = AtomicU64::new(0);

struct Project {
    root: PathBuf,
    source: PathBuf,
    manifest: PathBuf,
}

impl Project {
    fn new(profile: &str, filename: &str, source: &str) -> Self {
        Self::with_files(profile, &[(filename, source)])
    }

    fn with_files(profile: &str, sources: &[(&str, &str)]) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let sequence = NEXT_PROJECT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "utiny-compiler-oracle-{}-{nanos}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&root).expect("create project directory");
        let source_path = root.join(sources[0].0);
        let manifest = root.join("project.json");
        for (name, source) in sources {
            fs::write(root.join(name), source).expect("write source file");
        }
        let files = sources
            .iter()
            .map(|(name, _)| format!("\"{name}\""))
            .collect::<Vec<_>>();
        fs::write(
            &manifest,
            format!(
                r#"{{"language_profile":"{profile}","target":"utiny-vm32-v1","files":[{}]}}"#,
                files.join(",")
            ),
        )
        .expect("write project manifest");
        Self {
            root,
            source: source_path,
            manifest,
        }
    }

    fn check(&self) -> Output {
        self.command([
            OsStr::new("check"),
            OsStr::new("--manifest"),
            self.manifest.as_os_str(),
        ])
    }

    fn build(&self, path: &Path) -> Output {
        let cache = self.root.join("cache");
        self.command([
            OsStr::new("--cache-dir"),
            cache.as_os_str(),
            OsStr::new("build"),
            OsStr::new("--manifest"),
            self.manifest.as_os_str(),
            OsStr::new("--out"),
            path.as_os_str(),
        ])
    }

    fn run(&self, path: &Path) -> Output {
        self.command([
            OsStr::new("run"),
            OsStr::new("--artifact"),
            path.as_os_str(),
        ])
    }

    fn run_with_max_steps(&self, path: &Path, max_steps: &str) -> Output {
        self.command([
            OsStr::new("run"),
            OsStr::new("--artifact"),
            path.as_os_str(),
            OsStr::new("--max-steps"),
            OsStr::new(max_steps),
        ])
    }

    fn command(&self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Output {
        Command::new(env!("CARGO_BIN_EXE_utiny"))
            .current_dir(&self.root)
            .args(args)
            .output()
            .expect("execute utiny binary")
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn assert_exit(output: &Output, code: i32) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_result(output: &Output, value: &str) {
    assert_exit(output, 0);
    let stdout = std::str::from_utf8(&output.stdout).expect("output must be UTF-8");
    let expected = format!("language_result: {value}");
    assert!(stdout.lines().any(|line| line == expected), "{stdout}");
}

fn assert_stderr(output: &Output, expected: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(expected), "stderr: {stderr}");
}

fn output_field<'a>(output: &'a Output, key: &str) -> &'a str {
    let stdout = std::str::from_utf8(&output.stdout).expect("output must be UTF-8");
    let prefix = format!("{key}: ");
    stdout
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("missing {key} in stdout: {stdout}"))
}

// TEST-IR-05: CLI builds a C0 program and the VM returns the source value.
#[test]
fn c0_cold_build_run() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "6");
}

// TEST-IR-05: Go0's main completes without a language value.
#[test]
fn go0_cold_build_run() {
    let project = Project::new("go0/0.1", "main.go0", "package main\n\nfunc main() {}\n");
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "unit");
}

// TEST-IR-05: Returning before the fault demonstrates the wrapped value.
#[test]
fn go0_run_wraps_typed_i32_arithmetic() {
    let source = "package main\n\
                  func main() {\n\
                      var value int = 2147483647\n\
                      value = value + 1\n\
                      if value == -2147483648 { return }\n\
                      var zero int\n\
                      value = value / zero\n\
                  }\n";
    let project = Project::new("go0/0.1", "main.go0", source);
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "unit");
}

// TEST-IR-05: Evaluating the right operand of either logical operator would fault.
#[test]
fn go0_run_short_circuits_boolean_operators() {
    let source = "package main\n\
                  func main() {\n\
                      var zero int\n\
                      var skip bool\n\
                      if skip && 1 / zero == 0 { zero = 1 / zero }\n\
                      if !skip || 1 / zero == 0 { return }\n\
                      zero = 1 / zero\n\
                  }\n";
    let project = Project::new("go0/0.1", "main.go0", source);
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "unit");
}

// TEST-IR-05: Snapshot and payload identity do not depend on the output path.
#[test]
fn repeated_builds_produce_identical_artifacts() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 6; }\n");
    let first = project.root.join("first.utir");
    let second = project.root.join("second.utir");

    assert_exit(&project.build(&first), 0);
    assert_exit(&project.build(&second), 0);
    assert_eq!(
        fs::read(first).expect("read first artifact"),
        fs::read(second).expect("read second artifact")
    );
}

// TEST-IR-05: The artifact runs independently of its source and manifest.
#[test]
fn c0_artifact_runs_after_sources_are_removed() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 256; }\n");
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);
    fs::remove_file(&project.source).expect("remove fixture source");
    fs::remove_file(&project.manifest).expect("remove fixture manifest");

    assert_result(&project.run(&artifact), "256");
}

// TEST-IR-06: A compile failure preserves an earlier successful artifact.
#[test]
fn failed_build_preserves_previous_artifact() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);
    let before = fs::read(&artifact).expect("read previous artifact");
    fs::write(&project.source, "int main(void) { return ; }\n").expect("write invalid source");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "main.c0");
    assert_eq!(
        fs::read(&artifact).expect("read protected artifact"),
        before
    );
}

// TEST-IR-06: A failed build into a new path publishes nothing.
#[test]
fn failed_build_does_not_create_an_artifact() {
    let project = Project::new("go0/0.1", "main.go0", "package main\nfunc main( {}\n");
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "main.go0");
    assert!(!artifact.exists());
}

// TEST-IR-05: Running with the build's identity succeeds. Another identity is rejected.
#[test]
fn run_checks_expected_snapshot_and_digest() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");
    let build = project.build(&artifact);
    assert_exit(&build, 0);
    let snapshot = output_field(&build, "snapshot_id");
    let digest = output_field(&build, "artifact_digest");
    let different_hash = format!("sha256:{}", "0".repeat(64));
    let run = |expected_snapshot: &str, expected_digest: &str| {
        project.command([
            OsStr::new("run"),
            OsStr::new("--artifact"),
            artifact.as_os_str(),
            OsStr::new("--expect-snapshot"),
            OsStr::new(expected_snapshot),
            OsStr::new("--expect-digest"),
            OsStr::new(expected_digest),
        ])
    };

    assert_result(&run(snapshot, digest), "6");
    for (snapshot, digest, field) in [
        (different_hash.as_str(), digest, "snapshot"),
        (snapshot, different_hash.as_str(), "digest"),
    ] {
        let failed = run(snapshot, digest);
        assert_exit(&failed, 2);
        assert_stderr(&failed, field);
        assert!(failed.stdout.is_empty());
    }
}

// TEST-IR-02: A valid JSON payload edited after build is rejected before VM execution.
#[test]
fn run_rejects_a_tampered_artifact() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);
    let original = fs::read_to_string(&artifact).expect("read artifact");
    let marker = "\"value\": 6";
    assert!(
        original.contains(marker),
        "artifact must contain the C0 return constant"
    );
    fs::write(&artifact, original.replacen(marker, "\"value\": 7", 1))
        .expect("mutate artifact payload");

    let failed = project.run(&artifact);
    assert_exit(&failed, 2);
    assert_stderr(&failed, "digest");
    assert!(failed.stdout.is_empty());
}

#[test]
fn build_checks_all_listed_translation_units() {
    let project = Project::with_files(
        "c0-safe/0.1",
        &[
            ("main.c0", "int main(void) { return 6; }"),
            ("unused.c0", "invalid C0"),
        ],
    );
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "unused.c0:");
    assert_stderr(&failed, "E-C0-SYNTAX");
    assert!(!artifact.exists());
}

// TEST-IR-05: The CLI reports malformed usage with the command-line error status.
#[test]
fn invalid_run_option_returns_usage_error() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);

    let failed = project.command([
        OsStr::new("run"),
        OsStr::new("--artifact"),
        artifact.as_os_str(),
        OsStr::new("--max-steps"),
        OsStr::new("not-a-number"),
    ]);
    assert_exit(&failed, 2);
    assert_stderr(&failed, "max-steps");
    assert!(failed.stdout.is_empty());
}

// TEST-IR-05: One instruction and the Return terminator each consume one step.
#[test]
fn run_enforces_max_steps_at_instruction_boundary() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);

    assert_result(&project.run_with_max_steps(&artifact, "2"), "6");
    let exhausted = project.run_with_max_steps(&artifact, "1");
    assert_exit(&exhausted, 1);
    assert_stderr(&exhausted, "budget");
    assert!(exhausted.stdout.is_empty());
}

#[test]
fn malformed_manifest_is_rejected_before_publishing() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");
    fs::write(&project.manifest, "{").expect("write malformed manifest");

    let failed = project.build(&artifact);
    assert_exit(&failed, 2);
    assert_stderr(&failed, "E-MANIFEST-DECODE");
    assert!(failed.stdout.is_empty());
    assert!(!artifact.exists());
}

#[test]
fn conflicting_build_options_are_rejected_before_publishing() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 6; }\n");
    let first = project.root.join("first.utir");
    let second = project.root.join("second.utir");

    let failed = project.command([
        OsStr::new("build"),
        OsStr::new("--manifest"),
        project.manifest.as_os_str(),
        OsStr::new("--out"),
        first.as_os_str(),
        OsStr::new("--out"),
        second.as_os_str(),
    ]);
    assert_exit(&failed, 2);
    assert_stderr(&failed, "--out");
    assert!(failed.stdout.is_empty());
    assert!(!first.exists());
    assert!(!second.exists());
}

#[test]
fn failed_artifact_publish_cleans_up_temporary_output() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return 6; }\n");
    let output_dir = project.root.join("output");
    let artifact = output_dir.join("program.utir");
    fs::create_dir_all(&artifact).expect("create directory at the output path");
    let preserved = artifact.join("preserve-me.txt");
    fs::write(&preserved, "keep").expect("write existing file");

    let failed = project.build(&artifact);
    assert_exit(&failed, 2);
    assert_stderr(&failed, "E-ARTIFACT-WRITE");
    assert!(failed.stdout.is_empty());
    assert_eq!(fs::read(&preserved).expect("read preserved file"), b"keep");
    let entries: Vec<_> = fs::read_dir(&output_dir)
        .expect("read output directory")
        .map(|entry| entry.expect("read directory entry").path())
        .collect();
    assert_eq!(entries, [artifact]);
}

#[test]
fn source_diagnostic_reports_structured_context() {
    let project = Project::new("c0-safe/0.1", "main.c0", "int main(void) { return ; }\n");
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("E-C0-SYNTAX"), "stderr: {stderr}");
    assert!(stderr.contains("category=user_source"), "stderr: {stderr}");
    assert!(stderr.contains("stage=parse"), "stderr: {stderr}");
    assert!(stderr.contains("main.c0:24..25:"), "stderr: {stderr}");
    assert!(!artifact.exists());
}

#[test]
fn type_diagnostic_reports_expected_and_actual_context() {
    let project = Project::new(
        "go0/0.1",
        "main.go0",
        "package main\nfunc main() { if 1 { return } }\n",
    );
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("E-GO0-TYPE"), "stderr: {stderr}");
    assert!(stderr.contains("category=user_source"), "stderr: {stderr}");
    assert!(stderr.contains("stage=type_check"), "stderr: {stderr}");
    assert!(stderr.contains("expected=\"bool\""), "stderr: {stderr}");
    assert!(stderr.contains("actual=\"int\""), "stderr: {stderr}");
    assert!(
        stderr.contains("constraint_id=operator.conditions"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("main.go0:30..31:"), "stderr: {stderr}");
    assert!(!artifact.exists());
}

#[test]
fn runtime_fault_reports_runtime_category_and_source_context() {
    let project = Project::new(
        "go0/0.1",
        "main.go0",
        "package main\nfunc main() { var zero int; zero = 1 / zero }\n",
    );
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    let failed = project.run(&artifact);
    assert_exit(&failed, 1);
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("E-VM-DIVIDE-BY-ZERO"), "stderr: {stderr}");
    assert!(
        stderr.contains("category=runtime_fault"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("stage=runtime"), "stderr: {stderr}");
    assert!(stderr.contains("main.go0:50..51:"), "stderr: {stderr}");
    assert!(failed.stdout.is_empty());
}

// TEST-IR-06: C0 checked overflow is a runtime fault at the operator.
#[test]
fn c0_overflow_reports_the_operator_span() {
    let source = "int value(void) { return 2147483647 + 1; }\n";
    let project = Project::with_files(
        "c0-safe/0.1",
        &[
            (
                "entry.c0",
                "int value(void); int main(void) { return value(); }",
            ),
            ("value.c0", source),
        ],
    );
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);

    let failed = project.run(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "E-VM-OVERFLOW");
    assert_stderr(&failed, "category=runtime_fault");
    let operator = source.find('+').unwrap();
    assert_stderr(&failed, &format!("value.c0:{operator}..{}:", operator + 1));
}

// TEST-IR-05: Library projects are checked without an executable entry or output.
#[test]
fn check_accepts_both_profiles_without_main() {
    for (profile, filename, source) in [
        ("c0-safe/0.1", "lib.c0", "int answer(void) { return 42; }\n"),
        (
            "go0/0.1",
            "lib.go0",
            "package library\nfunc answer() int { return 42 }\n",
        ),
    ] {
        let project = Project::new(profile, filename, source);
        let artifact = project.root.join("program.utir");
        let checked = project.check();
        assert_exit(&checked, 0);
        assert!(output_field(&checked, "snapshot_id").starts_with("sha256:"));
        assert!(!artifact.exists());
        assert!(project.root.join(".utiny/cache/parse-v1").is_dir());
        assert_exit(&project.build(&artifact), 1);
        assert!(!artifact.exists());
    }
}

#[test]
fn check_rejects_invalid_go0_types_without_publishing() {
    let project = Project::new(
        "go0/0.1",
        "lib.go0",
        "package library\nfunc answer() int { return true }\n",
    );

    let failed = project.check();
    assert_exit(&failed, 1);
    assert_stderr(&failed, "E-GO0-TYPE");
    assert_stderr(&failed, "lib.go0:");
    assert!(!project.root.join("program.utir").exists());
    assert!(project.root.join(".utiny/cache/parse-v1").is_dir());
}

#[test]
fn c0_multifile_build_calls_a_function_with_a_visible_prototype() {
    let project = Project::with_files(
        "c0-safe/0.1",
        &[
            (
                "main.c0",
                "int minus(int left, int right); int main(void) { return 1 + minus(44, 3); }",
            ),
            ("math.c0", "int minus(int a, int b) { return a - b; }"),
        ],
    );
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "42");
}

// TEST-IR-05: The C0 syntax reference's three-clause loop sums 1 through 3.
#[test]
fn c0_run_sums_with_a_three_clause_loop() {
    let source = "int sum_to(int n);\n\
                  int main(void) { return sum_to(3); }\n\
                  int sum_to(int n) {\n\
                      int total = 0;\n\
                      for (int i = 1; i <= n; i = i + 1) { total = total + i; }\n\
                      return total;\n\
                  }\n";
    let project = Project::new("c0-safe/0.1", "main.c0", source);
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "6");
}

// TEST-IR-06: A definition in a different file cannot supply a visible C0 prototype.
#[test]
fn c0_build_rejects_cross_file_calls_without_a_prototype() {
    let project = Project::with_files(
        "c0-safe/0.1",
        &[
            ("main.c0", "int main(void) { return answer(); }"),
            ("math.c0", "int answer(void) { return 42; }"),
        ],
    );
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "main.c0:");
    assert_stderr(&failed, "E-C0-DECLARATION");
    assert_stderr(&failed, "constraint_id=decl.function");
    assert!(!artifact.exists());
}

// TEST-IR-06: Argument diagnostics identify the call, the declaration, and the counts.
#[test]
fn c0_build_reports_cross_file_call_type_error() {
    let project = Project::with_files(
        "c0-safe/0.1",
        &[
            (
                "main.c0",
                "int answer(int x); int main(void) { return answer(); }",
            ),
            ("math.c0", "int answer(int x) { return x; }"),
        ],
    );
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "main.c0:");
    assert_stderr(&failed, "math.c0:");
    assert_stderr(&failed, "function declared here");
    assert_stderr(&failed, "E-C0-CALL-TYPE");
    assert_stderr(&failed, "stage=type_check");
    assert_stderr(&failed, "expected=1");
    assert_stderr(&failed, "actual=0");
    assert_stderr(&failed, "constraint_id=decl.parameter");
    assert!(!artifact.exists());
}

#[test]
fn go0_multifile_build_links_package_functions() {
    let project = Project::with_files(
        "go0/0.1",
        &[
            (
                "main.go0",
                "package main\nfunc main() {\n if minus(44, 2) == 42 { return }\n var zero int\n zero = 1 / zero\n}\n",
            ),
            (
                "math.go0",
                "package main\nfunc minus(a, b int) int { return a - b }\n",
            ),
        ],
    );
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "unit");
}

// TEST-IR-05: The Go0 syntax reference's loop yields the value checked by main.
#[test]
fn go0_run_sums_with_a_three_clause_loop() {
    let source = "package main\n\
                  func main() {\n\
                      var ok bool = sumTo(3) == 6\n\
                      if ok { return }\n\
                      var zero int\n\
                      zero = 1 / zero\n\
                  }\n\
                  func sumTo(n int) int {\n\
                      total := 0\n\
                      for i := 1; i <= n; i = i + 1 { total = total + i }\n\
                      return total\n\
                  }\n";
    let project = Project::new("go0/0.1", "main.go0", source);
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "unit");
}

// TEST-IR-06: Every Go0 translation unit must declare the same package.
#[test]
fn go0_build_rejects_a_source_in_another_package() {
    let project = Project::with_files(
        "go0/0.1",
        &[
            ("entry.go0", "package main\nfunc main() {}\n"),
            (
                "math.go0",
                "package math\nfunc answer() int { return 42 }\n",
            ),
        ],
    );
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "math.go0:");
    assert_stderr(&failed, "entry.go0:");
    assert_stderr(&failed, "package established here");
    assert_stderr(&failed, "E-GO0-PACKAGE");
    assert_stderr(&failed, "stage=bind");
    assert_stderr(&failed, "constraint_id=project.file_scope");
    assert!(!artifact.exists());
}

#[test]
fn run_honors_explicit_call_depth_limit() {
    let project = Project::new(
        "go0/0.1",
        "main.go0",
        "package main\nfunc main() { recurse() }\nfunc recurse() { recurse() }\n",
    );
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);

    let failed = project.command([
        OsStr::new("run"),
        OsStr::new("--artifact"),
        artifact.as_os_str(),
        OsStr::new("--max-frames"),
        OsStr::new("2"),
        OsStr::new("--max-steps"),
        OsStr::new("5"),
    ]);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "E-VM-FRAME-BUDGET");
}

// TEST-IR-06: Recognized pointer declarations point to the declarator's asterisk.
#[test]
fn t04_recognized_c0_pointer_has_a_feature_diagnostic() {
    for source in [
        "int *address(void); int main(void) { return 0; }",
        "int read(int *value); int main(void) { return 0; }",
        "int main(void) { int **value; return 0; }",
    ] {
        let project = Project::new("c0-safe/0.1", "main.c0", source);
        let artifact = project.root.join("program.utir");
        let failed = project.build(&artifact);
        let star = source.find('*').unwrap();

        assert_exit(&failed, 1);
        assert_stderr(&failed, "E-UNSUPPORTED-FEATURE");
        assert_stderr(&failed, "category=unsupported_feature");
        assert_stderr(&failed, "constraint_id=type.pointer");
        assert_stderr(&failed, &format!("main.c0:{star}..{}:", star + 1));
        assert!(!artifact.exists());
    }
}

// TEST-IR-06: Recognized range clauses identify the unsupported feature and keyword.
#[test]
fn t04_recognized_go0_range_has_a_feature_diagnostic() {
    for clause in ["range 3", "i := range 3", "i, _ = range values"] {
        let source = format!("package main\nfunc main() {{ for {clause} {{}} }}\n");
        let project = Project::new("go0/0.1", "main.go0", &source);
        let artifact = project.root.join("program.utir");
        let failed = project.build(&artifact);
        let range = source.find("range").unwrap();

        assert_exit(&failed, 1);
        assert_stderr(&failed, "E-UNSUPPORTED-FEATURE");
        assert_stderr(&failed, "category=unsupported_feature");
        assert_stderr(&failed, "constraint_id=stmt.range");
        assert_stderr(&failed, &format!("main.go0:{range}..{}:", range + 5));
        assert!(!artifact.exists());
    }

    let malformed = Project::new(
        "go0/0.1",
        "main.go0",
        "package main\nfunc main() { for range {} }\n",
    );
    let failed = malformed.check();
    assert_exit(&failed, 1);
    assert_stderr(&failed, "E-GO0-SYNTAX");
    assert_stderr(&failed, "category=user_source");
}

// TEST-IR-06: Source locals at the target limit check and build, and overflow is located.
#[test]
fn t04_local_slot_limit_is_consistent_for_check_and_build() {
    use std::fmt::Write as _;

    for (profile, filename, entry, declaration, end, temporary) in [
        (
            "c0-safe/0.1",
            "main.c0",
            "int main(void) {\n",
            "int ",
            "return 0;\n}\n",
            "return !x0;\n}\n",
        ),
        (
            "go0/0.1",
            "main.go0",
            "package main\nfunc main() {\n",
            "var ",
            "}\n",
            "if x0 == 0 && x1 == 0 { return }\n}\n",
        ),
    ] {
        let mut source = entry.to_owned();
        let write_declaration = |source: &mut String, index| {
            let initializer = if profile == "go0/0.1" {
                " int"
            } else {
                " = 0;"
            };
            writeln!(source, "{declaration}x{index}{initializer}").unwrap();
        };
        for index in 0..1024 {
            write_declaration(&mut source, index);
        }
        let boundary = Project::new(profile, filename, &format!("{source}{end}"));
        assert_exit(&boundary.check(), 0);
        assert_exit(&boundary.build(&boundary.root.join("program.utir")), 0);

        let lowering = Project::new(profile, filename, &format!("{source}{temporary}"));
        let artifact = lowering.root.join("program.utir");
        assert_exit(&lowering.check(), 0);
        let failed = lowering.build(&artifact);
        assert_exit(&failed, 1);
        assert_stderr(&failed, "E-LOCAL-SLOT-LIMIT");
        assert_stderr(&failed, "category=compiler_limitation");
        assert_stderr(&failed, "constraint_id=target.local_slots");
        assert_stderr(&failed, &format!("{filename}:"));
        assert!(!artifact.exists());

        let start = source.len() + declaration.len();
        write_declaration(&mut source, 1024);
        source.push_str(end);
        let project = Project::new(profile, filename, &source);
        let artifact = project.root.join("program.utir");
        for failed in [project.check(), project.build(&artifact)] {
            assert_exit(&failed, 1);
            assert_stderr(&failed, "E-LOCAL-SLOT-LIMIT");
            assert_stderr(&failed, "category=compiler_limitation");
            assert_stderr(&failed, "constraint_id=target.local_slots");
            assert_stderr(&failed, &format!("{filename}:{start}..{}:", start + 5));
        }
        assert!(!artifact.exists());
    }
}
