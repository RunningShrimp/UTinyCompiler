//! Wave 8 Track 8D (`TEST-V2-W8-8D-COV-*`, `AC-W8-07`):
//! behavior-focused tests exercising uncovered edge cases and error paths in
//! `utiny-abi`, `utiny-base`, `utiny-db`, `utiny-ir`, `utiny-driver`, and `utiny-cli`.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_abi::header::{
    AbiHeaderFunc, AbiHeaderManifest, AbiHeaderParam, AbiHeaderType, emit_c_header,
    type_reaches_handle,
};
use utiny_base::diagnostic::{Diagnostic, TruncationMeta};
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRegistry, ExplainRule};
use utiny_base::workspace_model::Manifest;
use utiny_db::inputs::{FlagsInput, HeaderInput, SourceInput, WorkspaceInput};
use utiny_db::queries::{
    CompilationDb, CompilerHooks, TrackedOutput, compile_unit_ir, emit_object, source_digest,
    unit_cache_key,
};
use utiny_driver::CheckOutcome;
use utiny_driver::Session;
use utiny_driver::cache::Reuse;
use utiny_driver::workspace::{
    ArtifactSink, FsArtifactSink, FsSourceStore, ProjectInput, SourceStore, discover_root,
    validate_profile, validate_profile_target_pair,
};
use utiny_frontends::registry::FrontendRegistry;
use utiny_ir::ssa::{
    GlobalData, GlobalInit, Linkage, SsaModule, SsaModuleBuilder, SsaType, SsaTypeTable,
    SymbolAlias, SymbolRef, SymbolVisibility,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w8d-cov-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let p = self.path(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&p, contents).expect("write file");
        p
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn test_v2_w8_8d_cov_01_abi_header_and_handle_reachability() {
    let manifest = AbiHeaderManifest {
        include_guard: "UTINY_COV_H".to_owned(),
        abi_id: "utiny.abi.v1".to_owned(),
        abi_version: "1".to_owned(),
        target_triple: "x86_64-unknown-linux-gnu".to_owned(),
        types: vec![AbiHeaderType {
            decl: "typedef struct Handle { uint64_t id; } Handle;".to_owned(),
            contains_handle: true,
        }],
        functions: vec![
            AbiHeaderFunc {
                symbol: "cov_noop".to_owned(),
                return_type: "void".to_owned(),
                params: vec![],
            },
            AbiHeaderFunc {
                symbol: "cov_use".to_owned(),
                return_type: "int32_t".to_owned(),
                params: vec![AbiHeaderParam {
                    name: "h".to_owned(),
                    c_type: "Handle".to_owned(),
                }],
            },
        ],
    };
    let rendered = emit_c_header(&manifest);
    assert!(rendered.contains("/* opaque handle-bearing type */"));
    assert!(rendered.contains("void cov_noop(void);"));
    assert!(rendered.contains("int32_t cov_use(Handle h);"));

    // Node 0 -> [1, 2], Node 1 -> [0] (cycle), Node 2 -> [3] (handle), Node 4 -> [5] (no handle).
    let is_handle = |n: u32| n == 3;
    let children = |n: u32| match n {
        0 => vec![1, 2],
        1 => vec![0],
        2 => vec![3],
        4 => vec![5],
        _ => vec![],
    };
    let mut visited = BTreeSet::new();
    assert!(type_reaches_handle(0, &mut visited, is_handle, children));
    let mut visited_direct = BTreeSet::new();
    assert!(type_reaches_handle(
        3,
        &mut visited_direct,
        is_handle,
        children
    ));
    let mut visited_none = BTreeSet::new();
    assert!(!type_reaches_handle(
        4,
        &mut visited_none,
        is_handle,
        children
    ));
}

#[test]
fn test_v2_w8_8d_cov_02_explain_registry_merge_aliases_and_profiles() {
    let mut reg = ExplainRegistry::new();
    let rule_a = ExplainRule {
        explain_id: "E-COV-TEST".to_owned(),
        code: "E-COV-TEST".to_owned(),
        category: "project_config".to_owned(),
        stage: "parse".to_owned(),
        summary: "coverage sample rule".to_owned(),
        rule: "keep inputs valid".to_owned(),
        applicable_profiles: vec!["c11/0.3".to_owned()],
        examples: vec![
            ExplainExample {
                bad: "int x = ;".to_owned(),
                good: "int x = 1;".to_owned(),
                note: Some("supply initializer".to_owned()),
            },
            ExplainExample {
                bad: "int y = ;".to_owned(),
                good: "int y = 2;".to_owned(),
                note: None,
            },
        ],
    };
    let human = rule_a.render_human();
    assert!(human.contains("Profiles: c11/0.3"));
    assert!(human.contains("Example 1:"));
    assert!(human.contains("Example 2:"));
    assert!(human.contains("Note: supply initializer"));

    reg.register(rule_a.clone());
    assert!(reg.register_unique(rule_a.clone()).is_err());
    assert_eq!(reg.rules().len(), 1);
    assert!(reg.lookup("E-COV-TEST", Some("go")).is_none());
    assert!(reg.lookup("E-COV-TEST", Some("c11/0.3")).is_some());

    // merge_rule unions non-wildcard profiles and avoids duplicating existing entries.
    let mut rule_b = rule_a.clone();
    rule_b.applicable_profiles = vec!["c11/0.3".to_owned(), "cpp".to_owned()];
    reg.merge_rule(rule_b);
    let merged = reg.lookup("E-COV-TEST", Some("cpp")).expect("cpp merged");
    assert_eq!(merged.applicable_profiles, vec!["c11/0.3", "cpp"]);

    // Wildcard rule short-circuits merging.
    let wild = ExplainRule {
        explain_id: "E-COV-WILD".to_owned(),
        code: "E-COV-WILD".to_owned(),
        category: "project_config".to_owned(),
        stage: "parse".to_owned(),
        summary: "wild rule".to_owned(),
        rule: "any profile".to_owned(),
        applicable_profiles: vec!["*".to_owned()],
        examples: vec![],
    };
    reg.merge_rule(wild.clone());
    let mut wild_extra = wild;
    wild_extra.applicable_profiles = vec!["python".to_owned()];
    reg.merge_rule(wild_extra);
    assert_eq!(
        reg.lookup("E-COV-WILD", Some("python"))
            .expect("wildcard lookup")
            .applicable_profiles,
        vec!["*"]
    );

    reg.register_alias("E-COV-ALIAS", "E-COV-TEST");
    assert_eq!(reg.aliases().len(), 1);
    assert_eq!(
        reg.all_ids(),
        vec!["E-COV-ALIAS", "E-COV-TEST", "E-COV-WILD"]
    );
}

struct FailingHooks {
    fail_parse: bool,
    fail_ir: bool,
}

impl CompilerHooks for FailingHooks {
    fn parse_unit(&self, _source: &[u8], _closure_digest: [u8; 32]) -> TrackedOutput<Vec<u8>> {
        if self.fail_parse {
            TrackedOutput {
                value: None,
                diagnostics: vec![*Diagnostic::project_config(
                    "E-C-PREPROC",
                    "synthetic parse failure",
                    "fix input",
                )],
                interface_digest: [1u8; 32],
            }
        } else {
            TrackedOutput {
                value: Some(b"parsed".to_vec()),
                diagnostics: vec![],
                interface_digest: [2u8; 32],
            }
        }
    }

    fn compile_unit_ir(
        &self,
        _parsed: &[u8],
        _interface_digest: [u8; 32],
        _flags_digest: [u8; 32],
    ) -> TrackedOutput<Vec<u8>> {
        if self.fail_ir {
            TrackedOutput {
                value: None,
                diagnostics: vec![*Diagnostic::project_config(
                    "E-C-TYPE",
                    "synthetic ir failure",
                    "fix type",
                )],
                interface_digest: [3u8; 32],
            }
        } else {
            TrackedOutput {
                value: Some(b"ir".to_vec()),
                diagnostics: vec![],
                interface_digest: [4u8; 32],
            }
        }
    }

    fn emit_object(
        &self,
        _ir: &[u8],
        _interface_digest: [u8; 32],
        _target_triple: &str,
    ) -> TrackedOutput<Vec<u8>> {
        TrackedOutput {
            value: Some(b"obj".to_vec()),
            diagnostics: vec![],
            interface_digest: [5u8; 32],
        }
    }
}

#[test]
fn test_v2_w8_8d_cov_03_salsa_queries_digest_and_error_short_circuit() {
    let db_parse_fail = CompilationDb::new(Arc::new(FailingHooks {
        fail_parse: true,
        fail_ir: false,
    }));
    let src = SourceInput::new(&db_parse_fail, "a.c".to_owned(), b"int x;".to_vec());
    let hdr = HeaderInput::new(&db_parse_fail, "a.h".to_owned(), b"#define A 1\n".to_vec());
    let flags = FlagsInput::new(
        &db_parse_fail,
        "c11/0.3".to_owned(),
        "x86_64-unknown-linux-gnu".to_owned(),
        vec![("A".to_owned(), Some("1".to_owned()))],
        vec!["inc".to_owned()],
        vec!["forced.h".to_owned()],
        2,
        true,
        vec!["address".to_owned()],
        "clang-18".to_owned(),
    );
    let ws = WorkspaceInput::new(&db_parse_fail, vec![src], vec![hdr], flags);
    let d1 = source_digest(&db_parse_fail, src);
    let k1 = unit_cache_key(&db_parse_fail, src, ws, [7u8; 32]);
    let k2 = unit_cache_key(&db_parse_fail, src, ws, [8u8; 32]);
    assert_ne!(d1, [0u8; 32]);
    assert_eq!(k1.len(), 64);
    assert_ne!(k1, k2);

    let ir_err = compile_unit_ir(&db_parse_fail, src, ws);
    assert!(ir_err.value.is_none());
    assert_eq!(ir_err.diagnostics[0].code, "E-C-PREPROC");

    let db_ir_fail = CompilationDb::new(Arc::new(FailingHooks {
        fail_parse: false,
        fail_ir: true,
    }));
    let src2 = SourceInput::new(&db_ir_fail, "a.c".to_owned(), b"int x;".to_vec());
    let flags2 = FlagsInput::new(
        &db_ir_fail,
        "c11/0.3".to_owned(),
        "x86_64-unknown-linux-gnu".to_owned(),
        vec![],
        vec![],
        vec![],
        0,
        false,
        vec![],
        "clang-18".to_owned(),
    );
    let ws2 = WorkspaceInput::new(&db_ir_fail, vec![src2], vec![], flags2);
    let obj_err = emit_object(&db_ir_fail, src2, ws2);
    assert!(obj_err.value.is_none());
    assert_eq!(obj_err.diagnostics[0].code, "E-C-TYPE");
}

#[test]
fn test_v2_w8_8d_cov_04_ssa_module_unverified_accessors_and_visibility() {
    let mut m = SsaModule::<utiny_ir::ssa::Unverified>::new("cov_mod", "x86_64-unknown-linux-gnu");
    assert_eq!(m.data().module_id, "cov_mod");
    let arr_ty = m.types_mut().intern(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 4,
    });
    assert!(m.types().get(arr_ty).is_some());
    let gid = utiny_ir::ssa::GlobalId(m.globals_mut().alloc(GlobalData {
        name: "g".to_owned(),
        ty: arr_ty,
        linkage: Linkage::External,
        is_const: true,
        align: 1,
        section: None,
        init: GlobalInit::ZeroInit,
        span: None,
    }));
    assert_eq!(m.data().global(gid).map(|g| g.name.as_str()), Some("g"));
    m.set_symbol_visibility(SymbolRef::Global(gid), SymbolVisibility::Hidden);
    assert_eq!(
        m.symbol_visibility(SymbolRef::Global(gid)),
        SymbolVisibility::Hidden
    );
    m.set_symbol_visibility(SymbolRef::Global(gid), SymbolVisibility::Protected);
    assert_eq!(
        m.symbol_visibility(SymbolRef::Global(gid)),
        SymbolVisibility::Protected
    );
    assert_eq!(m.symbol_visibilities().len(), 1);
    m.set_symbol_visibility(SymbolRef::Global(gid), SymbolVisibility::Default);
    assert!(m.symbol_visibilities().is_empty());

    m.aliases_mut().push(SymbolAlias {
        name: "g_alias".to_owned(),
        target: SymbolRef::Global(gid),
        linkage: Linkage::External,
        span: None,
    });
    assert_eq!(m.aliases().len(), 1);
    m.set_alias_visibility("g_alias", SymbolVisibility::Hidden);
    assert_eq!(m.alias_visibility("g_alias"), SymbolVisibility::Hidden);
    assert_eq!(m.alias_visibilities().len(), 1);
    m.set_alias_visibility("g_alias", SymbolVisibility::Default);
    assert!(m.alias_visibilities().is_empty());

    m.used_symbols_mut().push(SymbolRef::Global(gid));
    assert_eq!(m.used_symbols(), &[SymbolRef::Global(gid)]);

    // Also cover builder path sanity.
    let mb = SsaModuleBuilder::new("b_mod", "x86_64-unknown-linux-gnu");
    assert_eq!(mb.finish().data().module_id, "b_mod");
}

