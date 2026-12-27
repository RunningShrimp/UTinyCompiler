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
        true,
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
