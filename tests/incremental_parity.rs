use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

#[path = "common/native_oracle.rs"]
mod native_oracle;

use utiny_backend::codegen::emit_program;
use utiny_backend::spi::CodegenOptions;
use utiny_compiler::{CacheMode, CheckOutcome, CompiledProgram, Manifest, ProjectInput, Session};

#[test]
fn test_inc_01_file_reuse_matches_full_across_edits_for_both_languages() {
    for (profile, extension) in [("c11/0.2", "c"), ("go1/0.2", "go")] {
        let fixture = Fixture::new();
        let is_c = extension == "c";
        let session = Session::new();
        let full_session = Session::new().with_cache_mode(CacheMode::Full);
        let manifest = fixture.0.join("project.json");
        for index in 0..100 {
            let edit = index % 12;
            let value = if edit == 10 { 2 } else { 1 };
            let (input, error) = edited_project(&fixture, profile, extension, index, value);
            fs::write(&manifest, serde_json::to_vec(&input.manifest).unwrap()).unwrap();
            let incremental = session.check_with_mode(&input, CacheMode::Default);
            let full = session.check_with_mode(&input, CacheMode::Full);
            if is_c {
                assert_eq!(full.reuse.modules.hits, 0);
                assert!(!full.reuse.modules.entries.is_empty());
                assert!(
                    full.reuse
                        .modules
                        .entries
                        .iter()
                        .all(|entry| entry.reason == "forced_full")
                );
                assert_eq!(
                    incremental.reuse.modules.hits > 0,
                    index > 0,
                    "{profile} edit {index}"
                );
            } else {
                assert_eq!(full.reuse.hits, 0);
                assert!(!full.reuse.files.is_empty());
                assert!(
                    full.reuse
                        .files
                        .iter()
                        .all(|file| file.reason == "forced_full")
                );
                assert_eq!(
                    incremental.reuse.hits > 0,
                    index > 0,
                    "{profile} edit {index}"
                );
            }
            // Filter to error severity so warnings do not mask errors.
            let code = incremental
                .diagnostics
                .iter()
                .find(|item| item.severity == "error")
                .map(|item| item.code.as_str());
            assert_eq!(code, error, "{profile} edit {index}");
            assert_eq!(incremental.ok, error.is_none(), "{profile} edit {index}");
            assert_equal_checks(&incremental, &full);

            let inc_build = session.build(&input);
            let full_build = full_session.build(&input);
            match (&inc_build, &full_build) {
                (Ok(ib), Ok(fb)) => {
                    assert!(error.is_none(), "{profile} edit {index}");
                    assert_eq!(ib.snapshot_id, fb.snapshot_id);
                    let (inc_ll, full_ll) = match (&ib.program, &fb.program) {
                        (CompiledProgram::V2(inc_ir), CompiledProgram::V2(full_ir)) => (
                            emit_program(inc_ir, &CodegenOptions::default()).unwrap(),
                            emit_program(full_ir, &CodegenOptions::default()).unwrap(),
                        ),
                        (
                            CompiledProgram::V3 { module: inc_m, .. },
                            CompiledProgram::V3 { module: full_m, .. },
                        ) => (
                            utiny_backend_llvm::emit_ssa_module(
                                inc_m,
                                &utiny_backend_llvm::spi::EmitOpts::default(),
                            )
                            .unwrap()
                            .llvm_ir,
                            utiny_backend_llvm::emit_ssa_module(
                                full_m,
                                &utiny_backend_llvm::spi::EmitOpts::default(),
                            )
                            .unwrap()
                            .llvm_ir,
                        ),
                        (a, b) => panic!(
                            "{profile} edit {index}: mismatched program variants {} vs {}",
                            a.artifact_format(),
                            b.artifact_format()
                        ),
                    };
                    assert_eq!(
                        inc_ll, full_ll,
                        "{profile} edit {index} produced different LLVM IR"
                    );
                    if index == 0 || index == 10 {
                        let exec = native_oracle::run_compiled_program_native(
                            &ib.program,
                            None,
                            &[],
                            true,
                        )
                        .unwrap();
                        if is_c {
                            assert_eq!(
                                exec.values,
                                vec![native_oracle::ScalarVal::Int {
                                    signed: true,
                                    width: utiny_ir::v2::types::IntWidth::I32,
                                    bits: value as i64 as u64,
                                }]
                            );
                        } else {
                            assert!(exec.values.is_empty());
                        }
                    }
                }
                (Err(ie), Err(fe)) => {
                    assert!(
                        error.is_some() || (is_c && index % 12 == 7),
                        "{profile} edit {index}"
                    );
                    assert_eq!(
                        serde_json::to_value(&ie.diagnostics).unwrap(),
                        serde_json::to_value(&fe.diagnostics).unwrap()
                    );
                }
                _ => panic!("{profile} edit {index}: incremental vs full build status diverged"),
            }
        }
    }
}

