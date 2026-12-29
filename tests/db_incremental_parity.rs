//! Wave 2 Task 2.1 TDD tests:
//! - TEST-V2-DB-01: red-green Salsa incremental DB invalidation & Early Cutoff
//!   (source, header, -D defines, -I include_dirs, forced_includes, toolchain_fp)
//!   plus Session end-to-end equivalence with `--full --jobs 1`.
//! - TEST-V2-DB-02: warm cache hits (in-memory & fresh-session atomic disk envelope)
//!   preserve warnings identically and still fail under `--deny-warnings`, with
//!   zero split `.warn.json` files on disk.
//! - TEST-V2-SPI-01: parallel Sessions with distinct FrontendRegistry instances
//!   never contaminate each other (zero global mutable catalog).

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_abi::TargetSpec;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::hash::blake3_digest;
use utiny_compiler::{CacheMode, ProjectInput, Session};
use utiny_db::{
    CompilationDb, CompilerHooks, DiskCache, FlagsInput, HeaderInput, Setter, SourceInput,
    TrackedOutput, WorkspaceInput, compile_unit_ir, emit_object, parse_unit,
};
use utiny_frontends::registry::FrontendRegistry;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-db-parity-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&p, contents).expect("write file");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct CountingHooks {
    parse_calls: AtomicU64,
    ir_calls: AtomicU64,
    obj_calls: AtomicU64,
}

impl CountingHooks {
    fn new() -> Self {
        Self {
            parse_calls: AtomicU64::new(0),
            ir_calls: AtomicU64::new(0),
            obj_calls: AtomicU64::new(0),
        }
    }
}

