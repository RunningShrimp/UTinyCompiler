//! Wave 10 Track 10B strict TDD tests:
//! - `TEST-V2-W10-10B-DB-01`: `utiny-db` per-TU header closure precision
//!   (Part A: Salsa query-level `UnitHeaderDepsInput` + `*_scoped` queries;
//!   Part B: end-to-end `Session` incremental driver across workspace header,
//!   external header, and `__has_include` new-header invalidation matching `--full --jobs 1`).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use utiny_abi::TargetSpec;
use utiny_base::hash::blake3_digest;
use utiny_compiler::{CacheMode, CompiledProgram, ProjectInput, Session};
use utiny_db::{
    CompilationDb, CompilerHooks, FlagsInput, HeaderInput, Setter, SourceInput, TrackedOutput,
    UnitHeaderDepsInput, WorkspaceInput, compile_unit_ir_scoped, emit_object_scoped,
    parse_unit_scoped, unit_interface_digest_scoped,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-w10b-db-{tag}-{}-{}",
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

#[derive(Default)]
struct PerUnitCountingHooks {
    parse_counts: Mutex<BTreeMap<String, u64>>,
    ir_counts: Mutex<BTreeMap<String, u64>>,
    obj_counts: Mutex<BTreeMap<String, u64>>,
}

impl PerUnitCountingHooks {
    fn parse_count(&self, unit: &str) -> u64 {
        self.parse_counts
            .lock()
            .expect("lock")
            .get(unit)
            .copied()
            .unwrap_or(0)
    }

    fn ir_count(&self, unit: &str) -> u64 {
        self.ir_counts
            .lock()
            .expect("lock")
            .get(unit)
            .copied()
            .unwrap_or(0)
    }

    fn obj_count(&self, unit: &str) -> u64 {
        self.obj_counts
            .lock()
            .expect("lock")
            .get(unit)
            .copied()
            .unwrap_or(0)
    }
}

impl CompilerHooks for PerUnitCountingHooks {
    fn parse_unit(&self, source: &[u8], closure_digest: [u8; 32]) -> TrackedOutput<Vec<u8>> {
        self.parse_unit_with_path("", source, closure_digest)
    }

    fn parse_unit_with_path(
        &self,
        logical_path: &str,
        source: &[u8],
        closure_digest: [u8; 32],
    ) -> TrackedOutput<Vec<u8>> {
        *self
            .parse_counts
            .lock()
            .expect("lock")
            .entry(logical_path.to_owned())
            .or_insert(0) += 1;
        let payload = serde_json::to_vec(&(logical_path, source, closure_digest)).expect("ser");
        let iface = blake3_digest(&payload);
        TrackedOutput {
            value: Some(payload),
            diagnostics: Vec::new(),
            interface_digest: iface,
        }
    }

    fn compile_unit_ir(
        &self,
        parsed: &[u8],
        interface_digest: [u8; 32],
        flags_digest: [u8; 32],
    ) -> TrackedOutput<Vec<u8>> {
        let (path, _src, _closure): (String, Vec<u8>, [u8; 32]) =
            serde_json::from_slice(parsed).expect("de");
        *self
            .ir_counts
            .lock()
            .expect("lock")
            .entry(path.clone())
            .or_insert(0) += 1;
        let out = serde_json::to_vec(&(path, parsed, flags_digest)).expect("ser ir");
        TrackedOutput {
            value: Some(out),
            diagnostics: Vec::new(),
            interface_digest,
        }
    }

    fn emit_object(
        &self,
        ir: &[u8],
        interface_digest: [u8; 32],
        target_triple: &str,
    ) -> TrackedOutput<Vec<u8>> {
        let (path, _parsed, _flags): (String, Vec<u8>, [u8; 32]) =
            serde_json::from_slice(ir).expect("de ir");
        *self
            .obj_counts
            .lock()
            .expect("lock")
            .entry(path.clone())
            .or_insert(0) += 1;
        let mut out = ir.to_vec();
        out.extend_from_slice(target_triple.as_bytes());
        TrackedOutput {
            value: Some(out),
            diagnostics: Vec::new(),
            interface_digest,
        }
    }
}

fn entry_reason<'a>(outcome: &'a utiny_compiler::CheckOutcome, module_id: &str) -> &'a str {
    outcome
        .reuse
        .modules
        .entries
        .iter()
        .find(|e| e.module_id == module_id)
        .map(|e| e.reason)
        .unwrap_or_else(|| panic!("module `{module_id}` missing from reuse entries"))
}

