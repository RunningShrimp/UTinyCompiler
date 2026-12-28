//! TEST-SPI-CONTRACT: zero-intrusion `LanguageFrontend` SPI contract suite.
//!
//! Exercises the public SPI boundary using a self-contained `DummyFrontend`
//! test double:
//! - custom registration via `FrontendRegistry::register` & `Session::with_registry`
//! - duplicate profile rejection (`E-SPI-DUPLICATE-PROFILE`)
//! - `explain_rules` lookup via `Session::explain`
//! - `CompilationMode::ModularSsaV3` wave compilation, linking, and native execution
//! - cycle detection (`E-DEP-CYCLE`)
//! - `--jobs 1` vs `--jobs 4` determinism and persistent Early Cutoff caching

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_base::DiagnosticBag;
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_compiler::driver::Session;
use utiny_compiler::source::digest_bytes;
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::utiny_frontends::spi::{
    BridgeAbiSurface, BridgeCompileContext, BridgeCompileOutput, CompilationMode,
    DiagnosticCatalog, FrontendDependencyGraph, FrontendMetadata, FrontendSsaUnitOutput,
    LanguageFrontend, SsaUnitCompileContext, SsaUnitCompiler, UnitCacheInput, UpstreamBridge,
    WorkspaceDiscoverer,
};
use utiny_compiler::{CompiledProgram, ProjectInput};
#[path = "common/native_oracle.rs"]
mod native_oracle;
use utiny_ir::ssa::{CallingConv, Inst, Linkage, SsaModuleBuilder, SsaTypeTable, Term, verify_ssa};

const DUMMY_PROFILE: &str = "dummy-spi/0.1";
const DUMMY_EXPLAIN_CODE: &str = "E-DUMMY-SPI-DEMO";

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-spi-contract-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&full, contents).expect("write file");
        full
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Self-contained third-party-style `LanguageFrontend` test double.
/// Each `.dum` file contains a single directive:
/// - `import <mod_id>` lines declare module dependencies
/// - `return <i64>` sets the constant integer returned by this module's function
struct DummyFrontend;

fn parse_dummy_source(bytes: &[u8]) -> (Vec<String>, i64) {
    let text = std::str::from_utf8(bytes).unwrap_or("");
    let mut deps = Vec::new();
    let mut val = 0_i64;
    for line in text.lines() {
        let line = line.trim();
        if let Some(dep) = line.strip_prefix("import ") {
            deps.push(dep.trim().to_owned());
        } else if let Some(num) = line.strip_prefix("return ") {
            if let Ok(parsed) = num.trim().parse::<i64>() {
                val = parsed;
            }
        }
    }
    deps.sort();
    deps.dedup();
    (deps, val)
}

impl FrontendMetadata for DummyFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: DUMMY_PROFILE.to_owned(),
            language_family: "dummy".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V3,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".dum".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
            supports_parallel_modules: true,
            supports_multi_error_recovery: false,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::ModularSsaV3
    }
}

impl WorkspaceDiscoverer for DummyFrontend {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        let mut module_deps = BTreeMap::new();
        for module in &ws.modules {
            let mut deps = Vec::new();
            for file in &module.files {
                if let Some(captured) = ws.snapshot.files.iter().find(|f| &f.logical_path == file) {
                    let (parsed_deps, _) = parse_dummy_source(&captured.bytes);
                    deps.extend(parsed_deps);
                }
            }
            deps.sort();
            deps.dedup();
            module_deps.insert(module.module_id.clone(), deps);
        }
        Ok(FrontendDependencyGraph {
            module_deps,
            ..Default::default()
        })
    }
}

impl SsaUnitCompiler for DummyFrontend {
    fn prepare_ssa_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        target_triple: &str,
        _sysroot: Option<&str>,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        let mut material = Vec::new();
        material.extend_from_slice(b"utiny.dummy.spi.unit.key.v3\0");
        material.extend_from_slice(module.module_id.as_bytes());
        material.extend_from_slice(target_triple.as_bytes());
        let mut src_buf = Vec::new();
        let mut sorted_files = module.files.clone();
        sorted_files.sort();
        for file in sorted_files {
            if let Some(captured) = ws.snapshot.files.iter().find(|f| f.logical_path == file) {
                src_buf.extend_from_slice(file.as_bytes());
                src_buf.extend_from_slice(captured.digest.as_bytes());
            }
        }
        let source_digest = digest_bytes(&src_buf);
        material.extend_from_slice(source_digest.as_bytes());
        for (dep, iface) in dep_interfaces {
            material.extend_from_slice(dep.as_bytes());
            material.extend_from_slice(iface.as_bytes());
        }
        Ok(UnitCacheInput {
            source_digest,
            cache_key_material: material,
        })
    }

    fn compile_ssa_unit(&self, ctx: &SsaUnitCompileContext<'_>) -> FrontendSsaUnitOutput {
        let mut ret_val = 0_i64;
        for file in &ctx.module.files {
            if let Some(captured) = ctx
                .workspace
                .snapshot
                .files
                .iter()
                .find(|f| &f.logical_path == file)
            {
                let (_, v) = parse_dummy_source(&captured.bytes);
                ret_val = v;
            }
        }
        let fn_name = if ctx.module.module_id == "app" {
            "main".to_owned()
        } else {
            format!("fn_{}", ctx.module.module_id)
        };
        let mut builder = SsaModuleBuilder::new(&ctx.module.module_id, ctx.target_triple);
        let mut func = builder.begin_function(
            &fn_name,
            Linkage::External,
            CallingConv::C,
            Vec::new(),
            SsaTypeTable::I32,
            false,
        );
        let entry = func.new_block("entry");
        func.set_entry(entry);
        let val = func.emit(
            entry,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: ret_val as u128,
            },
        );
        func.terminate(entry, Term::Ret(Some(val)));
        builder.finish_function(func);
        let mut bag = DiagnosticBag::new(ctx.limits);
        let module = match verify_ssa(builder.finish()) {
            Ok(m) => Some(m),
            Err(err_bag) => {
                bag.merge(err_bag);
                None
            }
        };
        let source_digest = digest_bytes(
            ctx.module
                .files
                .iter()
                .filter_map(|file| {
                    ctx.workspace
                        .snapshot
                        .files
                        .iter()
                        .find(|f| &f.logical_path == file)
                        .map(|f| f.digest.as_bytes())
                })
                .collect::<Vec<_>>()
                .concat()
                .as_slice(),
        );
        let interface_digest = digest_bytes(format!("{fn_name}:()->i32").as_bytes());
        FrontendSsaUnitOutput {
            module_id: ctx.module.module_id.clone(),
            source_digest,
            interface_digest,
            included_files: BTreeSet::new(),
            module,
            diagnostics: bag,
        }
    }
}

impl DiagnosticCatalog for DummyFrontend {
    fn explain_rules(&self) -> Vec<ExplainRule> {
        vec![ExplainRule {
            explain_id: DUMMY_EXPLAIN_CODE.to_owned(),
            code: DUMMY_EXPLAIN_CODE.to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Dummy SPI explain rule".to_owned(),
            rule: "Verifies custom frontends can contribute --explain rules".to_owned(),
            applicable_profiles: vec![DUMMY_PROFILE.to_owned()],
            examples: vec![ExplainExample {
                bad: "bad".to_owned(),
                good: "return 42".to_owned(),
                note: None,
            }],
        }]
    }
}

impl LanguageFrontend for DummyFrontend {
    fn as_ssa_unit_compiler(&self) -> Option<&dyn SsaUnitCompiler> {
        Some(self)
    }
}

fn dummy_registry() -> Arc<FrontendRegistry> {
    let mut reg = FrontendRegistry::new();
    reg.register(Arc::new(DummyFrontend))
        .expect("register DummyFrontend");
    Arc::new(reg)
}

#[test]
fn test_spi_dummy_01_registry_explain_and_duplicate_rejection() {
    let mut reg = FrontendRegistry::new();
    reg.register(Arc::new(DummyFrontend))
        .expect("first registration succeeds");
    let dup = reg
        .register(Arc::new(DummyFrontend))
        .expect_err("duplicate profile must be rejected");
    assert_eq!(dup.code, "E-SPI-DUPLICATE-PROFILE");

    let session = Session::new().with_registry(Arc::new(reg));
    let fe = session
        .registry()
        .get(DUMMY_PROFILE)
        .expect("DummyFrontend registered");
    assert_eq!(fe.descriptor().profile, DUMMY_PROFILE);
    assert_eq!(fe.compilation_mode(), CompilationMode::ModularSsaV3);

    let rule = session
        .explain(DUMMY_EXPLAIN_CODE, Some(DUMMY_PROFILE))
        .expect("custom frontend explain rule resolves through Session::explain");
    assert_eq!(rule.code, DUMMY_EXPLAIN_CODE);
}

