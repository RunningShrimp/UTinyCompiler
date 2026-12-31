//! Integration tests moved out of `crates/utiny-driver/src/parallel.rs` (Wave 11 Track 11A)
//! plus direct tests for `include_surface_paths_digest` bounds and canonicalization (Bug 8).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::{Arc, Mutex};

use utiny_base::diagnostic::DiagnosticLimits;
use utiny_base::source::Snapshot;
use utiny_base::workspace_model::{
    DiscoveryMode, Manifest, ModuleSnapshot, WorkspaceConfig, WorkspaceSnapshot,
};
use utiny_db::{CompilationDb, CompilerHooks, FlagsInput, SourceInput, WorkspaceInput};
use utiny_driver::Session;
use utiny_driver::cache::{CacheMode, include_surface_paths_digest};
use utiny_driver::parallel::{
    SsaBuildConfig, SsaDbHooks, SsaWaveRunCtx, compile_modular_ssa_v3_parallel, host_default_triple,
};
use utiny_driver::workspace::ProjectInput;
use utiny_frontends::registry::FrontendRegistry;
use utiny_ir::ssa::{BlockId, SsaBlock, SsaFunction, SsaModuleData, Term};

fn is_valid_native_obj(bytes: &[u8]) -> bool {
    (bytes.len() >= 4 && &bytes[..4] == b"\x7fELF")
        || (bytes.len() >= 4
            && matches!(
                &bytes[..4],
                [0xcf, 0xfa, 0xed, 0xfe] | [0xfe, 0xed, 0xfa, 0xcf]
            ))
}