#[test]
fn test_v2_w8_8d_cov_05_driver_outcomes_session_and_workspace_edges() {
    let ok_rep = CheckOutcome {
        ok: true,
        snapshot_id: Some("snap".to_owned()),
        diagnostics: vec![],
        sources: BTreeMap::new(),
        error_count: 0,
        warning_count: 0,
        suppressed_cascade_count: 0,
        truncation: None,
        reuse: Reuse::default(),
    }
    .into_report();
    assert_eq!(ok_rep.exit_code, 0);

    let err_snap_rep = CheckOutcome {
        ok: false,
        snapshot_id: Some("snap".to_owned()),
        diagnostics: vec![],
        sources: BTreeMap::new(),
        error_count: 1,
        warning_count: 0,
        suppressed_cascade_count: 2,
        truncation: Some(TruncationMeta {
            truncated: true,
            total_count: 5,
            returned_count: 1,
            max_diagnostics: 1,
            truncated_reason: Some("max_diagnostics".to_owned()),
        }),
        reuse: Reuse::default(),
    }
    .into_report();
    assert_eq!(err_snap_rep.exit_code, 1);
    assert_eq!(err_snap_rep.truncated_total, Some(5));
    assert_eq!(err_snap_rep.suppressed_cascade_count, 2);

    let err_nosnap_rep = CheckOutcome {
        ok: false,
        snapshot_id: None,
        diagnostics: vec![],
        sources: BTreeMap::new(),
        error_count: 1,
        warning_count: 0,
        suppressed_cascade_count: 0,
        truncation: None,
        reuse: Reuse::default(),
    }
    .into_report();
    assert_eq!(err_nosnap_rep.exit_code, 2);

    let session = Session::new()
        .with_jobs(2)
        .with_max_diagnostics(32)
        .with_deny_warnings(true);
    assert_eq!(session.jobs(), 2);
    assert_eq!(session.max_diagnostics(), 32);
    assert!(session.deny_warnings());
    assert!(!session.all_explain_ids().is_empty());

    let tmp = TempDir::new("ws");
    let data_file = tmp.write("hello.txt", "abc");
    let store = FsSourceStore;
    assert!(store.exists(&data_file));
    assert_eq!(store.read_bytes(&data_file).expect("read bytes"), b"abc");
    assert!(!store.exists(&tmp.path("nope.txt")));

    let sink = FsArtifactSink;
    let out_file = tmp.path("nested/out.bin");
    sink.write_atomic(&out_file, b"xyz").expect("atomic write");
    assert_eq!(fs::read(&out_file).expect("read out"), b"xyz");
    // Writing beneath a regular file must fail and clean up temp sibling.
    assert!(sink.write_atomic(&data_file.join("child"), b"x").is_err());

    let reg = FrontendRegistry::builtin();
    assert!(discover_root(reg, &tmp.0).is_none());

    let py_dir = TempDir::new("disc-py");
    py_dir.write("pyproject.toml", "[project]\nname = \"demo\"\n");
    py_dir.write("app.py", "def f() -> int:\n    return 1\n");
    assert!(discover_root(reg, &py_dir.0).is_some());

    let go_dir = TempDir::new("disc-go");
    go_dir.write("go.mod", "module example.com/demo\n\ngo 1.22\n");
    go_dir.write("main.go", "package main\nfunc main() {}\n");
    assert!(discover_root(reg, &go_dir.0).is_some());

    let rs_dir = TempDir::new("disc-rs");
    rs_dir.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    rs_dir.write("src/lib.rs", "pub fn f() -> i32 { 1 }\n");
    assert!(discover_root(reg, &rs_dir.0).is_some());

    let cmake_dir = TempDir::new("disc-cmake");
    cmake_dir.write("CMakeLists.txt", "cmake_minimum_required(VERSION 3.16)\n");
    let cmake_err = discover_root(reg, &cmake_dir.0)
        .expect("CMakeLists.txt triggers discovery")
        .expect_err("CMake root without sources fails discovery");
    assert_eq!(cmake_err.code, "E-PROJECT-DISCOVERY");

    // Explicit capture errors.
    assert!(validate_profile("unknown/0.0").is_err());
    assert!(validate_profile_target_pair("c11/0.3", "utiny-vm").is_err());

    let empty = ProjectInput::from_manifest(
        tmp.0.clone(),
        Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec![],
        },
    );
    assert_eq!(
        empty.capture().unwrap_err().code,
        "E-PROJECT-EMPTY-MANIFEST"
    );

    let missing_root = ProjectInput::from_manifest(
        tmp.path("does_not_exist"),
        Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["a.c".to_owned()],
        },
    );
    assert_eq!(missing_root.capture().unwrap_err().code, "E-PROJECT-ROOT");

    let dup_file = ProjectInput::from_manifest(
        tmp.0.clone(),
        Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["hello.txt".to_owned(), "hello.txt".to_owned()],
        },
    );
    assert_eq!(
        dup_file.capture().unwrap_err().code,
        "E-PROJECT-DUPLICATE-FILE"
    );

    let miss_file = ProjectInput::from_manifest(
        tmp.0.clone(),
        Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["missing.c".to_owned()],
        },
    );
    assert_eq!(
        miss_file.capture().unwrap_err().code,
        "E-PROJECT-MISSING-FILE"
    );

    fs::create_dir_all(tmp.path("subdir")).expect("mkdir");
    let dir_file = ProjectInput::from_manifest(
        tmp.0.clone(),
        Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["subdir".to_owned()],
        },
    );
    assert_eq!(
        dir_file.capture().unwrap_err().code,
        "E-PROJECT-NONREGULAR-FILE"
    );

    let hard = tmp.path("hello_hard.txt");
    fs::hard_link(&data_file, &hard).expect("hard link");
    let dup_phys = ProjectInput::from_manifest(
        tmp.0.clone(),
        Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["hello.txt".to_owned(), "hello_hard.txt".to_owned()],
        },
    );
    assert_eq!(
        dup_phys.capture().unwrap_err().code,
        "E-PROJECT-DUPLICATE-PHYSICAL-FILE"
    );

    // Session::graph on missing root returns exit code 2.
    assert_eq!(session.graph(&missing_root).unwrap_err().exit_code, 2);

    // Session::graph on C file with missing header returns Ok graph containing file:a.c without the unresolved header.
    let bad_c = TempDir::new("graph-bad");
    bad_c.write(
        "a.c",
        "#include \"missing_header_cov.h\"\nint f(void){return 0;}\n",
    );
    let bad_in = ProjectInput::from_manifest(
        bad_c.0.clone(),
        Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "native".to_owned(),
            files: vec!["a.c".to_owned()],
        },
    );
    let bad_graph = session
        .graph(&bad_in)
        .expect("C extract_dependencies skips missing headers and returns Ok graph");
    assert!(bad_graph.nodes.iter().any(|n| n.id == "file:a.c"));
    assert!(
        !bad_graph
            .nodes
            .iter()
            .any(|n| n.id == "header:missing_header_cov.h")
    );
    assert!(bad_graph.cycles.is_empty());

    // Workspace capture non-UTF8 diagnostic & codegen flag digest branches.
    let bin_dir = TempDir::new("non-utf8");
    fs::write(bin_dir.path("bad.c"), [0xffu8, 0xfe, 0x00]).expect("write invalid utf8");
    bin_dir.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["bad.c"],"freestanding":true,"unsigned_char":true,"short_wchar":true,"undefs":["FOO"],"codegen_flags":["-mcmodel=kernel"]}"#,
    );
    let nu_in =
        ProjectInput::from_manifest_file(bin_dir.path("project.json")).expect("load manifest");
    let nu_ws = nu_in.capture_workspace().expect("capture non-utf8 ws");
    assert!(
        nu_ws
            .snapshot
            .diagnostics
            .iter()
            .any(|d| d.code == "E-INPUT-UTF8")
    );
}