impl CompilerHooks for CountingHooks {
    fn parse_unit(&self, source: &[u8], closure_digest: [u8; 32]) -> TrackedOutput<Vec<u8>> {
        self.parse_calls.fetch_add(1, Ordering::Relaxed);
        // Strip ASCII whitespace & line comments so comment-only edits keep the
        // same interface_digest and exercise Salsa Early Cutoff.
        let semantic: Vec<u8> = String::from_utf8_lossy(source)
            .lines()
            .map(|l| l.split("//").next().unwrap_or("").trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes();
        let mut iface_input = semantic.clone();
        iface_input.extend_from_slice(&closure_digest);
        let iface = blake3_digest(&iface_input);
        TrackedOutput {
            value: Some(semantic),
            diagnostics: Vec::new(),
            interface_digest: iface,
        }
    }

    fn compile_unit_ir(
        &self,
        parsed: &[u8],
        iface: [u8; 32],
        flags_digest: [u8; 32],
    ) -> TrackedOutput<Vec<u8>> {
        self.ir_calls.fetch_add(1, Ordering::Relaxed);
        let mut out = parsed.to_vec();
        out.extend_from_slice(&flags_digest);
        TrackedOutput {
            value: Some(out),
            diagnostics: Vec::new(),
            interface_digest: iface,
        }
    }

    fn emit_object(
        &self,
        ir: &[u8],
        iface: [u8; 32],
        target_triple: &str,
    ) -> TrackedOutput<Vec<u8>> {
        self.obj_calls.fetch_add(1, Ordering::Relaxed);
        let mut out = ir.to_vec();
        out.extend_from_slice(target_triple.as_bytes());
        TrackedOutput {
            value: Some(out),
            diagnostics: Vec::new(),
            interface_digest: iface,
        }
    }
}

#[test]
fn test_v2_db_01_header_defines_include_forced_and_toolchain_invalidation() {
    let hooks = Arc::new(CountingHooks::new());
    let mut db = CompilationDb::new(hooks.clone());

    let src = SourceInput::new(
        &db,
        "main.c".to_owned(),
        b"int f(void) { return VAL; }\n".to_vec(),
    );
    let hdr = HeaderInput::new(&db, "defs.h".to_owned(), b"#define VAL 1\n".to_vec());
    let flags = FlagsInput::new(
        &db,
        "c11/0.3".to_owned(),
        TargetSpec::from_triple("x86_64-unknown-linux-gnu")
            .expect("x86_64 target")
            .triple
            .to_owned(),
        vec![("MODE".to_owned(), Some("1".to_owned()))],
        vec!["inc".to_owned()],
        vec!["forced.h".to_owned()],
        2,
        false,
        Vec::new(),
        "clang-18".to_owned(),
    );
    let ws = WorkspaceInput::new(&db, vec![src], vec![hdr], flags);

    let obj1 = emit_object(&db, src, ws);
    assert!(obj1.value.is_some());
    assert_eq!(hooks.parse_calls.load(Ordering::Relaxed), 1);
    assert_eq!(hooks.ir_calls.load(Ordering::Relaxed), 1);
    assert_eq!(hooks.obj_calls.load(Ordering::Relaxed), 1);

    // Repeating the query is a pure Salsa green hit.
    let obj1_again = emit_object(&db, src, ws);
    assert_eq!(obj1, obj1_again);
    assert_eq!(hooks.parse_calls.load(Ordering::Relaxed), 1);
    assert_eq!(hooks.ir_calls.load(Ordering::Relaxed), 1);
    assert_eq!(hooks.obj_calls.load(Ordering::Relaxed), 1);

    // Comment-only source edit: parse runs, interface_digest unchanged -> Early Cutoff!
    src.set_bytes(&mut db)
        .to(b"// comment only\nint f(void) { return VAL; }\n".to_vec());
    let obj_cut = emit_object(&db, src, ws);
    assert_eq!(obj_cut.interface_digest, obj1.interface_digest);
    assert_eq!(hooks.parse_calls.load(Ordering::Relaxed), 2);
    assert_eq!(hooks.ir_calls.load(Ordering::Relaxed), 1);
    assert_eq!(hooks.obj_calls.load(Ordering::Relaxed), 1);

    // Editing a header invalidates parse + ir + obj.
    hdr.set_bytes(&mut db).to(b"#define VAL 2\n".to_vec());
    let _ = emit_object(&db, src, ws);
    assert_eq!(hooks.parse_calls.load(Ordering::Relaxed), 3);
    assert_eq!(hooks.ir_calls.load(Ordering::Relaxed), 2);
    assert_eq!(hooks.obj_calls.load(Ordering::Relaxed), 2);

    // Editing -D defines invalidates.
    flags
        .set_defines(&mut db)
        .to(vec![("MODE".to_owned(), Some("2".to_owned()))]);
    let _ = emit_object(&db, src, ws);
    assert_eq!(hooks.parse_calls.load(Ordering::Relaxed), 4);
    assert_eq!(hooks.ir_calls.load(Ordering::Relaxed), 3);
    assert_eq!(hooks.obj_calls.load(Ordering::Relaxed), 3);

    // Editing -I include_dirs invalidates.
    flags.set_include_dirs(&mut db).to(vec!["inc2".to_owned()]);
    let _ = emit_object(&db, src, ws);
    assert_eq!(hooks.parse_calls.load(Ordering::Relaxed), 5);

    // Editing forced_includes invalidates.
    flags
        .set_forced_includes(&mut db)
        .to(vec!["forced2.h".to_owned()]);
    let _ = emit_object(&db, src, ws);
    assert_eq!(hooks.parse_calls.load(Ordering::Relaxed), 6);

    // Editing toolchain_fp invalidates IR & object without needing re-parse.
    let parsed_before = hooks.parse_calls.load(Ordering::Relaxed);
    let ir_before = hooks.ir_calls.load(Ordering::Relaxed);
    flags.set_toolchain_fp(&mut db).to("clang-19".to_owned());
    let _ = parse_unit(&db, src, ws);
    assert_eq!(hooks.parse_calls.load(Ordering::Relaxed), parsed_before);
    let _ = compile_unit_ir(&db, src, ws);
    assert_eq!(hooks.ir_calls.load(Ordering::Relaxed), ir_before + 1);

    // Atomic disk envelope roundtrip preserves diagnostics + interface_digest.
    let cache_dir = TempDir::new("disk-env");
    let disk = DiskCache::new(cache_dir.0.join("db"), 4 * 1024 * 1024);
    let key = "test-key-01";
    let mut warn = Diagnostic::project_config("W-TEST-01", "sample warning", "fix it");
    warn.severity = "warning".to_owned();
    let payload = TrackedOutput {
        value: Some(vec![1_u8, 2, 3]),
        diagnostics: vec![*warn.clone()],
        interface_digest: blake3_digest(b"iface"),
    };
    let mut changed_help = payload.clone();
    changed_help.diagnostics[0].help.push("alt fix".to_owned());
    assert_ne!(
        payload, changed_help,
        "diagnostic help change must defeat Early Cutoff"
    );
    disk.store("unit", key, &payload).expect("store envelope");
    let loaded: TrackedOutput<Vec<u8>> = disk.load("unit", key).expect("load envelope");
    assert_eq!(loaded, payload);
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].code, "W-TEST-01");
    assert_eq!(loaded.diagnostics[0].severity, "warning");

    // End-to-end Session C invalidation on header change matches --full --jobs 1.
    let proj = TempDir::new("session-hdr");
    let cache = TempDir::new("session-hdr-cache");
    proj.write("inc/defs.h", "#define VAL 10\n");
    proj.write(
        "main.c",
        "#include \"defs.h\"\nint main(void) { return VAL; }\n",
    );
    proj.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"],"include_dirs":["inc"]}"#,
    );
    let manifest = proj.0.join("project.json");
    let sess = Session::with_cache_dir(cache.0.clone());
    let out1 = sess.check(&ProjectInput::from_manifest_file(&manifest).expect("load 1"));
    assert!(out1.ok, "initial check failed: {:?}", out1.diagnostics);

    proj.write("inc/defs.h", "#define VAL 42\n");
    let out2 = sess.check(&ProjectInput::from_manifest_file(&manifest).expect("load 2"));
    assert!(
        out2.ok,
        "updated header check failed: {:?}",
        out2.diagnostics
    );
    let full = Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build(&ProjectInput::from_manifest_file(&manifest).expect("load full"))
        .expect("full build");
    let inc = sess
        .build(&ProjectInput::from_manifest_file(&manifest).expect("load inc"))
        .expect("inc build");
    assert_eq!(full.snapshot_id, inc.snapshot_id);
    match (&full.program, &inc.program) {
        (
            utiny_compiler::CompiledProgram::V3 {
                module: full_mod, ..
            },
            utiny_compiler::CompiledProgram::V3 {
                module: inc_mod, ..
            },
        ) => {
            assert_eq!(
                serde_json::to_vec(full_mod.data()).unwrap(),
                serde_json::to_vec(inc_mod.data()).unwrap()
            );
        }
        (a, b) => panic!(
            "expected matching V3 programs, got {} vs {}",
            a.artifact_format(),
            b.artifact_format()
        ),
    }
}