#[test]
fn test_v2_m4_p1_04_ssa_db_hooks_drive_full_pipeline_and_verify_ir() {
    let dir = std::env::temp_dir().join(format!("utiny-ssa-db-hooks-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    fs::write(dir.join("main.c"), "int main(void) { return 7; }\n").expect("write main.c");

    let input = ProjectInput {
        root: dir.clone(),
        manifest: Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["main.c".to_owned()],
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: Vec::new(),
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            forced_includes: Vec::new(),
            stdlib: true,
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
    let registry = FrontendRegistry::builtin_copy();
    let ws = input
        .capture_workspace_with_registry(&registry)
        .expect("capture ws");
    let frontend = registry.get("c11/0.3").expect("c11 frontend");
    let triple = host_default_triple().to_owned();
    let mod_snap = ModuleSnapshot {
        module_id: "main.c".to_owned(),
        language_profile: "c11/0.3".to_owned(),
        dir: None,
        files: vec!["main.c".to_owned()],
        include_dirs: Vec::new(),
        defines: BTreeMap::new(),
    };
    let mut units = BTreeMap::new();
    units.insert("main.c".to_owned(), mod_snap);

    let hooks = Arc::new(SsaDbHooks::new());
    let wave_ctx = Arc::new(SsaWaveRunCtx {
        ws: Arc::new(ws.clone()),
        units_by_id: Arc::new(units),
        module_deps: Arc::new(BTreeMap::new()),
        dep_interfaces: BTreeMap::new(),
        inlined_sources: Arc::new(BTreeSet::new()),
        inlined_by_includer: Arc::new(BTreeMap::new()),
        profile: "c11/0.3".to_owned(),
        ssa_cfg: SsaBuildConfig {
            target_triple: triple.clone(),
            ..SsaBuildConfig::default()
        },
        mode: CacheMode::Full,
        limits: DiagnosticLimits::default(),
        frontend: Arc::clone(frontend),
        shared_state: frontend.create_shared_state(),
        mem_units: Arc::new(Mutex::new(BTreeMap::new())),
        disk_dir: None,
        max_bytes: 1024 * 1024,
        run_meta: Mutex::new(BTreeMap::new()),
    });
    hooks.set_ctx(Some(wave_ctx));

    let hooks_dyn: Arc<dyn CompilerHooks> = Arc::clone(&hooks) as Arc<dyn CompilerHooks>;
    let db = CompilationDb::new(hooks_dyn);
    let src = SourceInput::new(
        &db,
        "main.c".to_owned(),
        b"int main(void) { return 7; }\n".to_vec(),
    );
    let flags = FlagsInput::new(
        &db,
        "c11/0.3".to_owned(),
        triple.clone(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        0,
        false,
        Vec::new(),
        "test-fp".to_owned(),
    );
    let ws_in = WorkspaceInput::new(&db, vec![src], Vec::new(), flags);

    let parsed = utiny_db::parse_unit(&db, src, ws_in);
    assert!(
        parsed.value.is_some(),
        "parse_unit failed: {:?}",
        parsed.diagnostics
    );

    let ir_out = utiny_db::compile_unit_ir(&db, src, ws_in);
    assert!(
        ir_out.value.is_some(),
        "compile_unit_ir failed: {:?}",
        ir_out.diagnostics
    );

    let obj_out = utiny_db::emit_object(&db, src, ws_in);
    let obj_bytes = obj_out
        .value
        .expect("emit_object must produce object bytes");
    assert!(
        is_valid_native_obj(&obj_bytes),
        "expected valid ELF/Mach-O object header, got {:?}",
        &obj_bytes[..obj_bytes.len().min(8)]
    );

    // Corrupt JSON IR bytes fail cleanly.
    let bad_json = hooks.emit_object(b"{corrupt", [0; 32], &triple);
    assert!(bad_json.value.is_none());
    assert!(!bad_json.diagnostics.is_empty());

    // Structurally invalid SSA IR fails verify_ssa (R4).
    let mut bad_data: SsaModuleData =
        serde_json::from_slice(ir_out.value.as_deref().expect("ir bytes")).expect("json ir");
    let bad_fn: &mut SsaFunction = bad_data.functions.iter_mut().next().expect("main fn").1;
    let bad_blk_id = bad_fn.entry.unwrap_or(BlockId(0));
    let bad_blk: &mut SsaBlock = bad_fn.blocks.get_mut(bad_blk_id.0).expect("entry block");
    bad_blk.term = Term::Br(BlockId(999));
    let bad_bytes = serde_json::to_vec(&bad_data).expect("serialize bad ir");
    let bad_ssa = hooks.emit_object(&bad_bytes, [0; 32], &triple);
    assert!(
        bad_ssa.value.is_none(),
        "corrupt SSA must be rejected by verify_ssa"
    );
    assert!(!bad_ssa.diagnostics.is_empty());

    // Toggling freestanding invalidates Salsa cleanly (no stale green hit).
    let sess = Session::new();
    let mut cache1 = sess.cache_access(&input);
    let cfg_hosted = SsaBuildConfig {
        freestanding: false,
        ..SsaBuildConfig::default()
    };
    let out1 = compile_modular_ssa_v3_parallel(
        Arc::clone(frontend),
        &ws,
        &ws.snapshot,
        "c11/0.3",
        &cfg_hosted,
        &mut cache1,
        1,
        DiagnosticLimits::default(),
    );
    assert!(!out1.diagnostics.has_errors());
    assert_eq!(cache1.reuse.modules.misses, 1);

    let mut cache2 = sess.cache_access(&input);
    let cfg_free = SsaBuildConfig {
        freestanding: true,
        ..SsaBuildConfig::default()
    };
    let out2 = compile_modular_ssa_v3_parallel(
        Arc::clone(frontend),
        &ws,
        &ws.snapshot,
        "c11/0.3",
        &cfg_free,
        &mut cache2,
        1,
        DiagnosticLimits::default(),
    );
    assert!(!out2.diagnostics.has_errors());
    assert_eq!(
        cache2.reuse.modules.hits, 0,
        "freestanding toggle must invalidate Salsa"
    );
    assert_eq!(cache2.reuse.modules.misses, 1);

    // TEST-V2-3A4-06: toggling unsigned_char / short_wchar / codegen_flags invalidates Salsa.
    let mut cache3 = sess.cache_access(&input);
    let cfg_uchar = SsaBuildConfig {
        freestanding: true,
        unsigned_char: true,
        ..SsaBuildConfig::default()
    };
    let out3 = compile_modular_ssa_v3_parallel(
        Arc::clone(frontend),
        &ws,
        &ws.snapshot,
        "c11/0.3",
        &cfg_uchar,
        &mut cache3,
        1,
        DiagnosticLimits::default(),
    );
    assert!(!out3.diagnostics.has_errors());
    assert_eq!(
        cache3.reuse.modules.hits, 0,
        "unsigned_char toggle must invalidate Salsa"
    );

    let mut cache4 = sess.cache_access(&input);
    let cfg_swchar = SsaBuildConfig {
        freestanding: true,
        unsigned_char: true,
        short_wchar: true,
        ..SsaBuildConfig::default()
    };
    let out4 = compile_modular_ssa_v3_parallel(
        Arc::clone(frontend),
        &ws,
        &ws.snapshot,
        "c11/0.3",
        &cfg_swchar,
        &mut cache4,
        1,
        DiagnosticLimits::default(),
    );
    assert!(!out4.diagnostics.has_errors());
    assert_eq!(
        cache4.reuse.modules.hits, 0,
        "short_wchar toggle must invalidate Salsa"
    );

    let mut cache5 = sess.cache_access(&input);
    let cfg_cg = SsaBuildConfig {
        freestanding: true,
        unsigned_char: true,
        short_wchar: true,
        codegen_flags: vec!["-mcmodel=kernel".to_owned()],
        ..SsaBuildConfig::default()
    };
    let out5 = compile_modular_ssa_v3_parallel(
        Arc::clone(frontend),
        &ws,
        &ws.snapshot,
        "c11/0.3",
        &cfg_cg,
        &mut cache5,
        1,
        DiagnosticLimits::default(),
    );
    assert!(!out5.diagnostics.has_errors());
    assert_eq!(
        cache5.reuse.modules.hits, 0,
        "codegen_flags toggle must invalidate Salsa"
    );

    let _ = fs::remove_dir_all(&dir);
}

fn empty_ws(root: &str, include_dirs: Vec<String>) -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        snapshot: Snapshot {
            id: "snap-surface".to_owned(),
            files: Vec::new(),
            diagnostics: Vec::new(),
        },
        discovery: DiscoveryMode::Explicit,
        module_path: None,
        root_dir: Some(root.to_owned()),
        modules: Vec::new(),
        headers: Vec::new(),
        include_dirs,
        defines: BTreeMap::new(),
        forced_includes: Vec::new(),
        stdlib: true,
        entry_module: None,
        language_standard: None,
        freestanding: false,
        unsigned_char: false,
        short_wchar: false,
        undefs: Vec::new(),
        codegen_flags: Vec::new(),
    }
}

// TEST-V2-W11-11A-BUG-08 (unit checks for include_surface_paths_digest)
#[test]
fn test_v2_w11_11a_bug_08_include_surface_canonical_dedup_and_bounds() {
    let dir = std::env::temp_dir().join(format!("utiny-w11a-surf-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let inc = dir.join("inc");
    fs::create_dir_all(&inc).expect("create inc");
    fs::write(inc.join("a.h"), "/* a */\n").expect("write a.h");
    let root = dir.to_string_lossy().into_owned();
    let abs_inc = inc.to_string_lossy().into_owned();

    // Equivalent spellings ("inc", "./inc", "inc/", abs path) canonicalize & deduplicate identically.
    let d1 = include_surface_paths_digest(&empty_ws(&root, vec!["inc".to_owned()]));
    let d2 = include_surface_paths_digest(&empty_ws(
        &root,
        vec!["./inc".to_owned(), "inc/".to_owned(), abs_inc],
    ));
    assert!(d1.is_some());
    assert_eq!(d1, d2, "normalized include_dirs must produce equal digest");

    // Non-existent relative duplicate spellings also normalize & deduplicate cleanly.
    let missing1 = include_surface_paths_digest(&empty_ws(&root, vec!["missing".to_owned()]));
    let missing2 = include_surface_paths_digest(&empty_ws(
        &root,
        vec!["./missing".to_owned(), "sub/../missing".to_owned()],
    ));
    assert!(missing1.is_some());
    assert_eq!(missing1, missing2);

    // Exceeding MAX_INCLUDE_SURFACE_DEPTH (8) returns None (fail closed).
    let deep = dir.join("deep/d1/d2/d3/d4/d5/d6/d7/d8/d9");
    fs::create_dir_all(&deep).expect("create deep dirs");
    fs::write(deep.join("x.h"), "/* deep */\n").expect("write deep x.h");
    assert_eq!(
        include_surface_paths_digest(&empty_ws(&root, vec!["deep".to_owned()])),
        None,
        "depth > MAX_INCLUDE_SURFACE_DEPTH must fail closed"
    );

    // Exceeding MAX_INCLUDE_SURFACE_ENTRIES (8192) returns None (fail closed).
    let wide = dir.join("wide");
    fs::create_dir_all(&wide).expect("create wide dir");
    for i in 0..8_193usize {
        fs::File::create(wide.join(format!("h{i}.h"))).expect("create wide header");
    }
    assert_eq!(
        include_surface_paths_digest(&empty_ws(&root, vec!["wide".to_owned()])),
        None,
        "entries > MAX_INCLUDE_SURFACE_ENTRIES must fail closed"
    );

    let _ = fs::remove_dir_all(&dir);
}

// TEST-V2-W11-11D-P2-CACHE-01 / TEST-V2-W11-11D-COV-DRIVER-HOOKS-01
#[test]
fn test_v2_w11_11d_ssa_db_hooks_errors_and_cache_p2() {
    // 1. SsaDbHooks called without active context -> E-DB-CONTEXT
    let hooks = SsaDbHooks::new();
    let d1 = hooks.parse_unit(b"", [0u8; 32]);
    assert!(d1.diagnostics.iter().any(|d| d.code == "E-DB-CONTEXT"));
    let d2 = hooks.compile_unit_ir(b"{}", [0u8; 32], [0u8; 32]);
    assert!(d2.diagnostics.iter().any(|d| d.code == "E-DB-CONTEXT"));

    // 2. SsaDbHooks with active context: missing unit & invalid PreparedSsaUnit bytes
    let dir = std::env::temp_dir().join(format!("utiny-w11d-hooks-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(dir.join("main.c"), "int main(void) { return 0; }\n").expect("write");
    let registry = FrontendRegistry::builtin_copy();
    let c_frontend = registry.get("c11/0.3").expect("c11 frontend");
    let ws = empty_ws(&dir.to_string_lossy(), Vec::new());
    let wave_ctx = Arc::new(SsaWaveRunCtx {
        ws: Arc::new(ws.clone()),
        units_by_id: Arc::new(BTreeMap::new()),
        module_deps: Arc::new(BTreeMap::new()),
        dep_interfaces: BTreeMap::new(),
        inlined_sources: Arc::new(BTreeSet::new()),
        inlined_by_includer: Arc::new(BTreeMap::new()),
        profile: "c11/0.3".to_owned(),
        ssa_cfg: SsaBuildConfig {
            target_triple: host_default_triple().to_owned(),
            ..SsaBuildConfig::default()
        },
        mode: CacheMode::Full,
        limits: DiagnosticLimits::default(),
        frontend: Arc::clone(c_frontend),
        shared_state: c_frontend.create_shared_state(),
        mem_units: Arc::new(Mutex::new(BTreeMap::new())),
        disk_dir: None,
        max_bytes: 1024 * 1024,
        run_meta: Mutex::new(BTreeMap::new()),
    });
    hooks.set_ctx(Some(wave_ctx));
    let miss = hooks.parse_unit_with_path("no_such.c", b"", [1u8; 32]);
    assert!(
        miss.diagnostics
            .iter()
            .any(|d| d.code == "E-PROJECT-MISSING-FILE")
    );
    let bad_deser = hooks.compile_unit_ir(b"not-json", [2u8; 32], [3u8; 32]);
    assert!(
        bad_deser
            .diagnostics
            .iter()
            .any(|d| d.code == "E-DB-DESERIALIZE")
    );

    // 3. Non-SSA frontend (cpp20 bridge) -> E-SPI-MODE
    let cpp_frontend = registry.get("cpp20/0.1").expect("cpp frontend");
    let cpp_ctx = Arc::new(SsaWaveRunCtx {
        ws: Arc::new(ws),
        units_by_id: Arc::new(BTreeMap::new()),
        module_deps: Arc::new(BTreeMap::new()),
        dep_interfaces: BTreeMap::new(),
        inlined_sources: Arc::new(BTreeSet::new()),
        inlined_by_includer: Arc::new(BTreeMap::new()),
        profile: "cpp20/0.1".to_owned(),
        ssa_cfg: SsaBuildConfig {
            target_triple: host_default_triple().to_owned(),
            ..SsaBuildConfig::default()
        },
        mode: CacheMode::Full,
        limits: DiagnosticLimits::default(),
        frontend: Arc::clone(cpp_frontend),
        shared_state: cpp_frontend.create_shared_state(),
        mem_units: Arc::new(Mutex::new(BTreeMap::new())),
        disk_dir: None,
        max_bytes: 1024 * 1024,
        run_meta: Mutex::new(BTreeMap::new()),
    });
    hooks.set_ctx(Some(cpp_ctx));
    let spi_err = hooks.parse_unit_with_path("a.cpp", b"", [4u8; 32]);
    assert!(spi_err.diagnostics.iter().any(|d| d.code == "E-SPI-MODE"));
    hooks.set_ctx(None);

    // 4. 11A P2-4: deep sibling directory after first truncated dir still returns None promptly
    let deep_a = dir.join("inc/a_deep/d1/d2/d3/d4/d5/d6/d7/d8/d9");
    let deep_b = dir.join("inc/b_sib/sub");
    fs::create_dir_all(&deep_a).expect("mkdir deep_a");
    fs::create_dir_all(&deep_b).expect("mkdir deep_b");
    fs::write(deep_a.join("x.h"), "/* x */\n").expect("write x.h");
    fs::write(deep_b.join("y.h"), "/* y */\n").expect("write y.h");
    let root = dir.to_string_lossy().into_owned();
    assert_eq!(
        include_surface_paths_digest(&empty_ws(&root, vec!["inc".to_owned()])),
        None
    );

    let _ = fs::remove_dir_all(&dir);
}

// TEST-V2-W11-11D-COV-DRIVER-ANALYZE-01
#[test]
fn test_v2_w11_11d_cov_driver_invalid_profile_and_error_report() {
    let dir = std::env::temp_dir().join(format!("utiny-w11d-drv-an-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(
        dir.join("main.c"),
        "int main(void) { return missing_sym; }\n",
    )
    .expect("write");

    let bad_input = ProjectInput {
        root: dir.clone(),
        manifest: Manifest {
            language_profile: "nonexistent/0.1".to_owned(),
            target: "native".to_owned(),
            files: vec!["main.c".to_owned()],
        },
        workspace: None,
    };
    let bad_chk = Session::new().check(&bad_input);
    assert!(!bad_chk.ok);
    assert!(
        bad_chk
            .diagnostics
            .iter()
            .any(|d| d.code == "E-PROJECT-UNKNOWN-PROFILE")
    );

    // Trigger session.rs Err(DiagnosticReport) enrichment path with source error
    let err_input = ProjectInput {
        root: dir.clone(),
        manifest: Manifest {
            language_profile: "c11-native/0.5".to_owned(),
            target: "native".to_owned(),
            files: vec!["main.c".to_owned()],
        },
        workspace: None,
    };
    let err_res = Session::new().build_native_artifact(
        &err_input,
        &dir.join("app"),
        &utiny_driver::artifact_io::NativeBuildRequest::default(),
    );
    assert!(err_res.is_err());

    // Exercise CFrontend::discover_unit_inlined_deps (non-opt forwarding entrypoint)
    let reg = FrontendRegistry::builtin_copy();
    let c_fe = reg.get("c11/0.3").expect("c11 fe");
    let ssa_c = c_fe.as_ssa_unit_compiler().expect("ssa compiler");
    let ws = empty_ws(&dir.to_string_lossy(), Vec::new());
    let mod_snap = ModuleSnapshot {
        module_id: "main.c".to_owned(),
        language_profile: "c11/0.3".to_owned(),
        dir: None,
        files: vec!["main.c".to_owned()],
        include_dirs: Vec::new(),
        defines: BTreeMap::new(),
    };
    let disc = ssa_c.discover_unit_inlined_deps(
        &ws,
        &mod_snap,
        host_default_triple(),
        None,
        false,
        DiagnosticLimits::default(),
        None,
    );
    assert!(disc.included_files.is_empty());

    let _ = fs::remove_dir_all(&dir);
}