fn assert_build_matches_full(
    sess: &Session,
    input: &ProjectInput,
    label: &str,
) -> utiny_compiler::BuildOutcome {
    let full = Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build(input)
        .unwrap_or_else(|e| panic!("{label}: full build failed: {:?}", e.diagnostics));
    let inc = sess
        .build(input)
        .unwrap_or_else(|e| panic!("{label}: inc build failed: {:?}", e.diagnostics));
    assert_eq!(full.snapshot_id, inc.snapshot_id, "{label}: snapshot_id");
    assert_eq!(full.warnings, inc.warnings, "{label}: warnings parity");
    match (&full.program, &inc.program) {
        (CompiledProgram::V3 { module: m_full, .. }, CompiledProgram::V3 { module: m_inc, .. }) => {
            assert_eq!(
                serde_json::to_vec(m_full.data()).expect("ser full"),
                serde_json::to_vec(m_inc.data()).expect("ser inc"),
                "{label}: V3 SSA IR parity vs --full --jobs 1"
            );
        }
        (a, b) => panic!(
            "{label}: expected V3 programs, got {} vs {}",
            a.artifact_format(),
            b.artifact_format()
        ),
    }
    inc
}

// TEST-V2-W10-10B-DB-01
#[test]
fn test_v2_w10_10b_db_01_per_tu_header_closure_precision() {
    // --- Part A: Salsa query-level precision ---
    let hooks = Arc::new(PerUnitCountingHooks::default());
    let mut db = CompilationDb::new(hooks.clone());

    let src_a = SourceInput::new(
        &db,
        "a.c".to_owned(),
        b"#include \"a.h\"\nint a(void) { return A; }\n".to_vec(),
    );
    let src_b = SourceInput::new(
        &db,
        "b.c".to_owned(),
        b"#include \"b.h\"\nint b(void) { return B; }\n".to_vec(),
    );
    let hdr_a = HeaderInput::new(&db, "a.h".to_owned(), b"#define A 1\n".to_vec());
    let hdr_b = HeaderInput::new(&db, "b.h".to_owned(), b"#define B 2\n".to_vec());
    let hdr_c = HeaderInput::new(&db, "c.h".to_owned(), b"#define C 3\n".to_vec());
    let flags = FlagsInput::new(
        &db,
        "c".to_owned(),
        TargetSpec::from_triple("x86_64-unknown-linux-gnu")
            .expect("target")
            .triple
            .to_owned(),
        vec![("MODE".to_owned(), Some("1".to_owned()))],
        vec!["inc".to_owned()],
        Vec::new(),
        1,
        false,
        Vec::new(),
        "utiny-w10b".to_owned(),
    );
    let ws = WorkspaceInput::new(&db, vec![src_a, src_b], vec![hdr_a, hdr_b], flags);

    let paths_v1 = blake3_digest(b"a.h\nb.h");
    let deps_a = UnitHeaderDepsInput::new(&db, Some(vec![hdr_a]), paths_v1);
    let deps_b = UnitHeaderDepsInput::new(&db, Some(vec![hdr_b]), paths_v1);

    // 1. Cold query invokes parse/ir/obj once each.
    let _ = parse_unit_scoped(&db, src_a, deps_a, ws);
    let _ = unit_interface_digest_scoped(&db, src_a, deps_a, ws);
    let _ = compile_unit_ir_scoped(&db, src_a, deps_a, ws);
    let _ = emit_object_scoped(&db, src_a, deps_a, ws);
    let _ = emit_object_scoped(&db, src_b, deps_b, ws);
    assert_eq!(hooks.parse_count("a.c"), 1);
    assert_eq!(hooks.ir_count("a.c"), 1);
    assert_eq!(hooks.obj_count("a.c"), 1);
    assert_eq!(hooks.parse_count("b.c"), 1);
    assert_eq!(hooks.ir_count("b.c"), 1);
    assert_eq!(hooks.obj_count("b.c"), 1);

    // 2. Edit b.h bytes -> ONLY b.c invalidates; a.c stays at 1/1/1.
    hdr_b.set_bytes(&mut db).to(b"#define B 20\n".to_vec());
    let _ = emit_object_scoped(&db, src_a, deps_a, ws);
    let _ = emit_object_scoped(&db, src_b, deps_b, ws);
    assert_eq!(
        hooks.parse_count("a.c"),
        1,
        "editing b.h must not re-parse a.c"
    );
    assert_eq!(hooks.ir_count("a.c"), 1, "editing b.h must not re-ir a.c");
    assert_eq!(hooks.obj_count("a.c"), 1, "editing b.h must not re-obj a.c");
    assert_eq!(hooks.parse_count("b.c"), 2);
    assert_eq!(hooks.ir_count("b.c"), 2);
    assert_eq!(hooks.obj_count("b.c"), 2);

    // 3. Adding an unrelated header to ws.headers without changing header_paths_digest
    //    must NOT invalidate scoped a.c / b.c queries.
    ws.set_headers(&mut db).to(vec![hdr_a, hdr_b, hdr_c]);
    let _ = emit_object_scoped(&db, src_a, deps_a, ws);
    let _ = emit_object_scoped(&db, src_b, deps_b, ws);
    assert_eq!(hooks.parse_count("a.c"), 1);
    assert_eq!(hooks.parse_count("b.c"), 2);

    // 4. Editing header_paths_digest (new header / __has_include / shadowing) invalidates BOTH.
    let paths_v2 = blake3_digest(b"a.h\nb.h\nc.h");
    deps_a.set_header_paths_digest(&mut db).to(paths_v2);
    deps_b.set_header_paths_digest(&mut db).to(paths_v2);
    let _ = emit_object_scoped(&db, src_a, deps_a, ws);
    let _ = emit_object_scoped(&db, src_b, deps_b, ws);
    assert_eq!(hooks.parse_count("a.c"), 2);
    assert_eq!(hooks.ir_count("a.c"), 2);
    assert_eq!(hooks.parse_count("b.c"), 3);
    assert_eq!(hooks.ir_count("b.c"), 3);

    // 5. Conservative None fallback invalidates when any ws.headers changes.
    let deps_none = UnitHeaderDepsInput::new(&db, None, paths_v2);
    let _ = emit_object_scoped(&db, src_a, deps_none, ws);
    assert_eq!(hooks.parse_count("a.c"), 3);
    hdr_c.set_bytes(&mut db).to(b"#define C 30\n".to_vec());
    let _ = emit_object_scoped(&db, src_a, deps_none, ws);
    assert_eq!(
        hooks.parse_count("a.c"),
        4,
        "None deps must conservatively invalidate on any ws.headers edit"
    );

    // --- Part B: End-to-end Session incremental driver test ---
    let proj = TempDir::new("session-proj");
    let ext_dir = TempDir::new("session-ext");
    let cache = TempDir::new("session-cache");
    let ext_inc = ext_dir.0.to_string_lossy().into_owned();

    ext_dir.write("ext.h", "#define EXT_VAL 5\n");
    proj.write("inc/a.h", "#pragma once\n#define A_VAL 10\n");
    proj.write("inc/b.h", "#pragma once\n#define B_VAL 20\n");
    proj.write(
        "a.c",
        concat!(
            "#include \"a.h\"\n",
            "#if __has_include(\"new_hdr.h\")\n",
            "#include \"new_hdr.h\"\n",
            "#else\n",
            "#define NEW_VAL 0\n",
            "#endif\n",
            "int fa(int unused_param) { return A_VAL + NEW_VAL; }\n",
        ),
    );
    proj.write(
        "b.c",
        &format!("#include \"b.h\"\n#include \"{ext_inc}/ext.h\"\nint fb(void) {{ return B_VAL + EXT_VAL; }}\n"),
    );
    proj.write(
        "main.c",
        "int fa(int unused_param);\nint fb(void);\nint main(void) { return fa(1) + fb(); }\n",
    );
    let manifest_json = serde_json::json!({
        "language_profile": "c11/0.3",
        "target": "native",
        "files": ["a.c", "b.c", "main.c"],
        "include_dirs": ["inc"],
        "stdlib": false
    })
    .to_string();
    proj.write("project.json", &manifest_json);
    let manifest = proj.0.join("project.json");
    let sess = Session::with_cache_dir(cache.0.clone()).with_jobs(2);

    // Build #1 (cold): all compile, W-UNUSED-PARAM emitted from a.c.
    let inp1 = ProjectInput::from_manifest_file(&manifest).expect("load 1");
    let c1 = sess.check(&inp1);
    assert!(c1.ok, "build 1 failed: {:?}", c1.diagnostics);
    assert_eq!(c1.reuse.modules.hits, 0);
    assert_eq!(c1.reuse.modules.misses, 3);
    assert!(
        c1.diagnostics.iter().any(|d| d.code == "W-UNUSED-PARAM"),
        "expected W-UNUSED-PARAM warning in a.c, got: {:?}",
        c1.diagnostics
    );
    let warn_count_1 = c1.warning_count;

    // Build #2 (edit b.h only): a.c hits, b.c recompiles, warning preserved, matches full.
    proj.write("inc/b.h", "#pragma once\n#define B_VAL 25\n");
    let inp2 = ProjectInput::from_manifest_file(&manifest).expect("load 2");
    let c2 = sess.check(&inp2);
    assert!(c2.ok, "build 2 failed: {:?}", c2.diagnostics);
    assert_eq!(entry_reason(&c2, "a.c"), "session_hit");
    assert_ne!(entry_reason(&c2, "b.c"), "session_hit");
    assert_eq!(c2.warning_count, warn_count_1);
    assert!(c2.diagnostics.iter().any(|d| d.code == "W-UNUSED-PARAM"));
    assert_build_matches_full(&sess, &inp2, "build2-b-hdr");

    // Build #3 (edit external ext.h only): a.c STILL hits (no Salsa nuke!), b.c recompiles.
    ext_dir.write("ext.h", "#define EXT_VAL 7\n");
    let inp3 = ProjectInput::from_manifest_file(&manifest).expect("load 3");
    let c3 = sess.check(&inp3);
    assert!(c3.ok, "build 3 failed: {:?}", c3.diagnostics);
    assert_eq!(
        entry_reason(&c3, "a.c"),
        "session_hit",
        "editing external ext.h must not nuke Salsa or recompile a.c"
    );
    assert_ne!(entry_reason(&c3, "b.c"), "session_hit");
    assert_eq!(c3.warning_count, warn_count_1);
    assert_build_matches_full(&sess, &inp3, "build3-ext-hdr");

    // Build #4 (edit a.h only): a.c recompiles, b.c hits.
    proj.write("inc/a.h", "#pragma once\n#define A_VAL 15\n");
    let inp4 = ProjectInput::from_manifest_file(&manifest).expect("load 4");
    let c4 = sess.check(&inp4);
    assert!(c4.ok, "build 4 failed: {:?}", c4.diagnostics);
    assert_ne!(entry_reason(&c4, "a.c"), "session_hit");
    assert_eq!(entry_reason(&c4, "b.c"), "session_hit");
    assert_eq!(c4.warning_count, warn_count_1);
    assert_build_matches_full(&sess, &inp4, "build4-a-hdr");

    // Build #5 (create new_hdr.h in workspace -I dir for __has_include): a.c invalidates & sees it.
    proj.write("inc/new_hdr.h", "#pragma once\n#define NEW_VAL 84\n");
    let inp5 = ProjectInput::from_manifest_file(&manifest).expect("load 5");
    let c5 = sess.check(&inp5);
    assert!(c5.ok, "build 5 failed: {:?}", c5.diagnostics);
    assert_ne!(
        entry_reason(&c5, "a.c"),
        "session_hit",
        "new header in workspace -I dir must invalidate a.c for __has_include"
    );
    let b5 = assert_build_matches_full(&sess, &inp5, "build5-new-hdr");
    let ir_json = match &b5.program {
        CompiledProgram::V3 { module, .. } => serde_json::to_string(module.data()).expect("ser"),
        other => panic!("expected V3 program, got {}", other.artifact_format()),
    };
    assert!(
        ir_json.contains("\"value\":84") && ir_json.contains("\"value\":15"),
        "expected A_VAL(15) and NEW_VAL(84) visible in V3 IR at -O0, got: {ir_json}"
    );
}