#[test]
fn test_v2_db_02_warm_cache_hit_preserves_warnings_and_deny_warnings_fails() {
    let proj = TempDir::new("warn-cache");
    let cache = TempDir::new("warn-cache-dir");
    // Produces a C11 strict-static warning without failing compilation.
    proj.write(
        "main.c",
        "int helper(int x) { int unused = x; return 0; }\nint main(void) { return helper(1); }\n",
    );
    proj.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"]}"#,
    );
    let manifest = proj.0.join("project.json");
    let input = ProjectInput::from_manifest_file(&manifest).expect("load");

    let sess_ok = Session::with_cache_dir(cache.0.clone());
    let first = sess_ok.check(&input);
    assert!(first.ok, "fixture must succeed without --deny-warnings");
    assert!(
        first.warning_count > 0,
        "fixture must emit at least one warning: {:?}",
        first.diagnostics
    );

    // In-memory warm cache hit in same Session preserves warnings identically.
    let second = sess_ok.check(&input);
    assert!(second.ok);
    assert_eq!(second.warning_count, first.warning_count);
    assert_eq!(second.diagnostics.len(), first.diagnostics.len());

    // Fresh Session reading atomic disk envelope replays warnings identically.
    let sess_disk = Session::with_cache_dir(cache.0.clone());
    let third = sess_disk.check(&input);
    assert!(third.ok);
    assert_eq!(third.warning_count, first.warning_count);
    assert_eq!(third.diagnostics.len(), first.diagnostics.len());

    // Fresh Session with --deny-warnings hitting the cached envelope promotes
    // the preserved warning to an error and fails compilation.
    let sess_deny = Session::with_cache_dir(cache.0.clone()).with_deny_warnings(true);
    let denied = sess_deny.check(&input);
    assert!(!denied.ok, "disk cache hit must fail under --deny-warnings");
    assert_eq!(denied.error_count, first.warning_count);
    assert_eq!(denied.warning_count, 0);
    assert!(
        denied
            .diagnostics
            .iter()
            .any(|d| d.code == "W-UNUSED-LOCAL" && d.severity == "error"),
        "expected promoted W-UNUSED-LOCAL error, got: {:?}",
        denied.diagnostics
    );

    // Ensure no split `.warn.json` sidecar files exist under cache dir.
    fn has_warn_sidecar(dir: &std::path::Path) -> bool {
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && has_warn_sidecar(&path) {
                return true;
            }
            if path.to_string_lossy().ends_with(".warn.json") {
                return true;
            }
        }
        false
    }
    assert!(
        !has_warn_sidecar(&cache.0),
        "cache dir must use atomic single-file envelopes without split .warn.json sidecars"
    );
}

#[test]
fn test_v2_spi_01_parallel_sessions_with_distinct_registries_isolated() {
    let reg_a = Arc::new(FrontendRegistry::new());
    let reg_b = Arc::new(FrontendRegistry::builtin_copy());
    let h1 = std::thread::spawn(move || {
        let s = Session::new().with_registry(reg_a);
        s.registry().profiles().len()
    });
    let h2 = std::thread::spawn(move || {
        let s = Session::new().with_registry(reg_b);
        s.registry().profiles().len()
    });
    assert_eq!(h1.join().expect("thread 1"), 0);
    assert_eq!(h2.join().expect("thread 2"), 5);
}

