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
            // Filter to error severity so C11 edit 8's W-UNUSED-LOCAL warning does not mask errors.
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
                    assert!(error.is_some(), "{profile} edit {index}");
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
            1 | 9 => Some("E-C11-DECLARATION"),
            3 => Some("E-C11-UNDEFINED-FUNCTION"),
            7 => Some("E-C11-DUPLICATE-DEFINITION"),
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
            fs::write(fixture.0.join("main"), source).unwrap();

            let actual_check = session.check(&input);
            let forced_check = full.check(&input);
            assert!(actual_check.ok, "{profile}: {:?}", actual_check.diagnostics);
            assert_eq!(actual_check.reuse.bodies.hits, hits, "{profile} type_check");
            assert_eq!(forced_check.reuse.bodies.hits, 0);
            if hits > 0 {
                assert!(actual_check.reuse.bodies.functions.iter().any(|item| {
                    item.file == "helper"
                        && item.stage == "type_check"
                        && item.reason == "session_hit"
                }));
            }
            assert_equal_checks(&actual_check, &forced_check);

            let actual_build = session.build(&input).expect("build ok");
            let forced_build = full.build(&input).expect("full build ok");
            assert_eq!(actual_build.reuse.bodies.hits, hits, "{profile} lower");
            assert_eq!(forced_build.reuse.bodies.hits, 0);
            if hits > 0 {
                assert!(actual_build.reuse.bodies.functions.iter().any(|item| {
                    item.file == "helper" && item.stage == "lower" && item.reason == "session_hit"
                }));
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
            assert_eq!(outcome.reuse.bodies.hits, 0, "{profile}");
        }

        fs::write(fixture.0.join("helper"), corrected).unwrap();
        for hits in [0, 2] {
            let outcome = session.check(&input);
            assert!(outcome.ok, "{profile}");
            assert_eq!(outcome.reuse.bodies.hits, hits, "{profile}");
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
            assert!(
                warm.reuse.hits > 0,
                "{profile} iteration {iteration}: {:?}",
                warm.reuse
            );
        }
        eprintln!(
            "{profile}: warm_incremental_avg_ns={} warm_full_avg_ns={}",
            incremental_ns / 30,
            full_ns / 30
        );
    }
}

#[test]
fn test_inc_02_disk_entries_survive_new_sessions_and_corruption_recovers() {
    let fixture = Fixture::new();
    let cache = fixture.0.join("cache");
    fs::write(fixture.0.join("main.c"), "int main(void) { return 7; }").unwrap();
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
    assert_eq!(cold.reuse.hits, 0);
    assert_eq!(cold.reuse.misses, 1);
    assert_eq!(cold.reuse.files[0].reason, "new_key");
    // c11/0.2 calls `LexCache::load` twice on a cache hit (compile_with_cache_bag_fn.rs:33-34
    // checks presence, then parse_c11_int_literal_fn.rs:253 reloads the entry).
    let warm = check();
    assert_eq!(warm.reuse.hits, 2);
    assert_eq!(warm.reuse.misses, 0);
    assert_eq!(warm.reuse.files[0].reason, "disk_hit");
    let path = fs::read_dir(&cache)
        .unwrap()
        .find_map(|entry| {
            let p = entry.unwrap().path();
            p.extension().is_some_and(|e| e == "json").then_some(p)
        })
        .expect("lex disk entry");
    fs::write(path, b"{").unwrap();
    let recovered = check();
    assert_eq!(recovered.snapshot_id, cold.snapshot_id);
    assert_eq!(recovered.ok, cold.ok);
    assert_eq!(recovered.reuse.hits, 0);
    assert_eq!(recovered.reuse.misses, 1);
    assert_eq!(recovered.reuse.files[0].reason, "invalid_entry");
    let after = check();
    assert_eq!(after.reuse.hits, 2);
    assert_eq!(after.reuse.misses, 0);
    assert_eq!(after.reuse.files[0].reason, "disk_hit");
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
