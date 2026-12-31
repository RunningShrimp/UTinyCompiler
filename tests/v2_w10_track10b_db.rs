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

// TEST-V2-W10-10B-FIX-DB-01
#[test]
fn test_v2_w10_10b_fix_db_01_include_surface_and_o2_incremental() {
    use utiny_base::workspace_model::{DiscoveryMode, Manifest, ModuleSpec, WorkspaceConfig};
    use utiny_compiler::{NativeBuildRequest, backend::EmitKind};

    let proj = TempDir::new("fix-proj");
    let ext_dir = TempDir::new("fix-ext");
    let sym_dir = TempDir::new("fix-sym");
    let cache = TempDir::new("fix-cache");
    let out_dir = TempDir::new("fix-out");
    let ext_inc = ext_dir.0.to_string_lossy().into_owned();

    sym_dir.write("target_v1.h", "#define SYM_VAL 31\n");
    sym_dir.write("target_v2.h", "#define SYM_VAL 37\n");
    proj.write("inc/a.h", "#pragma once\n#define A_VAL 10\n");
    proj.write("inc/b.h", "#pragma once\n#define B_VAL 20\n");
    proj.write("inc/c.h", "#pragma once\n#define C_VAL 55\n");
    proj.write(
        "a.c",
        concat!(
            "#include \"a.h\"\n",
            "#ifndef C_VAL\n",
            "#define C_VAL 0\n",
            "#endif\n",
            "#if __has_include(\"ext_new.h\")\n",
            "#include \"ext_new.h\"\n",
            "#else\n",
            "#define EXT_NEW 0\n",
            "#endif\n",
            "#if __has_include(\"sub/sub_new.h\")\n",
            "#include \"sub/sub_new.h\"\n",
            "#else\n",
            "#define SUB_NEW 0\n",
            "#endif\n",
            "#if __has_include(\"sym_new.h\")\n",
            "#include \"sym_new.h\"\n",
            "#else\n",
            "#define SYM_VAL 0\n",
            "#endif\n",
            "#if __has_include(\"ext_o2.h\")\n",
            "#include \"ext_o2.h\"\n",
            "#else\n",
            "#define EXT_O2 0\n",
            "#endif\n",
            "int fa(void) { return A_VAL + C_VAL + EXT_NEW + SUB_NEW + SYM_VAL + EXT_O2; }\n",
        ),
    );
    proj.write("b.c", "#include \"b.h\"\nint fb(void) { return B_VAL; }\n");
    proj.write(
        "main.c",
        "int fa(void);\nint fb(void);\nint main(void) { return fa() + fb(); }\n",
    );

    let make_input = || ProjectInput {
        root: proj.0.clone(),
        manifest: Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["a.c".to_owned(), "b.c".to_owned(), "main.c".to_owned()],
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: vec![ModuleSpec {
                id: "app".to_owned(),
                dir: None,
                files: vec!["a.c".to_owned(), "b.c".to_owned(), "main.c".to_owned()],
                include_dirs: Vec::new(),
                defines: BTreeMap::new(),
                language_profile: "c11/0.3".to_owned(),
                exports: Vec::new(),
                imports: Vec::new(),
                target_triple: None,
                abi: None,
            }],
            include_dirs: vec!["inc".to_owned(), ext_inc.clone()],
            defines: BTreeMap::new(),
            forced_includes: Vec::new(),
            stdlib: false,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    };
    let ir_of = |sess: &Session, inp: &ProjectInput, label: &str| -> String {
        let b = assert_build_matches_full(sess, inp, label);
        match &b.program {
            CompiledProgram::V3 { module, .. } => {
                serde_json::to_string(module.data()).expect("ser ir")
            }
            other => panic!("{label}: expected V3, got {}", other.artifact_format()),
        }
    };

    let sess = Session::with_cache_dir(cache.0.clone()).with_jobs(2);

    // 1. Cold build.
    let inp = make_input();
    let c1 = sess.check(&inp);
    assert!(c1.ok, "build 1 failed: {:?}", c1.diagnostics);
    assert_eq!(c1.reuse.modules.hits, 0);
    assert_eq!(c1.reuse.modules.misses, 3);

    // 2. P2-2: Unchanged Build #2 must yield 0 recompiles (all hits).
    let c2 = sess.check(&inp);
    assert!(c2.ok, "build 2 failed: {:?}", c2.diagnostics);
    assert_eq!(
        c2.reuse.modules.hits, 3,
        "unchanged rebuild must hit all 3 units"
    );
    assert_eq!(
        c2.reuse.modules.misses, 0,
        "unchanged rebuild must have 0 misses"
    );

    // 3. P1-3 Subcase A: add ext_new.h in external -I dir.
    ext_dir.write("ext_new.h", "#define EXT_NEW 41\n");
    let c3 = sess.check(&inp);
    assert!(c3.ok, "build 3 failed: {:?}", c3.diagnostics);
    assert_ne!(
        entry_reason(&c3, "a.c"),
        "session_hit",
        "P1-3A: new header in external -I dir must invalidate a.c"
    );
    let ir3 = ir_of(&sess, &inp, "p1-3a-ext-new");
    assert!(
        ir3.contains("\"value\":41"),
        "P1-3A: expected EXT_NEW(41) in IR, got: {ir3}"
    );

    // 4. P1-3 Subcase B: add inc/sub/sub_new.h in subdir of workspace -I dir.
    proj.write("inc/sub/sub_new.h", "#define SUB_NEW 73\n");
    let c4 = sess.check(&inp);
    assert!(c4.ok, "build 4 failed: {:?}", c4.diagnostics);
    assert_ne!(
        entry_reason(&c4, "a.c"),
        "session_hit",
        "P1-3B: new header in workspace -I subdir must invalidate a.c"
    );
    let ir4 = ir_of(&sess, &inp, "p1-3b-sub-new");
    assert!(
        ir4.contains("\"value\":73") && ir4.contains("\"value\":41"),
        "P1-3B: expected SUB_NEW(73) and EXT_NEW(41) in IR, got: {ir4}"
    );

    // 5. P1-3 Subcase C: add, retarget, and remove symlink sym_new.h in external -I dir.
    //    (Workspace capture intentionally rejects symlinks in workspace-relative inc/.)
    let sym_path = ext_dir.0.join("sym_new.h");
    std::os::unix::fs::symlink(sym_dir.0.join("target_v1.h"), &sym_path).expect("symlink v1");
    let c5 = sess.check(&inp);
    assert!(c5.ok, "build 5 failed: {:?}", c5.diagnostics);
    assert_ne!(
        entry_reason(&c5, "a.c"),
        "session_hit",
        "P1-3C: adding symlink header must invalidate a.c"
    );
    let ir5 = ir_of(&sess, &inp, "p1-3c-sym-add");
    assert!(
        ir5.contains("\"value\":31"),
        "P1-3C: expected SYM_VAL(31) in IR, got: {ir5}"
    );

    fs::remove_file(&sym_path).expect("rm sym v1");
    std::os::unix::fs::symlink(sym_dir.0.join("target_v2.h"), &sym_path).expect("symlink v2");
    let c6 = sess.check(&inp);
    assert!(c6.ok, "build 6 failed: {:?}", c6.diagnostics);
    assert_ne!(
        entry_reason(&c6, "a.c"),
        "session_hit",
        "P1-3C: retargeting symlink header must invalidate a.c"
    );
    let ir6 = ir_of(&sess, &inp, "p1-3c-sym-retarget");
    assert!(
        ir6.contains("\"value\":37") && !ir6.contains("\"value\":31"),
        "P1-3C: expected SYM_VAL(37) after retarget, got: {ir6}"
    );

    fs::remove_file(&sym_path).expect("rm sym v2");
    let c7 = sess.check(&inp);
    assert!(c7.ok, "build 7 failed: {:?}", c7.diagnostics);
    // Removing sym_new.h restores Step 4's exact include surface, so either a recompile
    // or a content-addressed hit on Step 4's entry (NOT Step 6's SYM_VAL=37) is valid.
    let ir7 = ir_of(&sess, &inp, "p1-3c-sym-rm");
    assert!(
        !ir7.contains("\"value\":37")
            && !ir7.contains("\"value\":31")
            && ir7.contains("\"value\":41")
            && ir7.contains("\"value\":73"),
        "P1-3C: removed symlink header must stop contributing 31/37, got: {ir7}"
    );

    // 6. P2-2: editing a.h to newly #include "c.h" invalidates a.c (not b.c) and picks up c.h.
    proj.write(
        "inc/a.h",
        "#pragma once\n#include \"c.h\"\n#define A_VAL 11\n",
    );
    let c8 = sess.check(&inp);
    assert!(c8.ok, "build 8 failed: {:?}", c8.diagnostics);
    assert_ne!(
        entry_reason(&c8, "a.c"),
        "session_hit",
        "P2-2: editing a.h to include c.h must invalidate a.c"
    );
    assert_eq!(
        entry_reason(&c8, "b.c"),
        "session_hit",
        "P2-2: editing a.h must not invalidate b.c"
    );
    let ir8 = ir_of(&sess, &inp, "p2-2-a-includes-c");
    assert!(
        ir8.contains("\"value\":55") && ir8.contains("\"value\":11"),
        "P2-2: expected C_VAL(55) and A_VAL(11) in IR, got: {ir8}"
    );
    proj.write("inc/c.h", "#pragma once\n#define C_VAL 66\n");
    let c9 = sess.check(&inp);
    assert!(c9.ok, "build 9 failed: {:?}", c9.diagnostics);
    assert_ne!(
        entry_reason(&c9, "a.c"),
        "session_hit",
        "P2-2: subsequent edit to newly-included c.h must invalidate a.c"
    );
    assert_eq!(
        entry_reason(&c9, "b.c"),
        "session_hit",
        "P2-2: editing c.h must not invalidate b.c"
    );
    let ir9 = ir_of(&sess, &inp, "p2-2-c-edited");
    assert!(
        ir9.contains("\"value\":66"),
        "P2-2: expected updated C_VAL(66) in IR, got: {ir9}"
    );

    // 7. P2-2: end-to-end Session native build at -O2 (None fallback path) matches --full --jobs 1
    //    after both workspace header edit (b.h) and external -I new header (ext_o2.h).
    let o2_req = NativeBuildRequest {
        emit: EmitKind::Object,
        opt_level: 2,
        ..NativeBuildRequest::default()
    };
    let inc_o2_path = out_dir.0.join("inc.o");
    let full_o2_path = out_dir.0.join("full.o");
    let sess_o2 = Session::with_cache_dir(cache.0.join("o2")).with_jobs(2);
    let r1 = sess_o2
        .build_native_artifact(&inp, &inc_o2_path, &o2_req)
        .expect("o2 cold");
    assert_eq!(r1.warnings.len(), 0);
    proj.write("inc/b.h", "#pragma once\n#define B_VAL 99\n");
    ext_dir.write("ext_o2.h", "#define EXT_O2 88\n");
    let r2 = sess_o2
        .build_native_artifact(&inp, &inc_o2_path, &o2_req)
        .expect("o2 inc after b.h + ext_o2.h edits");
    let full_o2 = Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build_native_artifact(&inp, &full_o2_path, &o2_req)
        .expect("o2 full");
    assert_eq!(r2.warnings, full_o2.warnings, "P2-2 -O2 warnings parity");
    assert_eq!(
        fs::read(&inc_o2_path).expect("read inc.o"),
        fs::read(&full_o2_path).expect("read full.o"),
        "P2-2 -O2 object artifact must match --full --jobs 1 byte-for-byte"
    );
}