// TEST-V2-M4-P1-04: real SsaDbHooks drives Salsa queries with session green hits,
// early cutoffs, flag/header invalidation, corrupt .utenv recovery, and warning replay.
#[test]
fn test_v2_m4_p1_04_session_salsa_green_hits_and_invalidation() {
    let proj = TempDir::new("p1-04-salsa");
    let cache = TempDir::new("p1-04-cache");
    proj.write("api.h", "#pragma once\nint fa(int x);\nint fb(int x);\n");
    proj.write(
        "a.c",
        "#include \"api.h\"\nint fa(int x) { int unused = x; return x + 1; }\n",
    );
    proj.write(
        "b.c",
        "#include \"api.h\"\nint fb(int x) { return x + 2; }\n",
    );
    proj.write(
        "main.c",
        "#include \"api.h\"\nint main(void) { return fa(1) + fb(1); }\n",
    );
    proj.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["a.c","b.c","main.c"],"stdlib":true}"#,
    );
    let manifest = proj.0.join("project.json");
    let sess = Session::with_cache_dir(cache.0.clone()).with_jobs(2);

    // 1. Cold check: 0 hits, 3 misses.
    let c1 = sess.check(&ProjectInput::from_manifest_file(&manifest).expect("load 1"));
    assert!(c1.ok, "cold check failed: {:?}", c1.diagnostics);
    assert_eq!(c1.reuse.modules.hits, 0);
    assert_eq!(c1.reuse.modules.misses, 3);
    let warn_count_cold = c1.warning_count;
    assert!(warn_count_cold > 0, "a.c should emit W-UNUSED-LOCAL");

    // 2. Edit only b.c body (signature identical): a.c & main.c are Salsa session hits,
    //    b.c triggers early_cutoffs == 1, and warning from a.c is preserved!
    proj.write(
        "b.c",
        "#include \"api.h\"\nint fb(int x) { return x + 20; }\n",
    );
    let inp2 = ProjectInput::from_manifest_file(&manifest).expect("load 2");
    let c2 = sess.check(&inp2);
    assert!(c2.ok, "inc check failed: {:?}", c2.diagnostics);
    assert_eq!(c2.reuse.modules.hits, 2);
    assert_eq!(c2.reuse.modules.misses, 1);
    assert_eq!(c2.reuse.modules.early_cutoffs, 1);
    assert_eq!(c2.warning_count, warn_count_cold);
    for entry in &c2.reuse.modules.entries {
        if entry.module_id == "a.c" || entry.module_id == "main.c" {
            assert_eq!(entry.reason, "session_hit", "entry={entry:?}");
        } else {
            assert_eq!(entry.reason, "early_cutoff_recompiled", "entry={entry:?}");
        }
    }

    // 3. Parity with --full --jobs 1 and --jobs 4.
    let full1 = Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build(&inp2)
        .expect("full1");
    let par4 = Session::with_cache_dir(cache.0.clone())
        .with_jobs(4)
        .build(&inp2)
        .expect("par4");
    match (&full1.program, &par4.program) {
        (
            utiny_compiler::CompiledProgram::V3 { module: m1, .. },
            utiny_compiler::CompiledProgram::V3 { module: m4, .. },
        ) => {
            assert_eq!(
                serde_json::to_vec(m1.data()).unwrap(),
                serde_json::to_vec(m4.data()).unwrap()
            );
        }
        _ => panic!("expected V3 programs"),
    }

    // 4. Toggling stdlib invalidates Salsa cleanly (no stale green hit).
    proj.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["a.c","b.c","main.c"],"stdlib":false}"#,
    );
    let c_nostdlib = sess.check(&ProjectInput::from_manifest_file(&manifest).expect("load 3"));
    assert!(
        c_nostdlib.ok,
        "nostdlib failed: {:?}",
        c_nostdlib.diagnostics
    );
    assert_eq!(c_nostdlib.reuse.modules.hits, 0);
    assert_eq!(c_nostdlib.reuse.modules.misses, 3);

    // 5. Editing header invalidates Salsa cleanly.
    proj.write(
        "api.h",
        "#pragma once\nint fa(int x);\nint fb(int x);\n/* touch */\n",
    );
    let c_hdr = sess.check(&ProjectInput::from_manifest_file(&manifest).expect("load 4"));
    assert!(c_hdr.ok, "hdr edit failed: {:?}", c_hdr.diagnostics);
    assert_eq!(c_hdr.reuse.modules.hits, 0);
    assert_eq!(c_hdr.reuse.modules.misses, 3);

    // 6. Corrupt a cached .utenv file and verify fresh Session recovers + replays warnings under --deny-warnings.
    let unit_dir = cache.0.join("ssa-v3").join("unit");
    let first = fs::read_dir(&unit_dir)
        .expect("read unit dir")
        .flatten()
        .next()
        .expect("at least one .utenv")
        .path();
    fs::write(&first, b"{corrupt").expect("corrupt .utenv");
    let inp_hdr = ProjectInput::from_manifest_file(&manifest).expect("load 5");
    let recovered = Session::with_cache_dir(cache.0.clone()).check(&inp_hdr);
    assert!(recovered.ok);
    assert_eq!(recovered.warning_count, warn_count_cold);

    let denied = Session::with_cache_dir(cache.0.clone())
        .with_deny_warnings(true)
        .check(&inp_hdr);
    assert!(!denied.ok, "warm disk hit must fail under --deny-warnings");
    assert_eq!(denied.error_count, warn_count_cold);
}

fn bridge_host_triple() -> &'static str {
    match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
        (true, true) => "aarch64-apple-darwin",
        (false, true) => "aarch64-unknown-linux-gnu",
        (true, false) => "x86_64-apple-darwin",
        (false, false) => "x86_64-unknown-linux-gnu",
    }
}

fn bridge_req(
    emit: utiny_backend_llvm::EmitKind,
    opt_level: u8,
) -> utiny_driver::artifact_io::NativeBuildRequest {
    utiny_driver::artifact_io::NativeBuildRequest {
        emit,
        opt_level,
        target_triple: Some(bridge_host_triple().to_owned()),
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    }
}