#[test]
fn test_spi_dummy_02_modular_build_run_cycle_parallel_and_cache() {
    let proj = TempProject::new("dummy-e2e");
    proj.write("leaf/leaf.dum", "return 7\n");
    proj.write("mid/mid.dum", "import leaf\nreturn 11\n");
    proj.write("app/app.dum", "import mid\nreturn 42\n");
    let manifest = proj.write(
        "project.json",
        r#"{
  "language_profile": "dummy-spi/0.1",
  "target": "native",
  "modules": [
    {"id": "leaf", "dir": "leaf", "files": ["leaf/leaf.dum"]},
    {"id": "mid", "dir": "mid", "files": ["mid/mid.dum"]},
    {"id": "app", "dir": "app", "files": ["app/app.dum"]}
  ],
  "stdlib": false
}"#,
    );

    let reg = dummy_registry();
    let input = ProjectInput::from_manifest_file_with_registry(&manifest, &reg)
        .expect("load dummy manifest");

    // 1. Build & execute on native
    let cache_dir = proj.path(".utiny-cache");
    let cold = Session::with_cache_dir(cache_dir.clone())
        .with_registry(reg.clone())
        .with_jobs(1)
        .build(&input)
        .expect("cold dummy build");
    assert_eq!(cold.reuse.modules.misses, 3);
    assert_eq!(cold.reuse.modules.hits, 0);
    let CompiledProgram::V3 { ref module, .. } = cold.program else {
        panic!("expected SSA IR v3");
    };
    let exec = native_oracle::run_verified_ssa_native(module, None, &[])
        .expect("execute dummy program natively");
    assert_eq!(
        exec.values,
        vec![native_oracle::ScalarVal::Int {
            width: native_oracle::IntWidth::I32,
            signed: true,
            bits: 42,
        }]
    );

    // 2. Warm cache hit & --jobs 4 snapshot parity
    let warm = Session::with_cache_dir(cache_dir.clone())
        .with_registry(reg.clone())
        .with_jobs(4)
        .build(&input)
        .expect("warm dummy build");
    assert_eq!(warm.reuse.modules.hits, 3);
    assert_eq!(warm.reuse.modules.misses, 0);
    assert_eq!(cold.snapshot_id, warm.snapshot_id);

    // 3. Cycle detection through SPI dependency graph
    proj.write("leaf/leaf.dum", "import app\nreturn 7\n");
    let cyc_input = ProjectInput::from_manifest_file_with_registry(&manifest, &reg)
        .expect("reload cyclic manifest");
    let cyc = Session::new().with_registry(reg).check(&cyc_input);
    assert!(!cyc.ok);
    assert!(
        cyc.diagnostics.iter().any(|d| d.code == "E-DEP-CYCLE"),
        "expected E-DEP-CYCLE, got: {:#?}",
        cyc.diagnostics
    );
}

// TEST-V2-SPI-NO-UNREACHABLE: utiny-frontend-spi must not use `unreachable!()` default methods.
#[test]
fn test_v2_spi_no_unreachable_and_segregated_traits() {
    let spi_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates")
        .join("utiny-frontend-spi")
        .join("src");
    let mut hits = Vec::new();
    for entry in fs::read_dir(&spi_dir).expect("read utiny-frontend-spi/src") {
        let path = entry.expect("dir entry").path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            let text = fs::read_to_string(&path).expect("read spi source");
            for (idx, line) in text.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                if line.contains("unreachable!(") {
                    hits.push(format!("{}:{}: {}", path.display(), idx + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        hits.is_empty(),
        "TEST-V2-SPI-NO-UNREACHABLE: forbidden unreachable!() in SPI:\n  {}",
        hits.join("\n  ")
    );

    struct BridgeOnlyDummy;
    impl FrontendMetadata for BridgeOnlyDummy {
        fn descriptor(&self) -> ProfileDescriptor {
            ProfileDescriptor {
                profile: "bridge-only/0.1".to_owned(),
                language_family: "dummy".to_owned(),
                target: TARGET_NATIVE.to_owned(),
                ir_version: IrVersion::V3,
                supports_workspace_manifest: true,
                allow_inserted_lex_spans: false,
                header_extensions: Vec::new(),
                source_extensions: vec![".dum".to_owned()],
                entry_policy: EntrySignaturePolicy::I32Return,
                supports_stdlib: false,
                supports_parallel_modules: false,
                supports_multi_error_recovery: false,
            }
        }
        fn compilation_mode(&self) -> CompilationMode {
            CompilationMode::NativeBridge
        }
    }
    impl WorkspaceDiscoverer for BridgeOnlyDummy {
        fn extract_dependencies(
            &self,
            _ws: &WorkspaceSnapshot,
        ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
            Ok(FrontendDependencyGraph::default())
        }
    }
    impl UpstreamBridge for BridgeOnlyDummy {
        fn compile_bridge(&self, ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
            BridgeCompileOutput {
                module_id: ctx.module.module_id.clone(),
                source_digest: String::new(),
                interface_digest: String::new(),
                ssa_modules: Vec::new(),
                artifacts: Vec::new(),
                abi_surface: BridgeAbiSurface::default(),
                extra_link_libs: Vec::new(),
                extra_link_args: Vec::new(),
                diagnostics: DiagnosticBag::new(ctx.limits),
            }
        }
    }
    impl DiagnosticCatalog for BridgeOnlyDummy {}
    impl LanguageFrontend for BridgeOnlyDummy {
        fn as_upstream_bridge(&self) -> Option<&dyn UpstreamBridge> {
            Some(self)
        }
    }

    struct MismatchedDummy;
    impl FrontendMetadata for MismatchedDummy {
        fn descriptor(&self) -> ProfileDescriptor {
            ProfileDescriptor {
                profile: "mismatch/0.1".to_owned(),
                language_family: "dummy".to_owned(),
                target: TARGET_NATIVE.to_owned(),
                ir_version: IrVersion::V3,
                supports_workspace_manifest: true,
                allow_inserted_lex_spans: false,
                header_extensions: Vec::new(),
                source_extensions: vec![".dum".to_owned()],
                entry_policy: EntrySignaturePolicy::I32Return,
                supports_stdlib: false,
                supports_parallel_modules: false,
                supports_multi_error_recovery: false,
            }
        }
        fn compilation_mode(&self) -> CompilationMode {
            CompilationMode::ModularSsaV3
        }
    }
    impl WorkspaceDiscoverer for MismatchedDummy {
        fn extract_dependencies(
            &self,
            _ws: &WorkspaceSnapshot,
        ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
            Ok(FrontendDependencyGraph::default())
        }
    }
    impl DiagnosticCatalog for MismatchedDummy {}
    impl LanguageFrontend for MismatchedDummy {}

    assert!(DummyFrontend.as_ssa_unit_compiler().is_some());
    assert!(DummyFrontend.as_upstream_bridge().is_none());
    assert!(BridgeOnlyDummy.as_upstream_bridge().is_some());
    assert!(BridgeOnlyDummy.as_ssa_unit_compiler().is_none());

    let proj = TempProject::new("spi-mismatch");
    proj.write("main.dum", "return 0\n");
    let manifest = proj.write(
        "project.json",
        r#"{"language_profile":"mismatch/0.1","target":"native","files":["main.dum"]}"#,
    );
    let mut reg = FrontendRegistry::new();
    reg.register(Arc::new(MismatchedDummy))
        .expect("register mismatch");
    let reg = Arc::new(reg);
    let input =
        ProjectInput::from_manifest_file_with_registry(&manifest, &reg).expect("load manifest");
    let out = Session::new().with_registry(reg).check(&input);
    assert!(!out.ok);
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E-SPI-MODE"),
        "expected E-SPI-MODE without panic, got: {:#?}",
        out.diagnostics
    );
}

// TEST-V2-LANG-STD-01: Canonical 5 languages honor `with_language_standard` (`--std`).
#[test]
fn test_v2_lang_std_01_canonical_languages_with_std() {
    let proj = TempProject::new("lang-std");

    // 1. Canonical "c" with std="c23" accepts `nullptr` and `constexpr`.
    proj.write(
        "c23.c",
        "int main(void) { constexpr int x = 7; int *p = nullptr; return p == nullptr ? x : 0; }\n",
    );
    let c23_manifest = proj.write(
        "c23.json",
        r#"{"language_profile":"c","target":"native","files":["c23.c"]}"#,
    );
    let c23_input = ProjectInput::from_manifest_file(&c23_manifest)
        .expect("load c23 manifest")
        .with_language_standard(Some("c23".to_owned()));
    let c23_out = Session::new().check(&c23_input);
    assert!(
        c23_out.ok,
        "canonical c + std=c23 failed: {:#?}",
        c23_out.diagnostics
    );

    // 2. Canonical "c" with std="gnu11" accepts `asm volatile`.
    proj.write(
        "gnu11.c",
        "int main(void) { asm volatile(\"nop\"); return 0; }\n",
    );
    let gnu_manifest = proj.write(
        "gnu11.json",
        r#"{"language_profile":"c","target":"native","files":["gnu11.c"]}"#,
    );
    let gnu_input = ProjectInput::from_manifest_file(&gnu_manifest)
        .expect("load gnu11 manifest")
        .with_language_standard(Some("gnu11".to_owned()));
    let gnu_out = Session::new().check(&gnu_input);
    assert!(
        gnu_out.ok,
        "canonical c + std=gnu11 failed: {:#?}",
        gnu_out.diagnostics
    );

    // 3. Canonical "go" with std="go1.27" compiles cleanly and changes snapshot digest vs go1.22.
    proj.write("main.go", "package main\nfunc main() {}\n");
    let go_manifest = proj.write(
        "go.json",
        r#"{"language_profile":"go","target":"native","files":["main.go"]}"#,
    );
    let go22_input = ProjectInput::from_manifest_file(&go_manifest)
        .expect("load go manifest")
        .with_language_standard(Some("go1.22".to_owned()));
    let go27_input = ProjectInput::from_manifest_file(&go_manifest)
        .expect("load go manifest")
        .with_language_standard(Some("go1.27".to_owned()));
    let go22 = Session::new().check(&go22_input);
    let go27 = Session::new().check(&go27_input);
    assert!(go22.ok, "go1.22 failed: {:#?}", go22.diagnostics);
    assert!(go27.ok, "go1.27 failed: {:#?}", go27.diagnostics);
    assert_ne!(
        go22.snapshot_id, go27.snapshot_id,
        "changing --std must alter snapshot_id for cache invalidation"
    );

    // 4. Review fix #1: unknown `--std` and `--std` on unsupported profiles emit E-PROJECT-MANIFEST.
    let bad_c_std = ProjectInput::from_manifest_file(&c23_manifest)
        .expect("load c manifest")
        .with_language_standard(Some("c99".to_owned()));
    let bad_c_out = Session::new().check(&bad_c_std);
    assert!(!bad_c_out.ok, "unknown C --std must fail");
    assert!(
        bad_c_out
            .diagnostics
            .iter()
            .any(|d| d.code == "E-PROJECT-MANIFEST"),
        "expected E-PROJECT-MANIFEST for --std c99: {:#?}",
        bad_c_out.diagnostics
    );

    proj.write("main.py", "print(1)\n");
    let py_manifest = proj.write(
        "py.json",
        r#"{"language_profile":"python","target":"native","files":["main.py"]}"#,
    );
    let bad_py_std = ProjectInput::from_manifest_file(&py_manifest)
        .expect("load py manifest")
        .with_language_standard(Some("3.12".to_owned()));
    let bad_py_out = Session::new().check(&bad_py_std);
    assert!(!bad_py_out.ok, "unsupported python --std must fail");
    assert!(
        bad_py_out
            .diagnostics
            .iter()
            .any(|d| d.code == "E-PROJECT-MANIFEST"),
        "expected E-PROJECT-MANIFEST for python --std: {:#?}",
        bad_py_out.diagnostics
    );

    // 5. Review fix #2: legacy 0.2 manifest rejects `"std"` field and `with_language_standard`
    // does NOT silently flip `stdlib` to `true`.
    let legacy_manifest = proj.write(
        "legacy_go.json",
        r#"{"language_profile":"go1/0.2","target":"native","files":["c23.c"],"std":"c23"}"#,
    );
    let legacy_err = ProjectInput::from_manifest_file(&legacy_manifest)
        .expect_err("legacy 0.2 manifest must reject std field");
    assert_eq!(legacy_err.code, "E-PROJECT-MANIFEST");
    let legacy_clean = proj.write(
        "legacy_clean.json",
        r#"{"language_profile":"go1/0.2","target":"native","files":["c23.c"]}"#,
    );
    let upgraded = ProjectInput::from_manifest_file(&legacy_clean)
        .expect("load clean 0.2 manifest")
        .with_language_standard(Some("c23".to_owned()));
    assert!(
        !upgraded.workspace.expect("workspace created").stdlib,
        "with_language_standard must not silently enable stdlib on legacy 0.2 manifests"
    );

    // 6. Review fix #3: discovery-based v1/v2 manifests propagate `"std"`.
    proj.write("go.mod", "module example.com/stdtest\ngo 1.22\n");
    let disc_manifest = proj.write(
        "disc_go.json",
        r#"{"language_profile":"go","target":"native","discovery":"go_mod","std":"go1.27"}"#,
    );
    let disc_in = ProjectInput::from_manifest_file(&disc_manifest).expect("load disc v1");
    assert_eq!(
        disc_in.workspace.as_ref().and_then(|w| w.std.as_deref()),
        Some("go1.27")
    );
    let disc_v2 = proj.write(
        "disc_go_v2.json",
        r#"{"schema_version":2,"language_profile":"go","target":"native","target_triple":"x86_64-unknown-linux-gnu","discovery":"go_mod","std":"go1.27"}"#,
    );
    let disc_v2_in = ProjectInput::from_manifest_file(&disc_v2).expect("load disc v2");
    assert_eq!(
        disc_v2_in.workspace.as_ref().and_then(|w| w.std.as_deref()),
        Some("go1.27")
    );

    // 7. Review fix #4: load_v1 normalizes alias vs canonical profile in mixed_profiles check.
    let alias_ws = proj.write(
        "alias_c.json",
        r#"{"language_profile":"c","target":"native","modules":[{"id":"m1","language_profile":"c11/0.3","files":["gnu11.c"]}]}"#,
    );
    let alias_in = ProjectInput::from_manifest_file(&alias_ws)
        .expect("c workspace with c11/0.3 module must not be treated as mixed-language");
    assert_eq!(alias_in.workspace.expect("ws").modules.len(), 1);
}

// =========================================================================
// Wave 3 Track 3B.0: NativeBridge SPI, cross-language LTO, and ABI checks.
// =========================================================================

struct TestBridgeFrontend {
    profile: &'static str,
    handler: Arc<
        dyn Fn(
                &utiny_compiler::utiny_frontends::spi::BridgeCompileContext<'_>,
            ) -> utiny_compiler::utiny_frontends::spi::BridgeCompileOutput
            + Send
            + Sync,
    >,
}

impl FrontendMetadata for TestBridgeFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: self.profile.to_owned(),
            language_family: "bridge-test".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V3,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".br".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: false,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::NativeBridge
    }
}

