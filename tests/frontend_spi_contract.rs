//! TEST-SPI-CONTRACT: zero-intrusion `LanguageFrontend` SPI contract suite.
//!
//! Exercises the public SPI boundary using a self-contained `DummyFrontend`
//! test double:
//! - custom registration via `FrontendRegistry::register` & `Session::with_registry`
//! - duplicate profile rejection (`E-SPI-DUPLICATE-PROFILE`)
//! - `explain_rules` lookup via `Session::explain`
//! - `CompilationMode::ModularV2` wave compilation, linking, and VM execution
//! - cycle detection (`E-DEP-CYCLE`)
//! - `--jobs 1` vs `--jobs 4` determinism and persistent Early Cutoff caching

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_base::DiagnosticBag;
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_compiler::driver::Session;
use utiny_compiler::source::digest_bytes;
use utiny_compiler::utiny_frontends::facts::AnalysisFacts;
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::utiny_frontends::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendUnitOutput, LanguageFrontend, UnitCacheInput,
    UnitCompileContext,
};
use utiny_compiler::{CompiledProgram, ProjectInput};
#[path = "common/native_oracle.rs"]
mod native_oracle;
use utiny_ir::v2::{
    BlockIrV2, ExportFunc, FunctionIrV2, InstructionV2, IntWidth, ModuleIrV2, TerminatorV2, TypeId,
    TypeTable,
};

const DUMMY_PROFILE: &str = "dummy-spi/0.1";
const DUMMY_EXPLAIN_CODE: &str = "E-DUMMY-SPI-DEMO";
const I32_TY: TypeId = TypeId(6);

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

impl LanguageFrontend for DummyFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: DUMMY_PROFILE.to_owned(),
            language_family: "dummy".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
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
        CompilationMode::ModularV2
    }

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

    fn prepare_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        let mut material = Vec::new();
        material.extend_from_slice(b"utiny.dummy.spi.unit.key.v1\0");
        material.extend_from_slice(module.module_id.as_bytes());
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

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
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
        let export_sym = fn_name.clone();
        let mut module_ir = ModuleIrV2 {
            module_id: ctx.module.module_id.clone(),
            language_profile: DUMMY_PROFILE.to_owned(),
            target: ctx.target.to_owned(),
            snapshot_id: ctx.snapshot_id.to_owned(),
            data_model_version: DATA_MODEL_VERSION.to_owned(),
            type_rules_version: TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
            interface_digest: String::new(),
            local_type_table: TypeTable::new_v2(),
            exports: vec![ExportFunc {
                symbol: export_sym,
                local_fn_idx: 0,
                params: Vec::new(),
                results: vec![I32_TY],
                is_public: true,
                is_hidden: false,
                source: None,
            }],
            imports: Vec::new(),
            functions: vec![FunctionIrV2 {
                name: fn_name,
                params: Vec::new(),
                results: vec![I32_TY],
                entry: 0,
                blocks: vec![BlockIrV2 {
                    instructions: vec![InstructionV2::ConstInt {
                        ty: I32_TY,
                        bits: ret_val as u64,
                    }],
                    terminator: TerminatorV2::Return { count: 1 },
                }],
            }],
            init_functions: Vec::new(),
            itables: Vec::new(),
        };
        module_ir.interface_digest = module_ir.compute_interface_digest();
        FrontendUnitOutput {
            module_id: ctx.module.module_id.clone(),
            source_digest: String::new(),
            interface_digest: module_ir.interface_digest.clone(),
            module_ir: Some(module_ir),
            facts: AnalysisFacts::default(),
            diagnostics: DiagnosticBag::new(ctx.limits),
        }
    }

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
    assert_eq!(fe.compilation_mode(), CompilationMode::ModularV2);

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
    let CompiledProgram::V2(ref verified) = cold.program;
    let exec = native_oracle::run_verified_ir_native(verified, None, &[], true)
        .expect("execute dummy program natively");
    assert_eq!(
        exec.values,
        vec![native_oracle::ScalarVal::Int {
            width: IntWidth::I32,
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