fn write_cpp_bridge_manifest(proj: &TempDir, extra_define: Option<(&str, &str)>) {
    let defines = match extra_define {
        Some((k, v)) => format!(r#","defines":{{"{k}":"{v}"}}"#),
        None => String::new(),
    };
    proj.write(
        "project.json",
        &format!(
            r#"{{"schema_version":2,"language_profile":"cpp20/0.1","target":"native","target_triple":"{}","files":["main.cpp"],"include_dirs":["inc"]{defines}}}"#,
            bridge_host_triple()
        ),
    );
}

/// TEST-V2-W4-DB-BRIDGE-01: NativeBridge (`cpp20/0.1`) wired into `utiny-db`
/// supports cold miss -> warm disk hit with byte-identical artifact, warning replay,
/// `--deny-warnings` blocking publish on warm hit, source/header/`-D`/opt-level
/// invalidation matching `--full --jobs 1`, and corrupt `.utenv` recovery.
#[test]
fn test_v2_w4_db_bridge_01_warm_hit_invalidation_and_warning_replay() {
    let proj = TempDir::new("w4-bridge-01");
    let cache = TempDir::new("w4-bridge-01-cache");
    let out_dir = TempDir::new("w4-bridge-01-out");
    proj.write("inc/defs.hpp", "#define BASE_VAL 10\n");
    proj.write(
        "main.cpp",
        "#include \"defs.hpp\"\nint main() { int unused = 7; return BASE_VAL; }\n",
    );
    write_cpp_bridge_manifest(&proj, None);
    let manifest = proj.0.join("project.json");
    let input = ProjectInput::from_manifest_file(&manifest).expect("load cpp project");
    let req_o0 = bridge_req(utiny_backend_llvm::EmitKind::Object, 0);

    // 1. Cold run: miss >= 1, hit == 0, warning captured.
    let out_cold = out_dir.0.join("cold.o");
    let cold = Session::with_cache_dir(cache.0.clone())
        .build_native_artifact(&input, &out_cold, &req_o0)
        .expect("cold bridge build");
    assert_eq!(cold.reuse.modules.hits, 0, "cold run must have 0 hits");
    assert!(
        cold.reuse.modules.misses >= 1,
        "cold run must record >= 1 miss"
    );
    assert!(
        !cold.warnings.is_empty(),
        "fixture must emit a real clang++ warning"
    );
    let cold_bytes = fs::read(&out_cold).expect("read cold object");

    // 2. Warm run (fresh Session): hit >= 1, miss == 0, byte-identical object, warning replayed.
    let out_warm = out_dir.0.join("warm.o");
    let warm = Session::with_cache_dir(cache.0.clone())
        .build_native_artifact(&input, &out_warm, &req_o0)
        .expect("warm bridge build");
    assert!(
        warm.reuse.modules.hits >= 1,
        "warm run must hit bridge_v1 cache, got {:?}",
        warm.reuse.modules
    );
    assert_eq!(
        warm.reuse.modules.misses, 0,
        "warm run must have 0 misses, got {:?}",
        warm.reuse.modules
    );
    let warm_bytes = fs::read(&out_warm).expect("read warm object");
    assert_eq!(
        cold_bytes, warm_bytes,
        "warm hit artifact must be byte-identical"
    );
    assert_eq!(
        warm.warnings, cold.warnings,
        "warm hit must replay diagnostics identically"
    );

    // --deny-warnings on warm cache hit must fail with zero artifact published.
    let out_denied = out_dir.0.join("denied.o");
    let denied = Session::with_cache_dir(cache.0.clone())
        .with_deny_warnings(true)
        .build_native_artifact(&input, &out_denied, &req_o0)
        .expect_err("warm cache hit with warning must fail under --deny-warnings");
    assert!(
        denied.diagnostics.iter().any(|d| d.severity == "error"),
        "expected promoted error diagnostic, got {:?}",
        denied.diagnostics
    );
    assert!(
        !out_denied.exists(),
        "--deny-warnings must not publish output artifact on warm cache hit"
    );

    // Helper asserting incremental invalidation matches --full --jobs 1.
    let assert_invalidates_and_matches_full =
        |tag: &str, req: &utiny_driver::artifact_io::NativeBuildRequest| {
            let inp = ProjectInput::from_manifest_file(&manifest).expect("reload manifest");
            let inc_path = out_dir.0.join(format!("{tag}-inc.o"));
            let full_path = out_dir.0.join(format!("{tag}-full.o"));
            let inc = Session::with_cache_dir(cache.0.clone())
                .build_native_artifact(&inp, &inc_path, req)
                .expect("incremental rebuild");
            assert!(
                inc.reuse.modules.misses >= 1,
                "{tag}: expected cache miss after change, got {:?}",
                inc.reuse.modules
            );
            let full = Session::new()
                .with_cache_mode(CacheMode::Full)
                .with_jobs(1)
                .build_native_artifact(&inp, &full_path, req)
                .expect("full rebuild");
            assert_eq!(
                fs::read(&inc_path).expect("read inc"),
                fs::read(&full_path).expect("read full"),
                "{tag}: incremental artifact must match --full --jobs 1"
            );
            assert_eq!(
                inc.warnings, full.warnings,
                "{tag}: incremental warnings must match --full --jobs 1"
            );
        };

    // 3a. Source edit invalidates.
    proj.write(
        "main.cpp",
        "#include \"defs.hpp\"\nint main() { int unused = 8; return BASE_VAL + 1; }\n",
    );
    assert_invalidates_and_matches_full("src-edit", &req_o0);

    // 3b. Header edit invalidates.
    proj.write("inc/defs.hpp", "#define BASE_VAL 20\n");
    assert_invalidates_and_matches_full("hdr-edit", &req_o0);

    // 3c. -D define edit invalidates.
    write_cpp_bridge_manifest(&proj, Some(("EXTRA_OFFSET", "3")));
    assert_invalidates_and_matches_full("define-edit", &req_o0);

    // 3d. Opt-level change invalidates.
    let req_o2 = bridge_req(utiny_backend_llvm::EmitKind::Object, 2);
    assert_invalidates_and_matches_full("opt-edit", &req_o2);

    // 4. Corrupted .utenv in bridge_v1 falls back to cache miss and rebuilds cleanly.
    let bridge_dir = cache.0.join("bridge_v1");
    let entries: Vec<_> = fs::read_dir(&bridge_dir)
        .expect("bridge_v1 cache dir must exist")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("utenv"))
        .collect();
    assert!(
        !entries.is_empty(),
        "expected at least one .utenv file in {}",
        bridge_dir.display()
    );
    for p in entries {
        fs::write(&p, b"{corrupt-bridge-env").expect("corrupt .utenv");
    }
    let inp_final = ProjectInput::from_manifest_file(&manifest).expect("reload final");
    let out_rec = out_dir.0.join("recovered.o");
    let out_ref = out_dir.0.join("ref.o");
    let rec = Session::with_cache_dir(cache.0.clone())
        .build_native_artifact(&inp_final, &out_rec, &req_o2)
        .expect("rebuild after corruption");
    assert_eq!(rec.reuse.modules.hits, 0, "corrupt entry must not hit");
    assert!(
        rec.reuse.modules.misses >= 1,
        "corrupt entry must fall back to miss"
    );
    let ref_full = Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build_native_artifact(&inp_final, &out_ref, &req_o2)
        .expect("ref build");
    assert_eq!(
        fs::read(&out_rec).expect("read rec"),
        fs::read(&out_ref).expect("read ref")
    );
    assert_eq!(rec.warnings, ref_full.warnings);
}