#[test]
fn test_v2_w8_8d_cov_06_cli_validators_and_error_exit_codes() {
    let bin = utiny_bin();
    let cases: &[&[&str]] = &[
        &["check", "--jobs", "abc", "--manifest", "m.json"],
        &["check", "--jobs", "99", "--manifest", "m.json"],
        &["check", "--cache-max-bytes", "nope", "--manifest", "m.json"],
        &["check", "--cache-max-bytes", "10", "--manifest", "m.json"],
        &["check", "--max-errors", "nope", "--manifest", "m.json"],
        &["check", "--max-errors", "0", "--manifest", "m.json"],
        &["check", "--error-format", "xml", "--manifest", "m.json"],
        &[
            "build",
            "--opt-level",
            "x",
            "--out",
            "o",
            "--manifest",
            "m.json",
        ],
        &[
            "build",
            "--opt-level",
            "9",
            "--out",
            "o",
            "--manifest",
            "m.json",
        ],
        &[
            "build",
            "--safety-checks",
            "maybe",
            "--out",
            "o",
            "--manifest",
            "m.json",
        ],
        &[
            "build",
            "--target",
            "utiny-vm",
            "--out",
            "o",
            "--manifest",
            "m.json",
        ],
        &[
            "build",
            "--target",
            "bogus",
            "--out",
            "o",
            "--manifest",
            "m.json",
        ],
        &[
            "build",
            "--backend",
            "bogus",
            "--out",
            "o",
            "--manifest",
            "m.json",
        ],
        &[
            "build",
            "--emit",
            "utir",
            "--out",
            "o",
            "--manifest",
            "m.json",
        ],
        &[
            "build",
            "--emit",
            "bogus",
            "--out",
            "o",
            "--manifest",
            "m.json",
        ],
        &[
            "build",
            "--sanitize",
            "",
            "--out",
            "o",
            "--manifest",
            "m.json",
        ],
        &[
            "build",
            "--sanitize",
            "address,",
            "--out",
            "o",
            "--manifest",
            "m.json",
        ],
        &["graph", "--format", "yaml", "--manifest", "m.json"],
        &["check"],
    ];
    for args in cases {
        let out = Command::new(bin).args(*args).output().expect("spawn utiny");
        assert!(
            !out.status.success(),
            "expected failure for args {args:?}, stdout={}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    // Check with nonexistent manifest returns exit code 2.
    let tmp = TempDir::new("cli-err");
    let bad_chk = Command::new(bin)
        .args(["check", "--manifest", tmp.path("no.json").to_str().unwrap()])
        .output()
        .expect("spawn utiny check");
    assert_eq!(bad_chk.status.code(), Some(2));

    // Check with valid project via --root and abi-header unwritable path.
    tmp.write("a.c", "int main(void) { return 0; }\n");
    tmp.write(
        "project.json",
        r#"{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"native","target_triple":"x86_64-unknown-linux-gnu","entry_module":"m","modules":[{"id":"m","language_profile":"c11/0.3","files":["a.c"]}]}"#,
    );
    let blocker = tmp.write("blocker", "x");
    let bad_hdr = Command::new(bin)
        .args([
            "abi",
            "header",
            "--manifest",
            tmp.path("project.json").to_str().unwrap(),
            "--out",
            blocker.join("utiny_abi.h").to_str().unwrap(),
        ])
        .output()
        .expect("spawn utiny abi header");
    assert_eq!(bad_hdr.status.code(), Some(1));

    let bad_dump = Command::new(bin)
        .args([
            "abi",
            "dump",
            "--manifest",
            tmp.path("project.json").to_str().unwrap(),
            "--out",
            blocker.join("utiny_abi.json").to_str().unwrap(),
        ])
        .output()
        .expect("spawn utiny abi dump");
    assert_eq!(bad_dump.status.code(), Some(1));

    let bad_root = Command::new(bin)
        .args(["check", "--root", tmp.path("missing_dir").to_str().unwrap()])
        .output()
        .expect("spawn utiny check --root");
    assert!(!bad_root.status.success());

    let bad_cc = Command::new(bin)
        .args([
            "check",
            "--compile-commands",
            tmp.path("missing_cc.json").to_str().unwrap(),
        ])
        .output()
        .expect("spawn utiny check --compile-commands");
    assert!(!bad_cc.status.success());

    let unknown_exp = Command::new(bin)
        .args(["--explain", "E-DOES-NOT-EXIST"])
        .output()
        .expect("spawn utiny --explain");
    assert_eq!(unknown_exp.status.code(), Some(1));
}

#[test]
fn test_v2_w8_8d_cov_07_preproc_directives_and_global_init_edges() {
    let sess = Session::new();
    let tmp = TempDir::new("c-edges");

    // Preprocessor directive edge diagnostics (#123, #ifdef 123, #elif/#else/#endif errors, #line, #warning).
    let bad_pp = r#"#123
#ifdef 999
#endif
#elif 1
#else
#endif
#if 1
#line 42 "virtual.c"
#warning "cov warning"
int ok_v = __LINE__;
#else
int skipped = 1;
#else
int dup_else = 2;
#elifdef FOO
#endif
#if 0
#if 1
int nested_dead = 0;
#endif
#elifdef BAR
#elifndef BAZ
int taken = 1;
#endif
"#;
    tmp.write("bad_pp.c", bad_pp);
    tmp.write(
        "pp.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["bad_pp.c"],"include_dirs":[],"defines":{},"stdlib":false}"#,
    );
    let pp_inp = ProjectInput::from_manifest_file(tmp.path("pp.json")).expect("load pp.json");
    let pp_chk = sess.check(&pp_inp);
    assert!(!pp_chk.ok);
    assert!(
        pp_chk.diagnostics.iter().any(|d| d.code == "E-C-PREPROC"),
        "expected E-C-PREPROC: {:?}",
        pp_chk.diagnostics
    );

    // Global initializers exercising struct padding, flexible array members, sparse arrays, unions, and strings.
    let ginit_c = r#"
struct Padded {
    char tag;
    int value;
    char tail;
};

struct FlexRec {
    int count;
    int data[];
};

union ValU {
    int i;
    char bytes[8];
};

struct Padded g_arr[3] = {
    [0] = { .tag = 'A', .value = 10 },
    [2] = { .tag = 'C', .value = 30, .tail = 'Z' },
};
struct Padded g_pad_str = { .tag = 'B', .value = 20 };
struct FlexRec g_flex = { 3, { 11, 22, 33 } };
union ValU g_union = { .bytes = "hi" };
char g_exact[4] = "abcd";
char g_padded[8] = "xy";
int *g_ptr_off = &g_flex.data[1];

int main(void) {
    return g_arr[0].value + g_arr[2].value + *g_ptr_off + g_exact[0] + g_padded[1] + g_union.bytes[0];
}
"#;
    tmp.write("ginit.c", ginit_c);
    tmp.write(
        "ginit.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["ginit.c"],"include_dirs":[],"defines":{},"stdlib":false}"#,
    );
    let g_inp = ProjectInput::from_manifest_file(tmp.path("ginit.json")).expect("load ginit.json");
    let g_out = sess.build(&g_inp).expect("ginit build should succeed");
    assert_eq!(g_out.artifact_format, "utiny.ir.v3");
}

#[test]
fn test_v2_w8_8d_cov_08_python_ssa_lower_and_type_checking() {
    let sess = Session::new();
    let tmp = TempDir::new("py-cov");
    tmp.write(
        "helper.py",
        r#"def add_one(x: int) -> int:
    """Increment integer by one."""
    return x + 1
"#,
    );
    tmp.write(
        "app.py",
        r#"from __future__ import annotations
import math
import typing
from typing import TYPE_CHECKING
from helper import add_one

if TYPE_CHECKING:
    from typing import Any

if typing.TYPE_CHECKING:
    pass

def compute(a: int, b: float) -> float:
    """Exercise scalar inference branches."""
    ...
    pass
    x: int = min(abs(-a), max(a, 2))
    y: int = pow(x, 2)
    z: float = pow(x, -1)
    c: int = math.floor(b) + math.ceil(b)
    d: float = math.sqrt(float(y + c)) + math.fabs(-b) + math.sin(0.0) + math.cos(0.0)
    chosen: float = d if bool(x) else z
    return chosen + float(int(add_one(x)))

def main() -> int:
    return int(compute(3, 1.5))
"#,
    );
    tmp.write(
        "project.json",
        r#"{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"python","target":"native","target_triple":"x86_64-unknown-linux-gnu","entry_module":"app","modules":[{"id":"app","language_profile":"python","files":["app.py","helper.py"]}]}"#,
    );
    let inp =
        ProjectInput::from_manifest_file(tmp.path("project.json")).expect("load project.json");
    let out_ir = tmp.path("out.ll");
    let req = utiny_driver::artifact_io::NativeBuildRequest {
        emit: utiny_backend_llvm::EmitKind::LlvmIr,
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    };
    let res = sess
        .build_native_artifact(&inp, &out_ir, &req)
        .expect("python LLVM IR build should succeed");
    assert!(!res.identity.snapshot_id.is_empty());
    let ir = fs::read_to_string(&out_ir).expect("read python llvm ir");
    assert!(
        ir.contains("define ") && ir.contains("compute"),
        "expected lowered Python LLVM IR defining compute, got:\n{ir}"
    );
}

#[test]
fn test_v2_w8_8d_cov_09_global_init_error_and_padding_paths() {
    let sess = Session::new();
    let tmp = TempDir::new("ginit-cov2");

    // Valid global initializers exercising reversed subscripts, pointer arithmetic,
    // compound literal member offsets, brace-elided nested structs/arrays, FAMs, and reloc padding.
    let valid_c = r#"
struct Inner {
    char c;
    int x;
};
struct Outer {
    char tag;
    struct Inner inner;
    int *ptr;
    char end;
};
struct Pair {
    char a;
    int b;
};
struct Flex {
    char tag;
    int items[];
};
int g_table[6] = { 1, 2, 3, 4, 5, 6 };
int *g_p_add = g_table + 2;
int *g_p_comm = 3 + g_table;
int *g_p_sub = &g_table[4] - 1;
int *g_p_rev_idx = &2[g_table];
int *g_p_cl = &((struct Inner){ .c = 'k', .x = 99 }).x;
int *g_p_arrow = &((&((struct Inner){ .c = 'm', .x = 77 }))->x);
struct Outer g_outer_elided = { 'A', 'B', 12, &g_table[1], 'Z' };
struct Pair g_pair_arr[3] = {
    { 'x', 1 },
    { 'y', 2 },
};
struct Pair g_flat_pairs[2] = { 'p', 10, 'q', 20 };
struct Flex g_flex_reloc = { 'f', { 5, 6, 7 } };
struct RawPad {
    char a;
    void *p;
    char b;
};
struct RawPad g_raw_arr[2] = {
    [0] = { .a = 1, .p = &g_table[0], .b = 2 },
    [1] = { .a = 3, .p = (void *)((char *)&g_table[0] + 4), .b = 4 },
};
int *g_deref = &*(&g_table[2]);
int *g_int_to_ptr = (int *)0x1000;
struct Outer g_zero_gap[2] = {
    [1] = { .tag = 'T', .inner = { .c = 'i', .x = 42 }, .ptr = &g_table[5], .end = 'E' },
};
union U {
    int i;
    void *p;
    char buf[8];
};
union U g_u_ptr = { .p = &g_table[3] };
union U g_u_str = { .buf = "abc" };
char g_s_wide_pad[10] = { "hi" };
int g_arr_unbraced[2][2] = { 1, 2, 3, 4 };
struct Outer g_nested_ptr_pad[2] = {
    { '1', { '2', 3 }, (int *)((char *)&g_table[0] + 1), '4' },
    { '5', { '6', 7 }, &g_table[2], '8' },
};

int main(void) {
    return *g_p_add + *g_p_comm + *g_p_sub + *g_p_rev_idx + *g_p_cl + *g_p_arrow
        + g_outer_elided.inner.x + g_pair_arr[1].b + g_flat_pairs[0].b
        + g_flex_reloc.items[2] + g_raw_arr[0].b + *g_deref
        + g_zero_gap[1].inner.x + g_arr_unbraced[1][1] + g_nested_ptr_pad[0].inner.x
        + (g_u_ptr.p != 0) + g_u_str.buf[0] + g_s_wide_pad[0] + (g_int_to_ptr != 0);
}
"#;
    tmp.write("valid.c", valid_c);
    tmp.write(
        "valid.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["valid.c"],"include_dirs":[],"defines":{},"stdlib":false}"#,
    );
    let valid_inp = ProjectInput::from_manifest_file(tmp.path("valid.json")).expect("load valid");
    sess.build(&valid_inp)
        .expect("valid global_init should succeed");

    // Invalid global initializers exercising resolve_global_{addr,ptr_offset,field_offset} error paths.
    let bad_cases = [
        ("non_const_idx.c", "int a[4]; int k = 1; int *p = &a[k];\n"),
        ("non_const_off.c", "int a[4]; int k = 1; int *p = a + k;\n"),
        (
            "bad_ptr_arith.c",
            "int a = 1; int b = 2; int *p = (int *)(a + b);\n",
        ),
        (
            "bad_addr_expr.c",
            "int f(void) { return 1; } int *p = &(f());\n",
        ),
        (
            "bad_ptr_init.c",
            "int g = 1; int *p = &(*((int *)(g * 2)));\n",
        ),
        (
            "bad_sub_overflow.c",
            "int a[4]; int *p = &a[9223372036854775807LL];\n",
        ),
        (
            "bad_neg_overflow.c",
            "int a[4]; int *p = a - (-9223372036854775807LL - 1LL);\n",
        ),
        (
            "bad_mul_overflow.c",
            "int a[4]; int *p = a + 4611686018427387904LL;\n",
        ),
    ];
    for (name, src) in bad_cases {
        tmp.write(name, src);
        let manifest_name = format!("{name}.json");
        tmp.write(
            &manifest_name,
            &format!(
                r#"{{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["{name}"],"include_dirs":[],"defines":{{}},"stdlib":false}}"#
            ),
        );
        let inp = ProjectInput::from_manifest_file(tmp.path(&manifest_name)).expect("load bad");
        assert!(sess.build(&inp).is_err(), "expected failure for {name}");
    }
}

#[test]
fn test_v2_w8_8d_cov_10_local_init_and_stmt_labels_edges() {
    let sess = Session::new();
    let tmp = TempDir::new("local-init-labels");
    let src = r#"
struct Bits {
    unsigned a : 3;
    int b : 5;
    unsigned c : 4;
};
struct Nest {
    int arr[2];
    struct Bits bf;
};
int exercise_local_init(int seed) {
    int ranged[8] = { [1 ... 3] = seed + 1, [5 ... 6] = 9 };
    int nested_flat[2][2] = { 10, 20, 30, 40 };
    struct Bits b1 = { .a = 5, .b = -3, .c = 7 };
    struct Bits b2 = { 2, -1, 4 };
    struct Nest n1 = { 1, 2, 3, -2, 5 };
    char sc[6] = { "abc" };
    unsigned char uc[4] = "xy";
    signed char sgc[4] = "z";
    short sh[4] = { 1, 2 };
    int empty_arr[2] = { 0 };
    int total = ranged[1] + ranged[3] + ranged[6]
        + nested_flat[0][1] + nested_flat[1][0]
        + (int)b1.a + b1.b + (int)b1.c
        + (int)b2.a + b2.b + (int)b2.c
        + n1.arr[1] + (int)n1.bf.a + n1.bf.b + (int)n1.bf.c
        + sc[0] + uc[1] + sgc[0] + sh[0] + empty_arr[0];
    return total;
}

int exercise_labels_and_stmt_expr(int x) {
    void *t1 = &&L_ONE;
    void *t2 = &&L_ONE;
    void *t3 = &&L_TWO;
    int acc = (t1 == t2 && t1 != t3) ? 1 : 0;

    int v = ({
        int tmp_v = x + 3;
    L_INNER:
        tmp_v * 2;
    });
    acc += v;

    switch (x) {
        case 0:
            acc += 10;
            break;
        default: {
            int d = ({
                acc += 20;
            L_DEF_TAIL:
                acc;
            });
            acc = d;
            goto L_DONE;
        }
    }

    if (x == 99) {
        goto L_INNER;
    }
    for (int i = ({ int k = 0; k; }); i < 2; i++) {
        int local_x = ({ i + 1; });
        acc += local_x;
    }
    goto L_ONE;

L_ONE:
    acc += 5;
    if (x < 0) goto L_TWO;
    goto L_DONE;
L_TWO:
    acc += 7;
L_DONE:
    return acc;
}

int main(void) {
    return exercise_local_init(4) + exercise_labels_and_stmt_expr(1)
        + exercise_labels_and_stmt_expr(0) + exercise_labels_and_stmt_expr(-1);
}
"#;
    tmp.write("local_labels.c", src);
    tmp.write(
        "ll.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["local_labels.c"],"include_dirs":[],"defines":{},"stdlib":false}"#,
    );
    let inp = ProjectInput::from_manifest_file(tmp.path("ll.json")).expect("load ll.json");
    let out = sess.build(&inp).expect("local_labels build should succeed");
    assert_eq!(out.artifact_format, "utiny.ir.v3");
}

#[test]
fn test_v2_w8_8d_cov_11_registry_and_session_graph_errors() {
    let empty = FrontendRegistry::default();
    assert!(empty.profiles().is_empty());
    let dbg_empty = format!("{empty:?}");
    assert!(dbg_empty.contains("FrontendRegistry"));

    let reg = FrontendRegistry::builtin();
    let dbg_builtin = format!("{reg:?}");
    assert!(dbg_builtin.contains("c"));
    let rules = reg.all_explain_rules();
    assert!(!rules.is_empty());

    let tmp = TempDir::new("session-graph");
    // Unresolved Python import produces an explicit py_import node and import edge.
    tmp.write(
        "entry.py",
        "from missing_mod import foo\n\ndef main() -> int:\n    return foo()\n",
    );
    tmp.write(
        "py_err.json",
        r#"{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"python","target":"native","target_triple":"x86_64-unknown-linux-gnu","entry_module":"m","modules":[{"id":"m","language_profile":"python","files":["entry.py"]}]}"#,
    );
    let sess = Session::new();
    let err_input = ProjectInput::from_manifest_file(tmp.path("py_err.json")).expect("load py_err");
    let graph_ok = sess
        .graph(&err_input)
        .expect("unresolved Python import yields external import node");
    assert!(
        graph_ok
            .nodes
            .iter()
            .any(|n| n.id == "py_import:missing_mod" && n.kind == "import")
    );
    assert!(graph_ok.edges.iter().any(|e| {
        e.from == "file:entry.py" && e.to == "py_import:missing_mod" && e.kind == "import"
    }));
    assert!(graph_ok.cycles.is_empty());

    // Circular file imports within a single Python module record bidirectional file edges without a module-level cycle.
    tmp.write(
        "cyc_a.py",
        "from cyc_b import b\n\ndef a() -> int:\n    return b()\n",
    );
    tmp.write(
        "cyc_b.py",
        "from cyc_a import a\n\ndef b() -> int:\n    return a()\n",
    );
    tmp.write(
        "py_cyc.json",
        r#"{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"python","target":"native","target_triple":"x86_64-unknown-linux-gnu","entry_module":"m","modules":[{"id":"m","language_profile":"python","files":["cyc_a.py","cyc_b.py"]}]}"#,
    );
    let cyc_input = ProjectInput::from_manifest_file(tmp.path("py_cyc.json")).expect("load py_cyc");
    let cyc_graph = sess
        .graph(&cyc_input)
        .expect("single-module Python file cycle returns Ok graph");
    assert!(
        cyc_graph
            .edges
            .iter()
            .any(|e| e.from == "file:cyc_a.py" && e.to == "file:cyc_b.py" && e.kind == "import")
    );
    assert!(
        cyc_graph
            .edges
            .iter()
            .any(|e| e.from == "file:cyc_b.py" && e.to == "file:cyc_a.py" && e.kind == "import")
    );
    assert!(cyc_graph.cycles.is_empty());

    // Go package import cycle hits Session::graph E-DEP-CYCLE diagnostic enrichment path.
    let go_cyc = TempDir::new("go-graph-cyc");
    go_cyc.write("go.mod", "module example.com/w8cyc\n");
    go_cyc.write(
        "a/a.go",
        "package a\nimport \"example.com/w8cyc/b\"\nfunc A() int { return b.B() }\n",
    );
    go_cyc.write(
        "b/b.go",
        "package b\nimport \"example.com/w8cyc/a\"\nfunc B() int { return a.A() }\n",
    );
    go_cyc.write(
        "main.go",
        "package main\nimport \"example.com/w8cyc/a\"\nfunc main() { _ = a.A() }\n",
    );
    let go_cyc_inp = ProjectInput::from_go_mod_root(go_cyc.0.clone()).expect("go cyc root");
    let go_cyc_err = sess.graph(&go_cyc_inp).expect_err("expected E-DEP-CYCLE");
    assert_eq!(go_cyc_err.exit_code, 1);
    assert!(
        go_cyc_err
            .diagnostics
            .iter()
            .any(|d| d.code == "E-DEP-CYCLE"),
        "expected E-DEP-CYCLE: {:?}",
        go_cyc_err.diagnostics
    );

    // Go external import yields an import node and formats cleanly via to_text() / to_dot().
    let go_ext = TempDir::new("go-graph-ext");
    go_ext.write("go.mod", "module example.com/w8ext\n");
    go_ext.write(
        "main.go",
        "package main\nimport \"example.com/w8ext/missing\"\nfunc main() {}\n",
    );
    let go_ext_inp = ProjectInput::from_go_mod_root(go_ext.0.clone()).expect("go ext root");
    let g_ext = sess.graph(&go_ext_inp).expect("graph with external import");
    assert!(g_ext.to_text().contains("example.com/w8ext/missing"));
    assert!(g_ext.to_dot().contains("digraph utiny_dependencies"));
}