fn edited_project(
    fixture: &Fixture,
    profile: &str,
    extension: &str,
    index: usize,
    value: i32,
) -> (ProjectInput, Option<&'static str>) {
    let edit = index % 12;
    let is_c = extension == "c";
    let call = if edit == 1 { "missing()" } else { "answer()" };
    let (anchor, main, helper, error) = if is_c {
        let prototype = if edit == 9 { "" } else { "int answer(void);" };
        let body = if edit == 8 {
            "int n = 0; { int n = answer(); return n; }".to_owned()
        } else {
            format!("return {call};")
        };
        let error = match edit {
            1 | 9 => Some("E-C-UNDEF"),
            _ => None,
        };
        (
            "int spare(void) { return 0; }",
            format!("{prototype} int main(void) {{ {body} }} /* {index} */"),
            format!("int answer(void) {{ return {value}; }}"),
            error,
        )
    } else {
        let assertion = format!("if n != {value} {{ var zero int; zero = 1 / zero }}");
        let body = if edit == 8 {
            format!("var n int; _ = n; {{ n := answer(); {assertion} }}")
        } else {
            format!("var n int = {call}; {assertion}")
        };
        let package = if edit == 9 { "other" } else { "main" };
        let error = match edit {
            1 | 3 | 7 => Some("E-GO1-BIND"),
            9 => Some("E-GO1-PACKAGE"),
            _ => None,
        };
        (
            "package main\nfunc spare() {}",
            format!("package main\nfunc main() {{ {body} }} // {index}\n"),
            format!("package {package}\nfunc answer() int {{ return {value} }}"),
            error,
        )
    };
    let mut files = Vec::new();
    let mut write = |name: &str, bytes: &str| {
        let path = format!("{name}.{extension}");
        fs::write(fixture.0.join(&path), bytes).unwrap();
        files.push(path);
    };
    write("anchor", anchor);
    write("main", &main);
    if edit == 6 {
        fs::remove_file(fixture.0.join(format!("moved.{extension}"))).unwrap();
    }
    if edit == 8 {
        fs::remove_file(fixture.0.join(format!("duplicate.{extension}"))).unwrap();
    }
    match edit {
        3 => fs::remove_file(fixture.0.join(format!("lib.{extension}"))).unwrap(),
        5 => {
            fs::rename(
                fixture.0.join(format!("lib.{extension}")),
                fixture.0.join(format!("moved.{extension}")),
            )
            .unwrap();
            files.push(format!("moved.{extension}"));
        }
        7 => {
            write("lib", &helper);
            write("duplicate", &helper);
        }
        _ => write("lib", &helper),
    }
    let input = ProjectInput::from_manifest(
        fixture.0.clone(),
        Manifest {
            language_profile: profile.to_owned(),
            target: "native".to_owned(),
            files,
        },
    );
    (input, error)
}

fn assert_equal_checks(incremental: &CheckOutcome, full: &CheckOutcome) {
    assert_eq!(incremental.snapshot_id, full.snapshot_id);
    assert_eq!(incremental.ok, full.ok);
    assert_eq!(
        serde_json::to_value(&incremental.diagnostics).unwrap(),
        serde_json::to_value(&full.diagnostics).unwrap()
    );
}

