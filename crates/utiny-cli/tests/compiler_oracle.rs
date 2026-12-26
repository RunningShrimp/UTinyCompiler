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
                r#"{{"language_profile":"{profile}","target":"utiny-vm64-v2","files":[{}]}}"#,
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

#[test]
fn c11_cold_build_run() {
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "6");
}

#[test]
fn go1_cold_build_run() {
    let project = Project::new("go1/0.2", "main.go", "package main\n\nfunc main() {}\n");
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "unit");
}

#[test]
fn go1_run_wraps_typed_int_arithmetic() {
    let source = "package main\n\
                  func main() {\n\
                      var value int32 = 2147483647\n\
                      value = value + 1\n\
                      if value == -2147483648 { return }\n\
                      var zero int32\n\
                      value = value / zero\n\
                  }\n";
    let project = Project::new("go1/0.2", "main.go", source);
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "unit");
}

#[test]
fn go1_run_short_circuits_boolean_operators() {
    let source = "package main\n\
                  func main() {\n\
                      var zero int\n\
                      var skip bool\n\
                      if skip && 1 / zero == 0 { zero = 1 / zero }\n\
                      if !skip || 1 / zero == 0 { return }\n\
                      zero = 1 / zero\n\
                  }\n";
    let project = Project::new("go1/0.2", "main.go", source);
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "unit");
}

#[test]
fn repeated_builds_produce_identical_artifacts() {
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 6; }\n");
    let first = project.root.join("first.utir");
    let second = project.root.join("second.utir");

    assert_exit(&project.build(&first), 0);
    assert_exit(&project.build(&second), 0);
    assert_eq!(
        fs::read(first).expect("read first artifact"),
        fs::read(second).expect("read second artifact")
    );
}

#[test]
fn c11_artifact_runs_after_sources_are_removed() {
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 256; }\n");
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);
    fs::remove_file(&project.source).expect("remove fixture source");
    fs::remove_file(&project.manifest).expect("remove fixture manifest");

    assert_result(&project.run(&artifact), "256");
}

#[test]
fn failed_build_preserves_previous_artifact() {
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);
    let before = fs::read(&artifact).expect("read previous artifact");
    fs::write(&project.source, "int main(void) { return ; }\n").expect("write invalid source");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "main.c");
    assert_eq!(
        fs::read(&artifact).expect("read protected artifact"),
        before
    );
}

#[test]
fn failed_build_does_not_create_an_artifact() {
    let project = Project::new("go1/0.2", "main.go", "package main\nfunc main( {}\n");
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "main.go");
    assert!(!artifact.exists());
}

#[test]
fn run_checks_expected_snapshot_and_digest() {
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 6; }\n");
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

#[test]
fn run_rejects_a_tampered_artifact() {
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);
    let original = fs::read_to_string(&artifact).expect("read artifact");
    let marker = "\"bits\":6";
    assert!(
        original.contains(marker),
        "artifact must contain the C11 return constant"
    );
    fs::write(&artifact, original.replacen(marker, "\"bits\":7", 1))
        .expect("mutate artifact payload");

    let failed = project.run(&artifact);
    assert_exit(&failed, 2);
    assert_stderr(&failed, "digest");
    assert!(failed.stdout.is_empty());
}

#[test]
fn build_checks_all_listed_translation_units() {
    let project = Project::with_files(
        "c11/0.2",
        &[
            ("main.c", "int main(void) { return 6; }"),
            ("unused.c", "invalid C11"),
        ],
    );
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "unused.c:");
    assert_stderr(&failed, "E-C11-SYNTAX");
    assert!(!artifact.exists());
}

#[test]
fn invalid_run_option_returns_usage_error() {
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 6; }\n");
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

// TEST-IR-05: C11 `return 6;` executes in 2 VM v2 steps (constant + return).
#[test]
fn run_enforces_max_steps_at_instruction_boundary() {
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 6; }\n");
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);

    assert_result(&project.run_with_max_steps(&artifact, "2"), "6");
    let exhausted = project.run_with_max_steps(&artifact, "1");
    assert_exit(&exhausted, 1);
    assert_stderr(&exhausted, "error[E-VM-BUDGET]:");
    assert!(exhausted.stdout.is_empty());
}

#[test]
fn malformed_manifest_is_rejected_before_publishing() {
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 6; }\n");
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
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 6; }\n");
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
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return 6; }\n");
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
    let project = Project::new("c11/0.2", "main.c", "int main(void) { return ; }\n");
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("error[E-TYPE-RETURN]:"), "stderr: {stderr}");
    assert!(stderr.contains("--> main.c:1:18"), "stderr: {stderr}");
    assert!(!artifact.exists());
}