/// TEST-V2-W4-DB-BRIDGE-02: multi-module mixed C11 + C++20 `NativeBridge` workspace
/// produces identical ABI surfaces, artifacts/execution outputs, and deterministic
/// diagnostic ordering across `--jobs 1`, `--jobs 4`, and `--full --jobs 1`.
#[test]
fn test_v2_w4_db_bridge_02_parallel_jobs_parity() {
    let proj = TempDir::new("w4-bridge-02");
    let cache = TempDir::new("w4-bridge-02-cache");
    let out_dir = TempDir::new("w4-bridge-02-out");
    proj.write(
        "inc/api.h",
        "#ifndef W4_API_H\n#define W4_API_H\nint mod_a_val(void);\nint mod_b_val(void);\n#endif\n",
    );
    proj.write(
        "src/main.c",
        "#include \"api.h\"\nint main(void) { return mod_a_val() + mod_b_val() == 42 ? 0 : 1; }\n",
    );
    proj.write(
        "src/mod_a.cpp",
        "extern \"C\" int mod_a_val() { int unused_a = 1; return 19; }\n",
    );
    proj.write(
        "src/mod_b.cpp",
        "extern \"C\" int mod_b_val() { int unused_b = 2; return 23; }\n",
    );
    let triple = bridge_host_triple();
    proj.write(
        "project.json",
        &format!(
            r#"{{"schema_version":2,"language_profile":"c11/0.3","target":"native","target_triple":"{triple}","stdlib":false,"include_dirs":["inc"],"modules":[{{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]}},{{"id":"mod_a","language_profile":"cpp20/0.1","files":["src/mod_a.cpp"]}},{{"id":"mod_b","language_profile":"cpp20/0.1","files":["src/mod_b.cpp"]}}]}}"#
        ),
    );
    let manifest = proj.0.join("project.json");
    let input = ProjectInput::from_manifest_file(&manifest).expect("load mixed project");

    let run_build = |jobs: usize, mode: CacheMode| {
        Session::with_cache_dir(cache.0.clone())
            .with_cache_mode(mode)
            .with_jobs(jobs)
            .build(&input)
            .expect("build mixed workspace")
    };
    let extract_surfaces = |b: &utiny_compiler::BuildOutcome| match &b.program {
        utiny_compiler::CompiledProgram::Bridge { bridges, .. } => bridges
            .iter()
            .map(|o| (o.module_id.clone(), o.abi_surface.clone()))
            .collect::<Vec<_>>(),
        other => panic!("expected Bridge program, got {}", other.artifact_format()),
    };

    let full1 = Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build(&input)
        .expect("full1 mixed workspace");
    let cold_default = run_build(1, CacheMode::Default);
    assert_eq!(cold_default.reuse.modules.hits, 0);
    assert_eq!(cold_default.reuse.modules.misses, 3);
    let jobs1 = run_build(1, CacheMode::Default);
    let jobs4 = run_build(4, CacheMode::Default);
    assert_eq!(
        jobs1.reuse.modules.hits, 3,
        "warm jobs=1 must hit all 3 modules (1 C + 2 C++ bridge), got {:?}",
        jobs1.reuse.modules
    );
    assert_eq!(jobs1.reuse.modules.misses, 0);
    assert_eq!(
        jobs4.reuse.modules.hits, 3,
        "warm jobs=4 must hit all 3 modules (1 C + 2 C++ bridge), got {:?}",
        jobs4.reuse.modules
    );
    assert_eq!(jobs4.reuse.modules.misses, 0);
    assert_eq!(jobs4.reuse.jobs, 4);

    let full_surfaces = extract_surfaces(&full1);
    assert_eq!(full_surfaces.len(), 2, "expected 2 cpp20 bridge modules");
    assert_eq!(full_surfaces, extract_surfaces(&jobs1));
    assert_eq!(full_surfaces, extract_surfaces(&jobs4));
    assert!(
        !full1.warnings.is_empty(),
        "expected deterministic bridge warnings from mod_a and mod_b"
    );
    assert_eq!(full1.warnings, jobs1.warnings);
    assert_eq!(full1.warnings, jobs4.warnings);

    // Also link & execute native binary across --full --jobs 1, --jobs 1, and --jobs 4.
    let exe_req = bridge_req(utiny_backend_llvm::EmitKind::Executable, 0);
    for (label, jobs, mode) in [
        ("full1", 1, CacheMode::Full),
        ("j1", 1, CacheMode::Default),
        ("j4", 4, CacheMode::Default),
    ] {
        let exe = out_dir.0.join(format!("app-{label}"));
        let res = Session::with_cache_dir(cache.0.clone())
            .with_cache_mode(mode)
            .with_jobs(jobs)
            .build_native_artifact(&input, &exe, &exe_req)
            .expect("native exe build");
        assert_eq!(
            res.warnings, full1.warnings,
            "{label}: exe warnings must match deterministic order"
        );
        let status = std::process::Command::new(&exe)
            .status()
            .expect("run mixed exe");
        assert!(status.success(), "{label}: mixed exe exited {status}");
    }
}