#[test]
fn test_inc_03_session_reuses_unchanged_bodies_until_declarations_change() {
    for (profile, main, helper) in [
        (
            "c11/0.2",
            "int main(void) { return 1; }",
            "int helper(void) { return 2; }",
        ),
        (
            "go1/0.2",
            "package main\nfunc main() { var n int = 1; _ = n }",
            "package main\nfunc helper() int { return 2 }",
        ),
    ] {
        let fixture = Fixture::new();
        fs::write(fixture.0.join("helper"), helper).unwrap();
        let input = ProjectInput::from_manifest(
            fixture.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: "native".to_owned(),
                files: vec!["main".to_owned(), "helper".to_owned()],
            },
        );
        let session = Session::new();
        let full = Session::new().with_cache_mode(CacheMode::Full);
        for (source, hits) in [
            (main.to_owned(), 0),
            (main.replace('1', "17"), 1),
            (
                format!(
                    "{main}\n{}",
                    helper
                        .replace("helper", "added")
                        .replace("package main\n", "")
                ),
                0,
            ),
        ] {
            fs::write(fixture.0.join("main"), &source).unwrap();

            let actual_check = session.check(&input);
            let forced_check = full.check(&input);
            assert!(actual_check.ok, "{profile}: {:?}", actual_check.diagnostics);
            if profile.starts_with("c11") {
                // Modular C11 keys each module by its own inputs and dep interfaces, so adding a
                // new function in `main` still reuses `helper`.
                let expected_hits = if actual_check.reuse.modules.entries.is_empty() {
                    hits
                } else {
                    usize::from(source != main)
                };
                assert_eq!(
                    actual_check.reuse.modules.hits, expected_hits,
                    "{profile} modules check"
                );
                assert_eq!(forced_check.reuse.modules.hits, 0);
                if expected_hits > 0 {
                    assert!(actual_check.reuse.modules.entries.iter().any(|item| {
                        item.module_id == "helper"
                            && item.stage == "module"
                            && item.reason == "session_hit"
                    }));
                }
            } else {
                assert_eq!(actual_check.reuse.bodies.hits, hits, "{profile} type_check");
                assert_eq!(forced_check.reuse.bodies.hits, 0);
                if hits > 0 {
                    assert!(actual_check.reuse.bodies.functions.iter().any(|item| {
                        item.file == "helper"
                            && item.stage == "type_check"
                            && item.reason == "session_hit"
                    }));
                }
            }
            assert_equal_checks(&actual_check, &forced_check);

            let actual_build = session.build(&input).expect("build ok");
            let forced_build = full.build(&input).expect("full build ok");
            if profile.starts_with("c11") {
                // ModularSsaV3 `check` already verified and cached both SSA modules in the session.
                assert_eq!(
                    actual_build.reuse.modules.hits, 2,
                    "{profile} modules build"
                );
                assert_eq!(forced_build.reuse.modules.hits, 0);
                if hits > 0 {
                    assert!(actual_build.reuse.modules.entries.iter().any(|item| {
                        item.module_id == "helper"
                            && item.stage == "module"
                            && item.reason == "session_hit"
                    }));
                }
            } else {
                assert_eq!(actual_build.reuse.bodies.hits, hits, "{profile} lower");
                assert_eq!(forced_build.reuse.bodies.hits, 0);
                if hits > 0 {
                    assert!(actual_build.reuse.bodies.functions.iter().any(|item| {
                        item.file == "helper"
                            && item.stage == "lower"
                            && item.reason == "session_hit"
                    }));
                }
            }
            assert_eq!(actual_build.snapshot_id, forced_build.snapshot_id);
        }
    }
}

#[test]
fn test_inc_04_failed_analysis_does_not_publish_a_session_baseline() {
    for (profile, main, invalid, corrected) in [
        (
            "c11/0.2",
            "int main(void) { return 1; }",
            "int helper(void) { return unknown; }",
            "int helper(void) { return 2; }",
        ),
        (
            "go1/0.2",
            "package main\nfunc main() {}",
            "package main\nfunc helper() int { return unknown }",
            "package main\nfunc helper() int { return 2 }",
        ),
    ] {
        let fixture = Fixture::new();
        fs::write(fixture.0.join("main"), main).unwrap();
        fs::write(fixture.0.join("helper"), invalid).unwrap();
        let input = ProjectInput::from_manifest(
            fixture.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: "native".to_owned(),
                files: vec!["main".to_owned(), "helper".to_owned()],
            },
        );
        let session = Session::new();
        for _ in 0..2 {
            let outcome = session.check(&input);
            assert!(!outcome.ok, "{profile}");
            if profile.starts_with("c11") {
                // `main` has no errors so only `helper` failed; `helper` must never hit.
                assert!(
                    !outcome
                        .reuse
                        .modules
                        .entries
                        .iter()
                        .any(|e| e.module_id == "helper" && e.reason == "session_hit"),
                    "{profile}: failed module must not publish session cache"
                );
            } else {
                assert_eq!(outcome.reuse.bodies.hits, 0, "{profile}");
            }
        }

        fs::write(fixture.0.join("helper"), corrected).unwrap();
        for (idx, hits) in [0, 2].into_iter().enumerate() {
            let outcome = session.check(&input);
            assert!(outcome.ok, "{profile}");
            if profile.starts_with("c11") {
                if idx == 0 {
                    assert!(
                        !outcome
                            .reuse
                            .modules
                            .entries
                            .iter()
                            .any(|e| e.module_id == "helper" && e.reason == "session_hit"),
                        "{profile}: first valid run of helper must miss"
                    );
                } else {
                    assert_eq!(outcome.reuse.modules.hits, hits, "{profile}");
                }
            } else {
                assert_eq!(outcome.reuse.bodies.hits, hits, "{profile}");
            }
        }
    }
}