#[test]
fn type_diagnostic_reports_expected_and_actual_context() {
    let project = Project::new(
        "go1/0.2",
        "main.go",
        "package main\nfunc main() { if 1 { return } }\n",
    );
    let artifact = project.root.join("program.utir");

    let failed = project.build(&artifact);
    assert_exit(&failed, 1);
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        stderr.contains("error[E-TYPE-OPERATOR]:"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("expected `bool`, found `int`"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("--> main.go:2:18"), "stderr: {stderr}");
    assert!(!artifact.exists());
}

#[test]
fn runtime_fault_reports_runtime_category_and_source_context() {
    let project = Project::new(
        "go1/0.2",
        "main.go",
        "package main\nfunc main() { var zero int; zero = 1 / zero }\n",
    );
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    let failed = project.run(&artifact);
    assert_exit(&failed, 1);
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        stderr.contains("error[E-VM-DIVIDE-BY-ZERO]:"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("main.go:50..51"), "stderr: {stderr}");
    assert!(failed.stdout.is_empty());
}

// TEST-IR-06: C11 checked overflow is a runtime fault at the arithmetic expression span.
#[test]
fn c11_overflow_reports_the_operator_span() {
    let source = "int value(int a) { return a + 1; }\n";
    let project = Project::with_files(
        "c11/0.2",
        &[
            (
                "entry.c",
                "int value(int a); int main(void) { return value(2147483647); }",
            ),
            ("value.c", source),
        ],
    );
    let artifact = project.root.join("program.utir");
    assert_exit(&project.build(&artifact), 0);

    let failed = project.run(&artifact);
    assert_exit(&failed, 1);
    assert_stderr(&failed, "error[E-VM-OVERFLOW]:");
    // C11/IR v2 attributes runtime overflow to the full binary expression `a + 1`.
    let expr = "a + 1";
    let start = source.find(expr).unwrap();
    assert_stderr(&failed, &format!("value.c:{start}..{}", start + expr.len()));
}

#[test]
fn check_accepts_both_profiles_without_main() {
    for (profile, filename, source) in [
        ("c11/0.2", "lib.c", "int answer(void) { return 42; }\n"),
        (
            "go1/0.2",
            "lib.go",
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
fn check_rejects_invalid_go1_types_without_publishing() {
    let project = Project::new(
        "go1/0.2",
        "lib.go",
        "package library\nfunc answer() int { return true }\n",
    );

    let failed = project.check();
    assert_exit(&failed, 1);
    assert_stderr(&failed, "error[E-TYPE-RETURN]:");
    assert_stderr(&failed, "expected `int`, found `bool`");
    assert_stderr(&failed, "lib.go:2:28");
    assert!(!project.root.join("program.utir").exists());
    assert!(project.root.join(".utiny/cache/parse-v1").is_dir());
}

#[test]
fn c11_multifile_build_calls_a_function_with_a_visible_prototype() {
    let project = Project::with_files(
        "c11/0.2",
        &[
            (
                "main.c",
                "int minus(int left, int right); int main(void) { return 1 + minus(44, 3); }",
            ),
            ("math.c", "int minus(int a, int b) { return a - b; }"),
        ],
    );
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "42");
}

#[test]
fn c11_run_sums_with_a_three_clause_loop() {
    let source = "int sum_to(int n);\n\
                  int main(void) { return sum_to(3); }\n\
                  int sum_to(int n) {\n\
                      int total = 0;\n\
                      for (int i = 1; i <= n; i = i + 1) { total = total + i; }\n\
                      return total;\n\
                  }\n";
    let project = Project::new("c11/0.2", "main.c", source);
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "6");
}

#[test]
fn go1_multifile_build_links_package_functions() {
    let project = Project::with_files(
        "go1/0.2",
        &[
            (
                "main.go",
                "package main\nfunc main() {\n if minus(44, 2) == 42 { return }\n var zero int\n zero = 1 / zero\n}\n",
            ),
            (
                "math.go",
                "package main\nfunc minus(a, b int) int { return a - b }\n",
            ),
        ],
    );
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "unit");
}

#[test]
fn go1_run_sums_with_a_three_clause_loop() {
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
    let project = Project::new("go1/0.2", "main.go", source);
    let artifact = project.root.join("program.utir");

    assert_exit(&project.build(&artifact), 0);
    assert_result(&project.run(&artifact), "unit");
}

#[test]
fn run_honors_explicit_call_depth_limit() {
    let project = Project::new(
        "go1/0.2",
        "main.go",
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

// TEST-IR-06: Source locals at the target limit check and build, and overflow is located.
#[test]
fn t04_local_slot_limit_is_consistent_for_check_and_build() {
    use std::fmt::Write as _;

    for (profile, filename, entry, end, expected_line) in [
        (
            "c11/0.2",
            "main.c",
            "int main(void) {\n",
            "return 0;\n}\n",
            1026,
        ),
        (
            "go1/0.2",
            "main.go",
            "package main\nfunc main() {\n",
            "}\n",
            1027,
        ),
    ] {
        let mut source = entry.to_owned();
        for index in 0..1024 {
            if profile == "go1/0.2" {
                writeln!(source, "var x{index} int; _ = x{index}").unwrap();
            } else {
                writeln!(source, "int x{index} = 0;").unwrap();
            }
        }
        let boundary = Project::new(profile, filename, &format!("{source}{end}"));
        assert_exit(&boundary.check(), 0);
        assert_exit(&boundary.build(&boundary.root.join("program.utir")), 0);

        if profile == "go1/0.2" {
            // Omit `_ = x1024` so E-LOCAL-SLOT-LIMIT is reported without a cascading E-GO1-BIND.
            writeln!(source, "var x1024 int").unwrap();
        } else {
            writeln!(source, "int x1024 = 0;").unwrap();
        }
        source.push_str(end);
        let project = Project::new(profile, filename, &source);
        let artifact = project.root.join("program.utir");
        for failed in [project.check(), project.build(&artifact)] {
            assert_exit(&failed, 1);
            assert_stderr(&failed, "error[E-LOCAL-SLOT-LIMIT]:");
            assert_stderr(&failed, &format!("--> {filename}:{expected_line}:"));
            assert_stderr(&failed, "expected `1024`, found `1025`");
        }
        assert!(!artifact.exists());
    }
}