/// TEST-V2-W4-DB-BRIDGE-03: changing `ws.entry_module`, `ws.module_path`, or
/// `ws.discovery` must invalidate `bridge_v1` cache entries (`misses >= 1`).
#[test]
fn test_v2_w4_db_bridge_03_workspace_meta_invalidation() {
    let triple = bridge_host_triple();
    let exe_req = bridge_req(utiny_backend_llvm::EmitKind::Executable, 0);

    // 1. `ws.entry_module` switch across two `package main` Go modules.
    let go_entry_proj = TempDir::new("w4-bridge-03-entry");
    let go_entry_cache = TempDir::new("w4-bridge-03-entry-cache");
    let go_entry_out = TempDir::new("w4-bridge-03-entry-out");
    go_entry_proj.write("go.mod", "module example.com/two-mains\n\ngo 1.24\n");
    go_entry_proj.write(
        "cmd/a/main.go",
        "package main\nimport \"os\"\nfunc main() { os.Exit(11) }\n",
    );
    go_entry_proj.write(
        "cmd/b/main.go",
        "package main\nimport \"os\"\nfunc main() { os.Exit(22) }\n",
    );
    let write_go_entry_manifest = |entry: &str| {
        go_entry_proj.write(
            "project.json",
            &format!(
                r#"{{"schema_version":2,"language_profile":"go1/0.3","target":"native","target_triple":"{triple}","entry_module":"{entry}","modules":[{{"id":"app_a","language_profile":"go1/0.3","files":["cmd/a/main.go"]}},{{"id":"app_b","language_profile":"go1/0.3","files":["cmd/b/main.go"]}}]}}"#
            ),
        );
    };
    write_go_entry_manifest("app_a");
    let entry_manifest = go_entry_proj.0.join("project.json");
    let inp_a = ProjectInput::from_manifest_file(&entry_manifest).expect("load app_a");
    let exe_a = go_entry_out.0.join("app_a");
    let cold_a = Session::with_cache_dir(go_entry_cache.0.clone())
        .build_native_artifact(&inp_a, &exe_a, &exe_req)
        .expect("cold go app_a build");
    assert_eq!(cold_a.reuse.modules.hits, 0);
    assert!(cold_a.reuse.modules.misses >= 1);
    let warm_a = Session::with_cache_dir(go_entry_cache.0.clone())
        .build_native_artifact(&inp_a, &go_entry_out.0.join("app_a_warm"), &exe_req)
        .expect("warm go app_a build");
    assert_eq!(warm_a.reuse.modules.misses, 0);
    assert!(warm_a.reuse.modules.hits >= 1);
    assert_eq!(
        std::process::Command::new(&exe_a)
            .status()
            .expect("run app_a")
            .code(),
        Some(11)
    );

    write_go_entry_manifest("app_b");
    let inp_b = ProjectInput::from_manifest_file(&entry_manifest).expect("load app_b");
    let exe_b = go_entry_out.0.join("app_b");
    let inc_b = Session::with_cache_dir(go_entry_cache.0.clone())
        .build_native_artifact(&inp_b, &exe_b, &exe_req)
        .expect("inc go app_b build");
    assert!(
        inc_b.reuse.modules.misses >= 1,
        "changing ws.entry_module must invalidate bridge_v1 cache, got {:?}",
        inc_b.reuse.modules
    );
    assert_eq!(
        std::process::Command::new(&exe_b)
            .status()
            .expect("run app_b")
            .code(),
        Some(22),
        "rebuilt executable must reflect new entry_module app_b"
    );

    // 2. `ws.module_path` change on a Go workspace without go.mod.
    let go_mp_proj = TempDir::new("w4-bridge-03-modpath");
    let go_mp_cache = TempDir::new("w4-bridge-03-modpath-cache");
    let go_mp_out = TempDir::new("w4-bridge-03-modpath-out");
    go_mp_proj.write("main.go", "package main\nfunc main() {}\n");
    let write_go_mp_manifest = |mp: &str| {
        go_mp_proj.write(
            "project.json",
            &format!(
                r#"{{"schema_version":2,"language_profile":"go1/0.3","target":"native","target_triple":"{triple}","module_path":"{mp}","files":["main.go"]}}"#
            ),
        );
    };
    write_go_mp_manifest("example.com/alpha");
    let mp_manifest = go_mp_proj.0.join("project.json");
    let inp_mp1 = ProjectInput::from_manifest_file(&mp_manifest).expect("load mp1");
    let cold_mp = Session::with_cache_dir(go_mp_cache.0.clone())
        .build_native_artifact(&inp_mp1, &go_mp_out.0.join("mp1"), &exe_req)
        .expect("cold mp1");
    assert!(cold_mp.reuse.modules.misses >= 1);
    let warm_mp = Session::with_cache_dir(go_mp_cache.0.clone())
        .build_native_artifact(&inp_mp1, &go_mp_out.0.join("mp1_warm"), &exe_req)
        .expect("warm mp1");
    assert_eq!(warm_mp.reuse.modules.misses, 0);
    assert!(warm_mp.reuse.modules.hits >= 1);

    write_go_mp_manifest("example.com/beta");
    let inp_mp2 = ProjectInput::from_manifest_file(&mp_manifest).expect("load mp2");
    let inc_mp = Session::with_cache_dir(go_mp_cache.0.clone())
        .build_native_artifact(&inp_mp2, &go_mp_out.0.join("mp2"), &exe_req)
        .expect("inc mp2");
    assert!(
        inc_mp.reuse.modules.misses >= 1,
        "changing ws.module_path must invalidate bridge_v1 cache, got {:?}",
        inc_mp.reuse.modules
    );

    // 3. `ws.discovery` change on a workspace with identical files.
    let disc_proj = TempDir::new("w4-bridge-03-disc");
    let disc_cache = TempDir::new("w4-bridge-03-disc-cache");
    let disc_out = TempDir::new("w4-bridge-03-disc-out");
    disc_proj.write("main.cpp", "int main() { return 0; }\n");
    write_cpp_bridge_manifest(&disc_proj, None);
    let disc_manifest = disc_proj.0.join("project.json");
    let inp_disc1 = ProjectInput::from_manifest_file(&disc_manifest).expect("load disc1");
    let obj_req = bridge_req(utiny_backend_llvm::EmitKind::Object, 0);
    let cold_disc = Session::with_cache_dir(disc_cache.0.clone())
        .build_native_artifact(&inp_disc1, &disc_out.0.join("d1.o"), &obj_req)
        .expect("cold disc1");
    assert!(cold_disc.reuse.modules.misses >= 1);
    let warm_disc = Session::with_cache_dir(disc_cache.0.clone())
        .build_native_artifact(&inp_disc1, &disc_out.0.join("d1_warm.o"), &obj_req)
        .expect("warm disc1");
    assert_eq!(warm_disc.reuse.modules.misses, 0);
    assert!(warm_disc.reuse.modules.hits >= 1);

    let mut inp_disc2 = inp_disc1.clone();
    inp_disc2
        .workspace
        .as_mut()
        .expect("workspace config")
        .discovery = utiny_base::workspace_model::DiscoveryMode::CompileCommands;
    let inc_disc = Session::with_cache_dir(disc_cache.0.clone())
        .build_native_artifact(&inp_disc2, &disc_out.0.join("d2.o"), &obj_req)
        .expect("inc disc2");
    assert!(
        inc_disc.reuse.modules.misses >= 1,
        "changing ws.discovery must invalidate bridge_v1 cache, got {:?}",
        inc_disc.reuse.modules
    );
}