impl WorkspaceDiscoverer for TestBridgeFrontend {
    fn extract_dependencies(
        &self,
        _ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        Ok(FrontendDependencyGraph::default())
    }
}

impl DiagnosticCatalog for TestBridgeFrontend {}

impl utiny_compiler::utiny_frontends::spi::UpstreamBridge for TestBridgeFrontend {
    fn compile_bridge(
        &self,
        ctx: &utiny_compiler::utiny_frontends::spi::BridgeCompileContext<'_>,
    ) -> utiny_compiler::utiny_frontends::spi::BridgeCompileOutput {
        (self.handler)(ctx)
    }
}

impl LanguageFrontend for TestBridgeFrontend {
    fn as_upstream_bridge(
        &self,
    ) -> Option<&dyn utiny_compiler::utiny_frontends::spi::UpstreamBridge> {
        Some(self)
    }
}

fn bridge_ty(key: &str, c_spelling: &str) -> utiny_compiler::utiny_frontends::spi::BridgeAbiType {
    utiny_compiler::utiny_frontends::spi::BridgeAbiType {
        key: key.to_owned(),
        c_spelling: c_spelling.to_owned(),
    }
}

fn bridge_func(
    symbol: &str,
    params: Vec<(&str, &str)>,
    ret: Option<(&str, &str)>,
    is_exported: bool,
    is_hidden: bool,
) -> utiny_compiler::utiny_frontends::spi::BridgeAbiFunc {
    utiny_compiler::utiny_frontends::spi::BridgeAbiFunc {
        symbol: symbol.to_owned(),
        params: params.into_iter().map(|(k, c)| bridge_ty(k, c)).collect(),
        ret: ret.map(|(k, c)| bridge_ty(k, c)),
        is_exported,
        is_hidden,
        is_weak: false,
        source: None,
    }
}

fn host_triple() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        if cfg!(target_os = "macos") {
            "aarch64-apple-darwin"
        } else {
            "aarch64-unknown-linux-gnu"
        }
    } else {
        "x86_64-unknown-linux-gnu"
    }
}