#[test]
fn test_inc_05_warm_incremental_is_measurable_against_warm_full() {
    for (profile, extension, main_template, helper) in [
        (
            "c11/0.2",
            "c",
            "int helper(void); int main(void) {{ return {value} + helper(); }}",
            "int helper(void) { return 1; }",
        ),
        (
            "go1/0.2",
            "go",
            "package main\nfunc main() {{ var n int = {value}; _ = n }}\n",
            "package main\nfunc helper() int { return 1 }\n",
        ),
    ] {
        let fixture = Fixture::new();
        let file = format!("main.{extension}");
        let helper_file = format!("helper.{extension}");
        fs::write(fixture.0.join(&file), main_template.replace("{value}", "0")).unwrap();
        fs::write(fixture.0.join(&helper_file), helper).unwrap();
        let input = ProjectInput::from_manifest(
            fixture.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: "native".to_owned(),
                files: vec![file.clone(), helper_file],
            },
        );
        let incremental = Session::new();
        let full = Session::new().with_cache_mode(CacheMode::Full);
        assert!(incremental.check(&input).ok);
        assert!(full.check(&input).ok);
        let mut incremental_ns = 0u128;
        let mut full_ns = 0u128;
        for iteration in 0..30 {
            fs::write(
                fixture.0.join(&file),
                main_template.replace("{value}", &(iteration % 7).to_string()),
            )
            .unwrap();
            let start = Instant::now();
            let warm = incremental.check(&input);
            incremental_ns += start.elapsed().as_nanos();
            let start = Instant::now();
            let baseline = full.check(&input);
            full_ns += start.elapsed().as_nanos();
            assert_eq!(warm.ok, baseline.ok, "{profile} iteration {iteration}");
            let has_hit = if profile.starts_with("c11") {
                warm.reuse.modules.hits > 0
            } else {
                warm.reuse.hits > 0
            };
            assert!(has_hit, "{profile} iteration {iteration}: {:?}", warm.reuse);
        }
        eprintln!(
            "{profile}: warm_incremental_avg_ns={} warm_full_avg_ns={}",
            incremental_ns / 30,
            full_ns / 30
        );
    }
}

fn find_utenv_files(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            find_utenv_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "utenv") {
            out.push(p);
        }
    }
}

#[test]
fn test_inc_02_disk_entries_survive_new_sessions_and_corruption_recovers() {
    let fixture = Fixture::new();
    let cache = fixture.0.join("cache");
    // Include an unused local to verify warning replay on warm disk hits.
    fs::write(
        fixture.0.join("main.c"),
        "int main(void) { int unused = 3; return 7; }",
    )
    .unwrap();
    let input = ProjectInput::from_manifest(
        fixture.0.clone(),
        Manifest {
            language_profile: "c11/0.2".to_owned(),
            target: "native".to_owned(),
            files: vec!["main.c".to_owned()],
        },
    );
    let check =
        || Session::with_cache_dir(cache.clone()).check_with_mode(&input, CacheMode::Default);
    let cold = check();
    assert_eq!(cold.reuse.modules.hits, 0);
    assert_eq!(cold.reuse.modules.misses, 1);
    assert_eq!(cold.reuse.modules.entries[0].reason, "new_key");
    assert!(cold.ok);

    let warm = check();
    assert_eq!(warm.reuse.modules.hits, 1);
    assert_eq!(warm.reuse.modules.misses, 0);
    assert_eq!(warm.reuse.modules.entries[0].reason, "disk_hit");
    assert_eq!(
        serde_json::to_value(&warm.diagnostics).unwrap(),
        serde_json::to_value(&cold.diagnostics).unwrap(),
        "warm disk hit must replay identical warnings/diagnostics"
    );

    let mut utenv_files = Vec::new();
    find_utenv_files(&cache.join("ssa-v3"), &mut utenv_files);
    assert!(
        !utenv_files.is_empty(),
        "expected .utenv disk cache entry under cache/ssa-v3/"
    );
    fs::write(&utenv_files[0], b"{").unwrap();

    let recovered = check();
    assert_eq!(recovered.snapshot_id, cold.snapshot_id);
    assert_eq!(recovered.ok, cold.ok);
    assert_eq!(recovered.reuse.modules.hits, 0);
    assert_eq!(recovered.reuse.modules.misses, 1);
    assert_eq!(
        serde_json::to_value(&recovered.diagnostics).unwrap(),
        serde_json::to_value(&cold.diagnostics).unwrap()
    );

    let after = check();
    assert_eq!(after.reuse.modules.hits, 1);
    assert_eq!(after.reuse.modules.misses, 0);
    assert_eq!(after.reuse.modules.entries[0].reason, "disk_hit");
    assert_eq!(
        serde_json::to_value(&after.diagnostics).unwrap(),
        serde_json::to_value(&cold.diagnostics).unwrap()
    );
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-incremental-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