/// TEST-V2-W4-DB-BRIDGE-04: modifying `build.rs` in a Cargo `rust2024/0.1`
/// workspace must invalidate the `bridge_v1` cache and match `--full --jobs 1`.
#[test]
fn test_v2_w4_db_bridge_04_build_rs_invalidation() {
    let proj = TempDir::new("w4-bridge-04-buildrs");
    let cache = TempDir::new("w4-bridge-04-cache");
    let out_dir = TempDir::new("w4-bridge-04-out");
    proj.write(
        "Cargo.toml",
        "[package]\nname = \"utiny_buildrs_demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    proj.write(
        "build.rs",
        "fn main() {\n    println!(\"cargo:rustc-check-cfg=cfg(alt_val)\");\n    println!(\"cargo:rerun-if-changed=build.rs\");\n}\n",
    );
    proj.write(
        "src/main.rs",
        "fn main() {\n    let code = if cfg!(alt_val) { 29 } else { 13 };\n    std::process::exit(code);\n}\n",
    );
    let exe_req = bridge_req(utiny_backend_llvm::EmitKind::Executable, 0);

    let inp1 = ProjectInput::from_cargo_root(proj.0.clone()).expect("load cargo project 1");
    let exe1 = out_dir.0.join("demo1");
    let cold = Session::with_cache_dir(cache.0.clone())
        .build_native_artifact(&inp1, &exe1, &exe_req)
        .expect("cold rust build");
    assert_eq!(cold.reuse.modules.hits, 0);
    assert!(cold.reuse.modules.misses >= 1);
    assert_eq!(
        std::process::Command::new(&exe1)
            .status()
            .expect("run demo1")
            .code(),
        Some(13)
    );

    let warm = Session::with_cache_dir(cache.0.clone())
        .build_native_artifact(&inp1, &out_dir.0.join("demo1_warm"), &exe_req)
        .expect("warm rust build");
    assert_eq!(warm.reuse.modules.misses, 0);
    assert!(warm.reuse.modules.hits >= 1);

    // Edit build.rs to emit `cargo:rustc-cfg=alt_val`.
    proj.write(
        "build.rs",
        "fn main() {\n    println!(\"cargo:rustc-check-cfg=cfg(alt_val)\");\n    println!(\"cargo:rustc-cfg=alt_val\");\n    println!(\"cargo:rerun-if-changed=build.rs\");\n}\n",
    );
    let inp2 = ProjectInput::from_cargo_root(proj.0.clone()).expect("load cargo project 2");
    let exe_inc = out_dir.0.join("demo2_inc");
    let exe_full = out_dir.0.join("demo2_full");
    let inc = Session::with_cache_dir(cache.0.clone())
        .build_native_artifact(&inp2, &exe_inc, &exe_req)
        .expect("inc rust build after build.rs edit");
    assert!(
        inc.reuse.modules.misses >= 1,
        "modifying build.rs must invalidate bridge_v1 cache, got {:?}",
        inc.reuse.modules
    );
    let full = Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build_native_artifact(&inp2, &exe_full, &exe_req)
        .expect("full rust build after build.rs edit");
    assert_eq!(
        std::process::Command::new(&exe_inc)
            .status()
            .expect("run demo2_inc")
            .code(),
        Some(29)
    );
    assert_eq!(
        std::process::Command::new(&exe_full)
            .status()
            .expect("run demo2_full")
            .code(),
        Some(29)
    );
    assert_eq!(inc.warnings, full.warnings);
}