// TEST-V2-BRIDGE-SPI-01: pure NativeBridge (LinkedBinary, Object+Archive, ABI header/dump)
// and mixed C (ModularSsaV3) + NativeBridge (Llvm18Ir) with cross-language --lto.
#[test]
fn test_v2_bridge_spi_01_native_bridge_pure_and_mixed_with_c_ssa() {
    use std::process::Command;
    use utiny_backend_llvm::spi::EmitKind;
    use utiny_backend_llvm::{
        ArchiveMemberInput, CompileObjectOpts, HostToolchain, ProcessToolchainPort,
        ToolchainConfig, build_static_archive,
    };
    use utiny_compiler::driver::artifact_io::NativeBuildRequest;
    use utiny_compiler::utiny_frontends::spi::{
        BridgeAbiSurface, BridgeArtifact, BridgeBuildKind, BridgeCompileOutput,
    };

    let triple = host_triple();
    let proj = TempProject::new("bridge-spi-01");
    proj.write("app.br", "// bridge source\n");
    let pure_manifest = proj.write(
        "pure.json",
        r#"{"language_profile":"bridge-test/0.1","target":"native","modules":[{"id":"app","files":["app.br"]}]}"#,
    );

    // 1a. Pure bridge returning LinkedBinary + ABI header & dump.
    let tc = HostToolchain::discover(
        ToolchainConfig {
            target_triple: Some(triple.to_owned()),
            ..ToolchainConfig::default()
        },
        Arc::new(ProcessToolchainPort),
    )
    .expect("discover host toolchain");
    let main_ir = format!(
        "target triple = \"{triple}\"\n\
         define i32 @bridge_add(i32 %a, i32 %b) {{\n  %r = add i32 %a, %b\n  ret i32 %r\n}}\n\
         define i32 @main() {{\n  %r = call i32 @bridge_add(i32 20, i32 22)\n  ret i32 %r\n}}\n"
    );
    let main_obj = tc
        .compile_ir_to_object(&main_ir, &CompileObjectOpts::default())
        .expect("compile main obj");
    let linked_exe_path = proj.path("prebuilt_bin");
    tc.link_executable(
        &[main_obj],
        &linked_exe_path,
        &utiny_backend_llvm::LinkOpts::default(),
    )
    .expect("link prebuilt exe");
    let linked_bytes = fs::read(&linked_exe_path).expect("read prebuilt exe");

    let mut reg_bin = FrontendRegistry::builtin_copy();
    let linked_bytes_cloned = linked_bytes.clone();
    reg_bin
        .register(Arc::new(TestBridgeFrontend {
            profile: "bridge-test/0.1",
            handler: Arc::new(move |ctx| {
                let artifacts = if ctx.build_kind == BridgeBuildKind::Executable {
                    vec![BridgeArtifact::LinkedBinary {
                        bytes: linked_bytes_cloned.clone(),
                    }]
                } else {
                    Vec::new()
                };
                BridgeCompileOutput {
                    module_id: ctx.module.module_id.clone(),
                    source_digest: "src-bin".to_owned(),
                    interface_digest: "iface-bin".to_owned(),
                    ssa_modules: Vec::new(),
                    artifacts,
                    abi_surface: BridgeAbiSurface {
                        module_id: ctx.module.module_id.clone(),
                        language_profile: "bridge-test/0.1".to_owned(),
                        exports: vec![bridge_func(
                            "bridge_add",
                            vec![("i32", "int32_t"), ("i32", "int32_t")],
                            Some(("i32", "int32_t")),
                            true,
                            false,
                        )],
                        imports: Vec::new(),
                        has_entry_main: true,
                    },
                    extra_link_libs: Vec::new(),
                    extra_link_args: Vec::new(),
                    diagnostics: DiagnosticBag::new(ctx.limits),
                }
            }),
        }))
        .expect("register bridge-test/0.1");
    let reg_bin = Arc::new(reg_bin);
    let pure_in = ProjectInput::from_manifest_file_with_registry(&pure_manifest, &reg_bin)
        .expect("load pure");
    let session_bin = Session::new().with_registry(reg_bin.clone());
    let chk = session_bin.check(&pure_in);
    assert!(chk.ok, "pure bridge check failed: {:#?}", chk.diagnostics);

    let out_bin = proj.path("out_linked_bin");
    let req_bin = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(triple.to_owned()),
        ..NativeBuildRequest::default()
    };
    session_bin
        .build_native_artifact(&pure_in, &out_bin, &req_bin)
        .expect("build LinkedBinary");
    assert_eq!(Command::new(&out_bin).status().unwrap().code(), Some(42));

    let hdr = session_bin
        .abi_header(&pure_in)
        .expect("pure bridge abi_header");
    assert!(
        hdr.contains("int32_t bridge_add(int32_t arg0, int32_t arg1);"),
        "unexpected abi_header:\n{hdr}"
    );
    let manifest_json = session_bin
        .abi_manifest(&pure_in)
        .expect("pure bridge abi_manifest");
    let parsed: serde_json::Value = serde_json::from_str(&manifest_json).expect("valid JSON");
    assert_eq!(parsed["abi"], "utiny.abi.v1");
    assert_eq!(parsed["symbols"][0]["symbol"], "bridge_add");
    assert_eq!(
        parsed["symbols"][0]["layout_digest"].as_str(),
        Some(digest_bytes(b"utiny.abi.v1|i32,i32|i32").as_str()),
        "unexpected layout_digest: {parsed}"
    );

    // 1b. Pure bridge returning ObjectFile + StaticArchive (archive before object!).
    let helper_ir = format!(
        "target triple = \"{triple}\"\n\
         define i32 @arch_val() {{\n  ret i32 42\n}}\n"
    );
    let caller_ir = format!(
        "target triple = \"{triple}\"\n\
         declare i32 @arch_val()\n\
         define i32 @main() {{\n  %r = call i32 @arch_val()\n  ret i32 %r\n}}\n"
    );
    let pic_opts = CompileObjectOpts {
        pic: true,
        ..CompileObjectOpts::default()
    };
    let helper_obj = tc
        .compile_ir_to_object(&helper_ir, &pic_opts)
        .expect("compile helper");
    let caller_obj = tc
        .compile_ir_to_object(&caller_ir, &pic_opts)
        .expect("compile caller");
    let helper_arch = build_static_archive(
        &[ArchiveMemberInput {
            name: "helper.o",
            bytes: &helper_obj,
        }],
        Some(tc.target()),
    )
    .expect("build helper.a");
    let mut reg_oa = FrontendRegistry::builtin_copy();
    reg_oa
        .register(Arc::new(TestBridgeFrontend {
            profile: "bridge-test/0.1",
            handler: Arc::new(move |ctx| BridgeCompileOutput {
                module_id: ctx.module.module_id.clone(),
                source_digest: "src-oa".to_owned(),
                interface_digest: "iface-oa".to_owned(),
                ssa_modules: Vec::new(),
                artifacts: vec![
                    BridgeArtifact::StaticArchive {
                        name: "libhelper.a".to_owned(),
                        bytes: helper_arch.clone(),
                    },
                    BridgeArtifact::ObjectFile {
                        name: "caller.o".to_owned(),
                        bytes: caller_obj.clone(),
                    },
                ],
                abi_surface: BridgeAbiSurface {
                    module_id: ctx.module.module_id.clone(),
                    language_profile: "bridge-test/0.1".to_owned(),
                    exports: Vec::new(),
                    imports: Vec::new(),
                    has_entry_main: true,
                },
                extra_link_libs: Vec::new(),
                extra_link_args: Vec::new(),
                diagnostics: DiagnosticBag::new(ctx.limits),
            }),
        }))
        .expect("register oa bridge");
    let reg_oa = Arc::new(reg_oa);
    let out_oa = proj.path("out_oa_bin");
    let oa_in =
        ProjectInput::from_manifest_file_with_registry(&pure_manifest, &reg_oa).expect("load oa");
    Session::new()
        .with_registry(reg_oa)
        .build_native_artifact(&oa_in, &out_oa, &req_bin)
        .expect("build ObjectFile + StaticArchive");
    assert_eq!(Command::new(&out_oa).status().unwrap().code(), Some(42));

    // 2. Mixed C (ModularSsaV3) + NativeBridge (Llvm18Ir) with cross-language --lto.
    proj.write("c_math.c", "int c_mul(int a, int b) { return a * b; }\n");
    proj.write("driver.br", "// calls c_mul(6, 7)\n");
    let mixed_manifest = proj.write(
        "mixed.json",
        &format!(
            r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c","target":"native","target_triple":"{triple}","stdlib":false,"modules":[{{"id":"cmath","language_profile":"c","files":["c_math.c"]}},{{"id":"drv","language_profile":"bridge-lto/0.1","files":["driver.br"]}}]}}"#
        ),
    );
    let bridge_ir = format!(
        "target triple = \"{triple}\"\n\
         declare i32 @c_mul(i32, i32)\n\
         define i32 @main() {{\n\
         entry:\n\
           %r = call i32 @c_mul(i32 6, i32 7)\n\
           ret i32 %r\n\
         }}\n"
    );
    let mut reg_mix = FrontendRegistry::builtin_copy();
    reg_mix
        .register(Arc::new(TestBridgeFrontend {
            profile: "bridge-lto/0.1",
            handler: Arc::new(move |ctx| BridgeCompileOutput {
                module_id: ctx.module.module_id.clone(),
                source_digest: "src-mix".to_owned(),
                interface_digest: "iface-mix".to_owned(),
                ssa_modules: Vec::new(),
                artifacts: vec![BridgeArtifact::Llvm18Ir {
                    module_id: "driver".to_owned(),
                    ir_text: bridge_ir.clone(),
                }],
                abi_surface: BridgeAbiSurface {
                    module_id: ctx.module.module_id.clone(),
                    language_profile: "bridge-lto/0.1".to_owned(),
                    exports: vec![bridge_func(
                        "main",
                        vec![],
                        Some(("i32", "int32_t")),
                        true,
                        false,
                    )],
                    imports: vec![bridge_func(
                        "c_mul",
                        vec![("i32", "int32_t"), ("i32", "int32_t")],
                        Some(("i32", "int32_t")),
                        false,
                        false,
                    )],
                    has_entry_main: true,
                },
                extra_link_libs: Vec::new(),
                extra_link_args: Vec::new(),
                diagnostics: DiagnosticBag::new(ctx.limits),
            }),
        }))
        .expect("register bridge-lto/0.1");
    let reg_mix = Arc::new(reg_mix);
    let mix_in = ProjectInput::from_manifest_file_with_registry(&mixed_manifest, &reg_mix)
        .expect("load mix");
    let mix_session = Session::new().with_registry(reg_mix);

    let out_ll = proj.path("mixed_lto.ll");
    mix_session
        .build_native_artifact(
            &mix_in,
            &out_ll,
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                opt_level: 2,
                lto: true,
                target_triple: Some(triple.to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect("mixed LTO llvm-ir build");
    let merged_ll = fs::read_to_string(&out_ll).expect("read mixed_lto.ll");
    let main_body = merged_ll
        .split("@main(")
        .nth(1)
        .expect("@main present in merged LTO IR")
        .split('}')
        .next()
        .expect("@main closes");
    assert!(
        !main_body.contains("call i32 @c_mul") && main_body.contains("ret i32 42"),
        "expected cross-language LTO fold to ret i32 42:\n{merged_ll}"
    );

    let out_mix_exe = proj.path("mixed_lto_exe");
    mix_session
        .build_native_artifact(
            &mix_in,
            &out_mix_exe,
            &NativeBuildRequest {
                emit: EmitKind::Executable,
                opt_level: 2,
                lto: true,
                target_triple: Some(triple.to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect("mixed LTO exe build");
    assert_eq!(
        Command::new(&out_mix_exe).status().unwrap().code(),
        Some(42)
    );
}

// TEST-V2-BRIDGE-SPI-02: ABI violations block publication; hidden exports are ignored cleanly.
#[test]
fn test_v2_bridge_spi_02_abi_contract_violations_block_publication() {
    use utiny_backend_llvm::spi::EmitKind;
    use utiny_compiler::driver::artifact_io::NativeBuildRequest;
    use utiny_compiler::utiny_frontends::spi::{
        BridgeAbiSurface, BridgeArtifact, BridgeCompileOutput,
    };

    let triple = host_triple();
    let proj = TempProject::new("bridge-spi-02");
    proj.write("a.br", "a\n");
    proj.write("b.br", "b\n");
    let manifest = proj.write(
        "pure.json",
        r#"{"language_profile":"bridge-abi/0.1","target":"native","modules":[{"id":"m1","files":["a.br"]},{"id":"m2","files":["b.br"]}]}"#,
    );

    let dummy_ir = format!("target triple = \"{triple}\"\ndefine i32 @main() {{ ret i32 0 }}\n");
    let run_case =
        |tag: &str,
         m1_exports: Vec<utiny_compiler::utiny_frontends::spi::BridgeAbiFunc>,
         m2_exports: Vec<utiny_compiler::utiny_frontends::spi::BridgeAbiFunc>| {
            let mut reg = FrontendRegistry::builtin_copy();
            let ir = dummy_ir.clone();
            reg.register(Arc::new(TestBridgeFrontend {
                profile: "bridge-abi/0.1",
                handler: Arc::new(move |ctx| {
                    let exports = if ctx.module.module_id == "m1" {
                        m1_exports.clone()
                    } else {
                        m2_exports.clone()
                    };
                    BridgeCompileOutput {
                        module_id: ctx.module.module_id.clone(),
                        source_digest: "s".to_owned(),
                        interface_digest: "i".to_owned(),
                        ssa_modules: Vec::new(),
                        artifacts: vec![BridgeArtifact::Llvm18Ir {
                            module_id: ctx.module.module_id.clone(),
                            ir_text: ir.clone(),
                        }],
                        abi_surface: BridgeAbiSurface {
                            module_id: ctx.module.module_id.clone(),
                            language_profile: "bridge-abi/0.1".to_owned(),
                            exports,
                            imports: Vec::new(),
                            has_entry_main: false,
                        },
                        extra_link_libs: Vec::new(),
                        extra_link_args: Vec::new(),
                        diagnostics: DiagnosticBag::new(ctx.limits),
                    }
                }),
            }))
            .expect("register bridge-abi");
            let reg = Arc::new(reg);
            let input =
                ProjectInput::from_manifest_file_with_registry(&manifest, &reg).expect("load");
            let out_path = proj.path(&format!("should_not_exist_{tag}.ll"));
            let res = Session::new().with_registry(reg).build_native_artifact(
                &input,
                &out_path,
                &NativeBuildRequest {
                    emit: EmitKind::LlvmIr,
                    target_triple: Some(triple.to_owned()),
                    ..NativeBuildRequest::default()
                },
            );
            (res, out_path)
        };

    // Duplicate public export -> E-ABI-SYMBOL-COLLISION, no artifact published.
    let (res, out) = run_case(
        "collision",
        vec![bridge_func(
            "dup_sym",
            vec![],
            Some(("i32", "int32_t")),
            true,
            false,
        )],
        vec![bridge_func(
            "dup_sym",
            vec![],
            Some(("i32", "int32_t")),
            true,
            false,
        )],
    );
    let report = res.expect_err("collision must fail");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-SYMBOL-COLLISION"),
        "got: {:#?}",
        report.diagnostics
    );
    assert!(!out.exists(), "collision must not publish artifact");

    // Invalid C symbol -> E-ABI-SYMBOL-INVALID.
    let (res, out) = run_case(
        "invalid",
        vec![bridge_func("bad-sym!", vec![], None, true, false)],
        vec![],
    );
    let report = res.expect_err("invalid symbol must fail");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-SYMBOL-INVALID"),
        "got: {:#?}",
        report.diagnostics
    );
    assert!(!out.exists(), "invalid symbol must not publish artifact");

    // Reserved utiny_ export -> E-ABI-SYMBOL-RESERVED.
    let (res, out) = run_case(
        "reserved",
        vec![bridge_func("utiny_secret", vec![], None, true, false)],
        vec![],
    );
    let report = res.expect_err("reserved symbol must fail");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-SYMBOL-RESERVED"),
        "got: {:#?}",
        report.diagnostics
    );
    assert!(!out.exists(), "reserved symbol must not publish artifact");

    // Hidden exports with duplicate / invalid / reserved names are ignored cleanly.
    let (res, out) = run_case(
        "hidden_ok",
        vec![
            bridge_func("bad-hidden!", vec![], None, true, true),
            bridge_func("utiny_internal", vec![], None, true, true),
            bridge_func("shared_hidden", vec![], None, true, true),
        ],
        vec![bridge_func("shared_hidden", vec![], None, true, true)],
    );
    assert!(res.is_ok(), "hidden exports must be ignored cleanly");
    assert!(out.exists());

    // Parameter-count / type mismatch between C SsaModule<Verified> extern decl and BridgeAbiSurface export.
    proj.write(
        "caller.c",
        "extern int bridge_fn(int a, int b);\nint main(void) { return bridge_fn(1, 2); }\n",
    );
    let mix_manifest = proj.write(
        "mix_mismatch.json",
        &format!(
            r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c","target":"native","target_triple":"{triple}","stdlib":false,"modules":[{{"id":"capp","language_profile":"c","files":["caller.c"]}},{{"id":"blib","language_profile":"bridge-sig/0.1","files":["a.br"]}}]}}"#
        ),
    );
    let mut reg = FrontendRegistry::builtin_copy();
    reg.register(Arc::new(TestBridgeFrontend {
        profile: "bridge-sig/0.1",
        handler: Arc::new(|ctx| BridgeCompileOutput {
            module_id: ctx.module.module_id.clone(),
            source_digest: "s".to_owned(),
            interface_digest: "i".to_owned(),
            ssa_modules: Vec::new(),
            artifacts: Vec::new(),
            abi_surface: BridgeAbiSurface {
                module_id: ctx.module.module_id.clone(),
                language_profile: "bridge-sig/0.1".to_owned(),
                exports: vec![bridge_func(
                    "bridge_fn",
                    vec![("i64", "int64_t")],
                    Some(("i32", "int32_t")),
                    true,
                    false,
                )],
                imports: Vec::new(),
                has_entry_main: false,
            },
            extra_link_libs: Vec::new(),
            extra_link_args: Vec::new(),
            diagnostics: DiagnosticBag::new(ctx.limits),
        }),
    }))
    .expect("register bridge-sig");
    let reg = Arc::new(reg);
    let mix_in = ProjectInput::from_manifest_file_with_registry(&mix_manifest, &reg).expect("load");
    let bad_out = proj.path("should_not_exist_mismatch.ll");
    let report = Session::new()
        .with_registry(reg)
        .build_native_artifact(
            &mix_in,
            &bad_out,
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                target_triple: Some(triple.to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("signature mismatch must fail");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-SIGNATURE-MISMATCH"),
        "got: {:#?}",
        report.diagnostics
    );
    assert!(!bad_out.exists(), "signature mismatch must not publish");
}

// TEST-V2-BRIDGE-SPI-03: missing as_upstream_bridge() on NativeBridge frontend reports E-SPI-MODE.
#[test]
fn test_v2_bridge_spi_03_missing_upstream_bridge_reports_e_spi_mode() {
    struct MissingBridgeFrontend;
    impl FrontendMetadata for MissingBridgeFrontend {
        fn descriptor(&self) -> ProfileDescriptor {
            ProfileDescriptor {
                profile: "missing-bridge/0.1".to_owned(),
                language_family: "bridge-test".to_owned(),
                target: TARGET_NATIVE.to_owned(),
                ir_version: IrVersion::V3,
                supports_workspace_manifest: true,
                allow_inserted_lex_spans: false,
                header_extensions: Vec::new(),
                source_extensions: vec![".br".to_owned()],
                entry_policy: EntrySignaturePolicy::I32Return,
                supports_stdlib: false,
                supports_parallel_modules: false,
                supports_multi_error_recovery: false,
            }
        }
        fn compilation_mode(&self) -> CompilationMode {
            CompilationMode::NativeBridge
        }
    }
    impl WorkspaceDiscoverer for MissingBridgeFrontend {
        fn extract_dependencies(
            &self,
            _ws: &WorkspaceSnapshot,
        ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
            Ok(FrontendDependencyGraph::default())
        }
    }
    impl DiagnosticCatalog for MissingBridgeFrontend {}
    impl LanguageFrontend for MissingBridgeFrontend {}

    let proj = TempProject::new("bridge-spi-03");
    proj.write("main.br", "x\n");
    let manifest = proj.write(
        "project.json",
        r#"{"language_profile":"missing-bridge/0.1","target":"native","modules":[{"id":"app","files":["main.br"]}]}"#,
    );
    let mut reg = FrontendRegistry::new();
    reg.register(Arc::new(MissingBridgeFrontend))
        .expect("register missing bridge");
    let reg = Arc::new(reg);
    let input =
        ProjectInput::from_manifest_file_with_registry(&manifest, &reg).expect("load manifest");
    let out = Session::new().with_registry(reg).check(&input);
    assert!(!out.ok);
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E-SPI-MODE"),
        "expected E-SPI-MODE, got: {:#?}",
        out.diagnostics
    );
}

// TEST-V2-BRIDGE-SPI-04: preserves repeatable link args/libs in module order, rejects
// LinkedBinary for --emit obj, and rejects mismatched SSA target triples.
#[test]
fn test_v2_bridge_spi_04_preserves_repeatable_link_args_and_libs() {
    use utiny_backend_llvm::spi::EmitKind;
    use utiny_compiler::driver::artifact_io::NativeBuildRequest;
    use utiny_compiler::utiny_frontends::spi::{
        BridgeAbiSurface, BridgeArtifact, BridgeCompileOutput,
    };
    use utiny_ir::ssa::{CallingConv, Linkage, SsaModuleBuilder, SsaTypeTable, Term, verify_ssa};

    let triple = host_triple();
    let proj = TempProject::new("bridge-spi-04");
    proj.write("m1.br", "m1\n");
    proj.write("m2.br", "m2\n");
    let manifest = proj.write(
        "project.json",
        r#"{"language_profile":"bridge-flags/0.1","target":"native","modules":[{"id":"m1","files":["m1.br"]},{"id":"m2","files":["m2.br"]}]}"#,
    );

    let args_log = proj.path("linker_args.log");
    let fake_linker = proj.write(
        "fake_linker.sh",
        &format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then\n\
               echo \"clang version 18.1.3\"\n\
               exit 0\n\
             fi\n\
             : > '{log}'\n\
             out=\"\"\n\
             prev=\"\"\n\
             for a in \"$@\"; do\n\
               printf '%s\\n' \"$a\" >> '{log}'\n\
               if [ \"$prev\" = \"-o\" ]; then out=\"$a\"; fi\n\
               prev=\"$a\"\n\
             done\n\
             if [ -n \"$out\" ]; then printf 'fake-exe' > \"$out\"; fi\n\
             exit 0\n",
            log = args_log.display()
        ),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&fake_linker).expect("stat").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_linker, perms).expect("chmod");
    }

    let mut reg = FrontendRegistry::builtin_copy();
    reg.register(Arc::new(TestBridgeFrontend {
        profile: "bridge-flags/0.1",
        handler: Arc::new(|ctx| {
            let (extra_link_args, extra_link_libs) = if ctx.module.module_id == "m1" {
                (
                    vec![
                        "-Wl,--whole-archive".to_owned(),
                        "a.a".to_owned(),
                        "-Wl,--no-whole-archive".to_owned(),
                    ],
                    vec!["foo".to_owned(), "bar".to_owned()],
                )
            } else {
                (
                    vec![
                        "-Wl,--whole-archive".to_owned(),
                        "b.a".to_owned(),
                        "-Wl,--no-whole-archive".to_owned(),
                    ],
                    vec!["foo".to_owned()],
                )
            };
            BridgeCompileOutput {
                module_id: ctx.module.module_id.clone(),
                source_digest: "s".to_owned(),
                interface_digest: "i".to_owned(),
                ssa_modules: Vec::new(),
                artifacts: vec![BridgeArtifact::ObjectFile {
                    name: format!("{}.o", ctx.module.module_id),
                    bytes: b"obj".to_vec(),
                }],
                abi_surface: BridgeAbiSurface::default(),
                extra_link_libs,
                extra_link_args,
                diagnostics: DiagnosticBag::new(ctx.limits),
            }
        }),
    }))
    .expect("register bridge-flags");
    let reg = Arc::new(reg);
    let input = ProjectInput::from_manifest_file_with_registry(&manifest, &reg).expect("load");
    let out_bin = proj.path("out_exe");
    Session::new()
        .with_registry(reg)
        .build_native_artifact(
            &input,
            &out_bin,
            &NativeBuildRequest {
                emit: EmitKind::Executable,
                target_triple: Some(triple.to_owned()),
                linker_override: Some(fake_linker),
                ..NativeBuildRequest::default()
            },
        )
        .expect("build with repeatable flags");

    let logged: Vec<String> = fs::read_to_string(&args_log)
        .expect("read args log")
        .lines()
        .map(str::to_owned)
        .collect();
    let expected_extra = [
        "-Wl,--whole-archive",
        "a.a",
        "-Wl,--no-whole-archive",
        "-Wl,--whole-archive",
        "b.a",
        "-Wl,--no-whole-archive",
    ];
    let has_exact_extra = logged.windows(expected_extra.len()).any(|w| {
        w.iter()
            .map(String::as_str)
            .eq(expected_extra.iter().copied())
    });
    assert!(
        has_exact_extra,
        "repeatable extra_link_args were dropped or reordered: {logged:?}"
    );
    let libs: Vec<&str> = logged
        .iter()
        .filter(|a| a.starts_with("-l") && *a != "-lm")
        .map(String::as_str)
        .collect();
    assert_eq!(
        libs,
        vec!["-lfoo", "-lbar", "-lfoo"],
        "repeated extra_link_libs must be preserved verbatim in module order: {logged:?}"
    );

    // LinkedBinary must be rejected for --emit obj.
    let single_manifest = proj.write(
        "single.json",
        r#"{"language_profile":"bridge-bin-obj/0.1","target":"native","modules":[{"id":"m1","files":["m1.br"]}]}"#,
    );
    let mut reg_obj = FrontendRegistry::builtin_copy();
    reg_obj
        .register(Arc::new(TestBridgeFrontend {
            profile: "bridge-bin-obj/0.1",
            handler: Arc::new(|ctx| BridgeCompileOutput {
                module_id: ctx.module.module_id.clone(),
                source_digest: "s".to_owned(),
                interface_digest: "i".to_owned(),
                ssa_modules: Vec::new(),
                artifacts: vec![BridgeArtifact::LinkedBinary {
                    bytes: b"exe".to_vec(),
                }],
                abi_surface: BridgeAbiSurface::default(),
                extra_link_libs: Vec::new(),
                extra_link_args: Vec::new(),
                diagnostics: DiagnosticBag::new(ctx.limits),
            }),
        }))
        .expect("register bridge-bin-obj");
    let reg_obj = Arc::new(reg_obj);
    let single_in =
        ProjectInput::from_manifest_file_with_registry(&single_manifest, &reg_obj).expect("load");
    let bad_obj = proj.path("should_not_exist.o");
    let err = Session::new()
        .with_registry(reg_obj)
        .build_native_artifact(
            &single_in,
            &bad_obj,
            &NativeBuildRequest {
                emit: EmitKind::Object,
                target_triple: Some(triple.to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("LinkedBinary with --emit obj must fail");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code == "E-NATIVE-EMIT-UNSUPPORTED"),
        "got: {:#?}",
        err.diagnostics
    );
    assert!(!bad_obj.exists());

    // Mismatched SSA module target triple must fail with E-ABI-TARGET-UNSUPPORTED.
    let other_triple = if triple == "aarch64-unknown-linux-gnu" {
        "x86_64-unknown-linux-gnu"
    } else {
        "aarch64-unknown-linux-gnu"
    };
    let mut b = SsaModuleBuilder::new("wrong_target_mod", other_triple);
    let mut f = b.begin_function(
        "wrong_fn",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let zero = f.emit(
        entry,
        SsaTypeTable::I32,
        utiny_ir::ssa::Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    f.terminate(entry, Term::Ret(Some(zero)));
    b.finish_function(f);
    let wrong_mod = verify_ssa(b.finish()).expect("verify wrong-target module");
    let wrong_manifest = proj.write(
        "wrong_target.json",
        r#"{"language_profile":"bridge-target/0.1","target":"native","modules":[{"id":"m1","files":["m1.br"]}]}"#,
    );
    let mut reg_tgt = FrontendRegistry::builtin_copy();
    reg_tgt
        .register(Arc::new(TestBridgeFrontend {
            profile: "bridge-target/0.1",
            handler: Arc::new(move |ctx| BridgeCompileOutput {
                module_id: ctx.module.module_id.clone(),
                source_digest: "s".to_owned(),
                interface_digest: "i".to_owned(),
                ssa_modules: vec![wrong_mod.clone()],
                artifacts: Vec::new(),
                abi_surface: BridgeAbiSurface::default(),
                extra_link_libs: Vec::new(),
                extra_link_args: Vec::new(),
                diagnostics: DiagnosticBag::new(ctx.limits),
            }),
        }))
        .expect("register bridge-target");
    let reg_tgt = Arc::new(reg_tgt);
    let wrong_in =
        ProjectInput::from_manifest_file_with_registry(&wrong_manifest, &reg_tgt).expect("load");
    let bad_ll = proj.path("should_not_exist_target.ll");
    let err = Session::new()
        .with_registry(reg_tgt)
        .build_native_artifact(
            &wrong_in,
            &bad_ll,
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                target_triple: Some(triple.to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("mismatched SSA target triple must fail");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-TARGET-UNSUPPORTED"),
        "got: {:#?}",
        err.diagnostics
    );
    assert!(!bad_ll.exists());
}

// TEST-V2-BRIDGE-SPI-05: C SSA SymbolAlias participates in bridge collision and signature checks;
// hidden aliases do not collide.
#[test]
fn test_v2_bridge_spi_05_ssa_symbol_alias_collision_and_signature_check() {
    use utiny_backend_llvm::spi::EmitKind;
    use utiny_compiler::driver::artifact_io::NativeBuildRequest;
    use utiny_compiler::utiny_frontends::spi::{
        BridgeAbiSurface, BridgeArtifact, BridgeCompileOutput,
    };

    let triple = host_triple();
    let proj = TempProject::new("bridge-spi-05");
    proj.write(
        "alias.c",
        "int real_fn(int x) { return x + 1; }\n\
         int pub_alias(int x) __attribute__((alias(\"real_fn\")));\n\
         int hid_alias(int x) __attribute__((visibility(\"hidden\"), alias(\"real_fn\")));\n",
    );
    proj.write("b.br", "// bridge\n");
    let manifest = proj.write(
        "mix.json",
        &format!(
            r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c","target":"native","target_triple":"{triple}","stdlib":false,"modules":[{{"id":"cmod","language_profile":"c","files":["alias.c"]}},{{"id":"bmod","language_profile":"bridge-alias/0.1","files":["b.br"]}}]}}"#
        ),
    );
    let dummy_ir = format!("target triple = \"{triple}\"\ndefine i32 @b_dummy() {{ ret i32 0 }}\n");
    let run_case =
        |tag: &str,
         exports: Vec<utiny_compiler::utiny_frontends::spi::BridgeAbiFunc>,
         imports: Vec<utiny_compiler::utiny_frontends::spi::BridgeAbiFunc>| {
            let mut reg = FrontendRegistry::builtin_copy();
            let ir = dummy_ir.clone();
            reg.register(Arc::new(TestBridgeFrontend {
                profile: "bridge-alias/0.1",
                handler: Arc::new(move |ctx| BridgeCompileOutput {
                    module_id: ctx.module.module_id.clone(),
                    source_digest: "s".to_owned(),
                    interface_digest: "i".to_owned(),
                    ssa_modules: Vec::new(),
                    artifacts: vec![BridgeArtifact::Llvm18Ir {
                        module_id: "bmod".to_owned(),
                        ir_text: ir.clone(),
                    }],
                    abi_surface: BridgeAbiSurface {
                        module_id: ctx.module.module_id.clone(),
                        language_profile: "bridge-alias/0.1".to_owned(),
                        exports: exports.clone(),
                        imports: imports.clone(),
                        has_entry_main: false,
                    },
                    extra_link_libs: Vec::new(),
                    extra_link_args: Vec::new(),
                    diagnostics: DiagnosticBag::new(ctx.limits),
                }),
            }))
            .expect("register bridge-alias");
            let reg = Arc::new(reg);
            let input =
                ProjectInput::from_manifest_file_with_registry(&manifest, &reg).expect("load");
            let out_path = proj.path(&format!("alias_{tag}.ll"));
            let res = Session::new().with_registry(reg).build_native_artifact(
                &input,
                &out_path,
                &NativeBuildRequest {
                    emit: EmitKind::LlvmIr,
                    target_triple: Some(triple.to_owned()),
                    ..NativeBuildRequest::default()
                },
            );
            (res, out_path)
        };

    // a. Strong bridge export colliding with non-hidden SSA alias -> E-ABI-SYMBOL-COLLISION.
    let (res, out) = run_case(
        "collide",
        vec![bridge_func(
            "pub_alias",
            vec![("i32", "int32_t")],
            Some(("i32", "int32_t")),
            true,
            false,
        )],
        vec![],
    );
    let report = res.expect_err("colliding alias must fail");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-SYMBOL-COLLISION"),
        "expected E-ABI-SYMBOL-COLLISION for pub_alias, got: {:#?}",
        report.diagnostics
    );
    assert!(!out.exists());

    // b. Bridge import of SSA alias with mismatched signature -> E-ABI-SIGNATURE-MISMATCH.
    let (res, out) = run_case(
        "sig",
        vec![],
        vec![bridge_func(
            "pub_alias",
            vec![("i64", "int64_t")],
            Some(("i32", "int32_t")),
            false,
            false,
        )],
    );
    let report = res.expect_err("mismatched alias import must fail");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-SIGNATURE-MISMATCH"),
        "expected E-ABI-SIGNATURE-MISMATCH for pub_alias, got: {:#?}",
        report.diagnostics
    );
    assert!(!out.exists());

    // c. Hidden SSA alias must NOT collide with bridge export.
    let (res, out) = run_case(
        "hidden_ok",
        vec![bridge_func(
            "hid_alias",
            vec![("i32", "int32_t")],
            Some(("i32", "int32_t")),
            true,
            false,
        )],
        vec![],
    );
    assert!(
        res.is_ok(),
        "hidden alias must not collide: {:?}",
        res.err().map(|e| e.diagnostics)
    );
    assert!(out.exists());
}

// TEST-V2-BRIDGE-SPI-06: weak SSA definitions may be overridden by strong bridge exports;
// strong collisions fail; E-ABI-SYMBOL-RESERVED carries link stage and primary span.
#[test]
fn test_v2_bridge_spi_06_weak_ssa_definition_overridden_by_strong_bridge_export() {
    use std::process::Command;
    use utiny_backend_llvm::spi::EmitKind;
    use utiny_base::diagnostic::SourceSpan;
    use utiny_compiler::driver::artifact_io::NativeBuildRequest;
    use utiny_compiler::utiny_frontends::spi::{
        BridgeAbiSurface, BridgeArtifact, BridgeCompileOutput,
    };

    let triple = host_triple();
    let proj = TempProject::new("bridge-spi-06");
    proj.write(
        "hooks.c",
        "__attribute__((weak)) int weak_hook(int x) { return x; }\n\
         int strong_fn(int x) { return x + 10; }\n\
         int strong_global = 7;\n\
         int main(void) { return weak_hook(32) + strong_fn(0) - 10 + (strong_global - 7); }\n",
    );
    proj.write("b.br", "// bridge\n");
    let manifest = proj.write(
        "mix.json",
        &format!(
            r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c","target":"native","target_triple":"{triple}","stdlib":false,"modules":[{{"id":"cmod","language_profile":"c","files":["hooks.c"]}},{{"id":"bmod","language_profile":"bridge-weak/0.1","files":["b.br"]}}]}}"#
        ),
    );
    let override_ir = format!(
        "target triple = \"{triple}\"\n\
         define i32 @weak_hook(i32 %x) {{\n  %r = add i32 %x, 10\n  ret i32 %r\n}}\n"
    );

    let make_reg =
        |ir: String, exports: Vec<utiny_compiler::utiny_frontends::spi::BridgeAbiFunc>| {
            let mut reg = FrontendRegistry::builtin_copy();
            reg.register(Arc::new(TestBridgeFrontend {
                profile: "bridge-weak/0.1",
                handler: Arc::new(move |ctx| BridgeCompileOutput {
                    module_id: ctx.module.module_id.clone(),
                    source_digest: "s".to_owned(),
                    interface_digest: "i".to_owned(),
                    ssa_modules: Vec::new(),
                    artifacts: vec![BridgeArtifact::Llvm18Ir {
                        module_id: "bmod".to_owned(),
                        ir_text: ir.clone(),
                    }],
                    abi_surface: BridgeAbiSurface {
                        module_id: ctx.module.module_id.clone(),
                        language_profile: "bridge-weak/0.1".to_owned(),
                        exports: exports.clone(),
                        imports: Vec::new(),
                        has_entry_main: false,
                    },
                    extra_link_libs: Vec::new(),
                    extra_link_args: Vec::new(),
                    diagnostics: DiagnosticBag::new(ctx.limits),
                }),
            }))
            .expect("register bridge-weak");
            Arc::new(reg)
        };

    // a. Strong bridge export overrides weak SSA definition -> check AND build succeed.
    let reg_strong = make_reg(
        override_ir,
        vec![bridge_func(
            "weak_hook",
            vec![("i32", "int32_t")],
            Some(("i32", "int32_t")),
            true,
            false,
        )],
    );
    let input =
        ProjectInput::from_manifest_file_with_registry(&manifest, &reg_strong).expect("load");
    let session = Session::new().with_registry(reg_strong);
    let chk = session.check(&input);
    assert!(
        chk.ok,
        "strong bridge override of weak SSA def must pass check: {:#?}",
        chk.diagnostics
    );
    let out_exe = proj.path("weak_override_exe");
    session
        .build_native_artifact(
            &input,
            &out_exe,
            &NativeBuildRequest {
                emit: EmitKind::Executable,
                target_triple: Some(triple.to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect("strong bridge override of weak SSA def must build");
    assert_eq!(Command::new(&out_exe).status().unwrap().code(), Some(42));

    // b. Weak bridge export (is_weak: true) coexisting with weak SSA def must succeed.
    let mut weak_bridge_fn = bridge_func(
        "weak_hook",
        vec![("i32", "int32_t")],
        Some(("i32", "int32_t")),
        true,
        false,
    );
    weak_bridge_fn.is_weak = true;
    let weak_ir = format!(
        "target triple = \"{triple}\"\n\
         define weak i32 @weak_hook(i32 %x) {{\n  %r = add i32 %x, 5\n  ret i32 %r\n}}\n"
    );
    let reg_weak = make_reg(weak_ir, vec![weak_bridge_fn]);
    let in_weak =
        ProjectInput::from_manifest_file_with_registry(&manifest, &reg_weak).expect("load");
    let weak_session = Session::new().with_registry(reg_weak);
    let chk_weak = weak_session.check(&in_weak);
    assert!(
        chk_weak.ok,
        "weak bridge + weak SSA def must coexist: {:#?}",
        chk_weak.diagnostics
    );
    let out_weak_exe = proj.path("weak_coexist_exe");
    weak_session
        .build_native_artifact(
            &in_weak,
            &out_weak_exe,
            &NativeBuildRequest {
                emit: EmitKind::Executable,
                target_triple: Some(triple.to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect("weak bridge + weak SSA def must build");
    assert!(out_weak_exe.exists());

    // c. Strong bridge vs strong SSA function collision.
    let dummy_ir = format!("target triple = \"{triple}\"\ndefine i32 @ok_fn() {{ ret i32 0 }}\n");
    let reg_fn_col = make_reg(
        dummy_ir.clone(),
        vec![bridge_func(
            "strong_fn",
            vec![("i32", "int32_t")],
            Some(("i32", "int32_t")),
            true,
            false,
        )],
    );
    let in_fn =
        ProjectInput::from_manifest_file_with_registry(&manifest, &reg_fn_col).expect("load");
    let out_fn = proj.path("should_not_exist_fn.ll");
    let err = Session::new()
        .with_registry(reg_fn_col)
        .build_native_artifact(
            &in_fn,
            &out_fn,
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                target_triple: Some(triple.to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("strong fn collision must fail");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-SYMBOL-COLLISION")
    );
    assert!(!out_fn.exists());

    // Strong bridge vs strong SSA global collision.
    let reg_g_col = make_reg(
        dummy_ir.clone(),
        vec![bridge_func("strong_global", vec![], None, true, false)],
    );
    let in_g = ProjectInput::from_manifest_file_with_registry(&manifest, &reg_g_col).expect("load");
    let out_g = proj.path("should_not_exist_g.ll");
    let err = Session::new()
        .with_registry(reg_g_col)
        .build_native_artifact(
            &in_g,
            &out_g,
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                target_triple: Some(triple.to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("strong global collision must fail");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-SYMBOL-COLLISION")
    );
    assert!(!out_g.exists());

    // E-ABI-SYMBOL-RESERVED must report stage == "link" and preserve primary span.
    let mut reserved_fn = bridge_func("utiny_reserved_test", vec![], None, true, false);
    reserved_fn.source = Some(SourceSpan {
        file: "b.br".to_owned(),
        start: 0,
        end: 5,
    });
    let reg_res = make_reg(dummy_ir.clone(), vec![reserved_fn]);
    let in_res = ProjectInput::from_manifest_file_with_registry(&manifest, &reg_res).expect("load");
    let chk_res = Session::new().with_registry(reg_res).check(&in_res);
    let rdiag = chk_res
        .diagnostics
        .iter()
        .find(|d| d.code == "E-ABI-SYMBOL-RESERVED")
        .expect("E-ABI-SYMBOL-RESERVED diagnostic");
    assert_eq!(rdiag.stage, "link", "expected stage=link, got: {rdiag:#?}");
    assert!(
        rdiag.primary.is_some(),
        "expected primary span to be preserved, got: {rdiag:#?}"
    );

    // ABI manifest trims param keys and escapes JSON strings cleanly.
    let pure_manifest = proj.write(
        "manifest_escape.json",
        r#"{"language_profile":"bridge-esc/0.1","target":"native","modules":[{"id":"bmod","files":["b.br"]}]}"#,
    );
    let mut reg_esc = FrontendRegistry::builtin_copy();
    reg_esc
        .register(Arc::new(TestBridgeFrontend {
            profile: "bridge-esc/0.1",
            handler: Arc::new(move |ctx| BridgeCompileOutput {
                module_id: ctx.module.module_id.clone(),
                source_digest: "s".to_owned(),
                interface_digest: "i".to_owned(),
                ssa_modules: Vec::new(),
                artifacts: vec![BridgeArtifact::Llvm18Ir {
                    module_id: "bmod".to_owned(),
                    ir_text: dummy_ir.clone(),
                }],
                abi_surface: BridgeAbiSurface {
                    module_id: ctx.module.module_id.clone(),
                    language_profile: "bridge-esc/0.1".to_owned(),
                    exports: vec![bridge_func(
                        "esc_sym",
                        vec![(" \"i32\" ", "int32_t")],
                        Some((" i64 ", "int64_t")),
                        true,
                        false,
                    )],
                    imports: Vec::new(),
                    has_entry_main: false,
                },
                extra_link_libs: Vec::new(),
                extra_link_args: Vec::new(),
                diagnostics: DiagnosticBag::new(ctx.limits),
            }),
        }))
        .expect("register bridge-esc");
    let reg_esc = Arc::new(reg_esc);
    let esc_in =
        ProjectInput::from_manifest_file_with_registry(&pure_manifest, &reg_esc).expect("load");
    let manifest_json = Session::new()
        .with_registry(reg_esc)
        .abi_manifest(&esc_in)
        .expect("abi manifest");
    let parsed: serde_json::Value = serde_json::from_str(&manifest_json).expect("valid JSON");
    assert_eq!(parsed["symbols"][0]["symbol"], "esc_sym");
    assert_eq!(parsed["symbols"][0]["params"][0], "\"i32\"");
    assert_eq!(parsed["symbols"][0]["results"][0], "i64");
}

// TEST-V2-BRIDGE-SPI-07: schema v2 manifest target_triple is forwarded to check, abi_header,
// abi_manifest, and build_native_artifact (with request.target_triple override).
#[test]
fn test_v2_bridge_spi_07_workspace_target_triple_forwarded_to_check_abi_and_build() {
    use std::sync::Mutex;
    use utiny_backend_llvm::spi::EmitKind;
    use utiny_compiler::driver::artifact_io::NativeBuildRequest;
    use utiny_compiler::utiny_frontends::spi::{
        BridgeAbiSurface, BridgeArtifact, BridgeCompileOutput,
    };

    let proj = TempProject::new("bridge-spi-07");
    proj.write("b.br", "// bridge\n");
    let manifest = proj.write(
        "wasm.json",
        r#"{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"bridge-triple/0.1","target":"native","target_triple":"wasm32-unknown-unknown","stdlib":false,"modules":[{"id":"bmod","language_profile":"bridge-triple/0.1","files":["b.br"]}]}"#,
    );

    let seen_triples = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_cb = Arc::clone(&seen_triples);
    let mut reg = FrontendRegistry::builtin_copy();
    reg.register(Arc::new(TestBridgeFrontend {
        profile: "bridge-triple/0.1",
        handler: Arc::new(move |ctx| {
            seen_cb.lock().unwrap().push(ctx.target_triple.to_owned());
            let is_wasm32 = ctx.target_triple.starts_with("wasm32");
            let (ty_key, c_ty) = if is_wasm32 {
                ("i32", "int32_t")
            } else {
                ("i64", "int64_t")
            };
            let ir_text = format!(
                "target triple = \"{}\"\ndefine {ty_key} @bridge_word({ty_key} %x) {{\n  ret {ty_key} %x\n}}\n",
                ctx.target_triple
            );
            BridgeCompileOutput {
                module_id: ctx.module.module_id.clone(),
                source_digest: "s".to_owned(),
                interface_digest: "i".to_owned(),
                ssa_modules: Vec::new(),
                artifacts: vec![BridgeArtifact::Llvm18Ir {
                    module_id: "bmod".to_owned(),
                    ir_text,
                }],
                abi_surface: BridgeAbiSurface {
                    module_id: ctx.module.module_id.clone(),
                    language_profile: "bridge-triple/0.1".to_owned(),
                    exports: vec![bridge_func(
                        "bridge_word",
                        vec![(ty_key, c_ty)],
                        Some((ty_key, c_ty)),
                        true,
                        false,
                    )],
                    imports: Vec::new(),
                    has_entry_main: false,
                },
                extra_link_libs: Vec::new(),
                extra_link_args: Vec::new(),
                diagnostics: DiagnosticBag::new(ctx.limits),
            }
        }),
    }))
    .expect("register bridge-triple");
    let reg = Arc::new(reg);
    let input = ProjectInput::from_manifest_file_with_registry(&manifest, &reg)
        .expect("load wasm manifest");

    // a. Session::new().check(&input) forwards wasm32-unknown-unknown.
    seen_triples.lock().unwrap().clear();
    let chk = Session::new().with_registry(reg.clone()).check(&input);
    assert!(chk.ok, "check failed: {:#?}", chk.diagnostics);
    assert_eq!(
        *seen_triples.lock().unwrap(),
        vec!["wasm32-unknown-unknown".to_owned()],
        "check must forward workspace target_triple"
    );

    // b. Session::new().abi_header(&input) contains wasm32-unknown-unknown AND int32_t.
    seen_triples.lock().unwrap().clear();
    let hdr = Session::new()
        .with_registry(reg.clone())
        .abi_header(&input)
        .expect("abi_header");
    assert!(
        hdr.contains("wasm32-unknown-unknown") && hdr.contains("int32_t"),
        "expected wasm32-unknown-unknown and int32_t in abi_header:\n{hdr}"
    );

    // c. Session::new().abi_manifest(&input) contains "i32".
    seen_triples.lock().unwrap().clear();
    let abim = Session::new()
        .with_registry(reg.clone())
        .abi_manifest(&input)
        .expect("abi_manifest");
    assert!(
        abim.contains("\"i32\""),
        "expected \"i32\" in abi_manifest:\n{abim}"
    );

    // d. build_native_artifact forwards workspace target_triple when request.target_triple is None,
    // and request.target_triple overrides it when Some.
    seen_triples.lock().unwrap().clear();
    let ll_wasm = proj.path("out_wasm.ll");
    Session::new()
        .with_registry(reg.clone())
        .build_native_artifact(
            &input,
            &ll_wasm,
            &NativeBuildRequest {
                target_triple: None,
                emit: EmitKind::LlvmIr,
                ..NativeBuildRequest::default()
            },
        )
        .expect("build wasm32 llvm-ir");
    assert_eq!(
        *seen_triples.lock().unwrap(),
        vec!["wasm32-unknown-unknown".to_owned()],
        "build_native_artifact with None target_triple must forward workspace target_triple"
    );

    seen_triples.lock().unwrap().clear();
    let ll_x86 = proj.path("out_x86.ll");
    Session::new()
        .with_registry(reg)
        .build_native_artifact(
            &input,
            &ll_x86,
            &NativeBuildRequest {
                target_triple: Some("x86_64-unknown-linux-gnu".to_owned()),
                emit: EmitKind::LlvmIr,
                ..NativeBuildRequest::default()
            },
        )
        .expect("build x86_64 override llvm-ir");
    assert_eq!(
        *seen_triples.lock().unwrap(),
        vec!["x86_64-unknown-linux-gnu".to_owned()],
        "explicit request.target_triple must override workspace target_triple"
    );
}
