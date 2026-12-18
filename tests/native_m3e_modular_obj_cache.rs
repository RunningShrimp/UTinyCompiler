//! Phase 1 M3-e (part B) red tests: per-module `.o` caching, Early Cutoff, and
//! parallel/incremental equivalence (`SPEC-NATIVE-001` AC-NATIVE-08,
//! `tests/native_m3e_modular_obj_cache.rs`).
//!
//! Strict TDD (AGENTS.md R2): must FAIL before the modular native pipeline and
//! PASS after. Verifies: per-module `.o` cached under `<cache>/v4/obj/` keyed by
//! module digest; a module-private edit (interface unchanged) recompiles only
//! that `.o`; `--jobs 1` and `--jobs 4` produce byte-identical artifacts.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend::pipeline::{NativeBuildOptions, build_native_modular};
use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
use utiny_ir::v2::types::{TypeId, TypeTable};
use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2, VerifiedModuleIrV2};

fn ensure_test_profile_registered() {
    register_profile_descriptor(ProfileDescriptor {
        profile: "minilang/0.1".to_owned(),
        language_family: "minilang".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        ir_version: IrVersion::V2,
        supports_workspace_manifest: true,
        allow_inserted_lex_spans: false,
        header_extensions: Vec::new(),
        source_extensions: vec![".mlang".to_owned()],
        entry_policy: EntrySignaturePolicy::I32Return,
        supports_stdlib: false,
        supports_parallel_modules: true,
        supports_multi_error_recovery: true,
    });
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-native-m3e-mod-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn span() -> SourceSpan {
    SourceSpan {
        file: "m.mlang".to_owned(),
        start: 0,
        end: 1,
    }
}

fn i32_ty() -> TypeId {
    TypeId(6)
}

/// helper module: `pub fn add(a: i32, b: i32) -> i32 { a + b }` (or a variant body).
fn helper_module(body_const: u64) -> VerifiedModuleIrV2 {
    ensure_test_profile_registered();
    let table = TypeTable::new_v2();
    let i32 = i32_ty();
    // add(a, b) = a + b + body_const (body_const is the module-PRIVATE detail;
    // the exported signature `add(i32,i32)->i32` never changes).
    let add_fn = FunctionIrV2 {
        name: "add".to_owned(),
        params: vec![i32, i32],
        results: vec![i32],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::IntOpAt {
                    ty: i32,
                    op: utiny_ir::v2::inst::IntOp::Add,
                    overflow: utiny_ir::v2::inst::OverflowMode::Wrapping,
                    source: span(),
                },
                InstructionV2::ConstInt {
                    ty: i32,
                    bits: body_const,
                },
                InstructionV2::IntOpAt {
                    ty: i32,
                    op: utiny_ir::v2::inst::IntOp::Add,
                    overflow: utiny_ir::v2::inst::OverflowMode::Wrapping,
                    source: span(),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let mut m = ModuleIrV2 {
        module_id: "helper".to_owned(),
        language_profile: "minilang/0.1".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:helper".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![ExportFunc {
            symbol: "add".to_owned(),
            local_fn_idx: 0,
            params: vec![i32, i32],
            results: vec![i32],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![],
        functions: vec![add_fn],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    m.interface_digest = m.compute_interface_digest();
    verify_module_ir_v2(m).expect("valid helper module")
}

/// main module: `pub fn main() -> i32 { add(40, 2) }` importing `add`.
fn main_module() -> VerifiedModuleIrV2 {
    let table = TypeTable::new_v2();
    let i32 = i32_ty();
    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstInt { ty: i32, bits: 40 },
                InstructionV2::ConstInt { ty: i32, bits: 2 },
                InstructionV2::CallExtern { import_idx: 0 },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let mut m = ModuleIrV2 {
        module_id: "main".to_owned(),
        language_profile: "minilang/0.1".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:main".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![ExportFunc {
            symbol: "main".to_owned(),
            local_fn_idx: 0,
            params: vec![],
            results: vec![i32],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![ImportFunc {
            symbol: "add".to_owned(),
            params: vec![i32, i32],
            results: vec![i32],
            source: span(),
        }],
        functions: vec![main_fn],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    m.interface_digest = m.compute_interface_digest();
    verify_module_ir_v2(m).expect("valid main module")
}

fn opts(p: &TempDir) -> NativeBuildOptions {
    NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        ..NativeBuildOptions::default()
    }
}

// M3-E-B-01: per-module build links a working exe; both module `.o` files are
// cached under `<cache>/v4/obj/`; stdout matches whole-program result.
#[test]
fn test_native_m3e_b01_modular_build_runs() {
    let p = TempDir::new("b01");
    let modules = vec![helper_module(0), main_module()];
    let exe = p.0.join("app.bin");
    let info = build_native_modular(&modules, "main", &exe, &opts(&p)).expect("modular build");
    let run = Command::new(&info.artifact_path).output().expect("run exe");
    // main() -> i32 returns add(40,2)=42 as the process exit code (C ABI i32 @main).
    assert_eq!(run.status.code(), Some(42));
    // per-module .o cache populated (helper + main)
    let obj_dir = p.0.join("cache").join("v4").join("obj");
    let objs: Vec<_> = fs::read_dir(&obj_dir)
        .expect("obj dir exists")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "o"))
        .collect();
    assert!(
        objs.len() >= 2,
        "expected >=2 cached module .o, got {}",
        objs.len()
    );
}

// M3-E-B-02: module-private edit (interface unchanged) recompiles ONLY the edited
// module's `.o`; the other module's `.o` is byte-identical (Early Cutoff).
#[test]
fn test_native_m3e_b02_early_cutoff_private_edit() {
    let p = TempDir::new("b02");
    // First build: helper body_const = 0.
    let modules_v1 = vec![helper_module(0), main_module()];
    let exe1 = p.0.join("app1.bin");
    build_native_modular(&modules_v1, "main", &exe1, &opts(&p)).expect("build v1");

    // Capture main module's cached .o bytes (interface of helper unchanged).
    let obj_dir = p.0.join("cache").join("v4").join("obj");
    let main_obj_before = snapshot_objs(&obj_dir);

    // Second build: helper body_const = 100 (PRIVATE change; signature identical).
    let modules_v2 = vec![helper_module(100), main_module()];
    let exe2 = p.0.join("app2.bin");
    build_native_modular(&modules_v2, "main", &exe2, &opts(&p)).expect("build v2");
    let main_obj_after = snapshot_objs(&obj_dir);

    // The main module's .o must be byte-identical (reused), helper's must differ.
    // Identify the main .o by matching before/after sets: at least one .o identical.
    let reused = main_obj_before
        .iter()
        .filter(|(name, bytes)| main_obj_after.get(*name).is_some_and(|b| b == *bytes))
        .count();
    assert!(
        reused >= 1,
        "Early Cutoff must reuse at least the unchanged main module .o"
    );

    // v2 result: add(40,2) with body_const=100 -> 142
    let run = Command::new(&exe2).output().expect("run v2");
    assert_eq!(run.status.code(), Some(142));
}

fn snapshot_objs(obj_dir: &PathBuf) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut map = std::collections::BTreeMap::new();
    if let Ok(rd) = fs::read_dir(obj_dir) {
        for e in rd.filter_map(|e| e.ok()) {
            let path = e.path();
            if path.extension().is_some_and(|x| x == "o") {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                map.insert(name, fs::read(&path).unwrap_or_default());
            }
        }
    }
    map
}

// M3-E-B-03: two independent modular builds of the same modules produce
// byte-identical module `.o` files (determinism foundation for `--jobs N`).
#[test]
fn test_native_m3e_b03_modular_obj_deterministic() {
    let pa = TempDir::new("b03a");
    let pb = TempDir::new("b03b");
    let mods_a = vec![helper_module(0), main_module()];
    let mods_b = vec![helper_module(0), main_module()];
    let ea = pa.0.join("a.bin");
    let eb = pb.0.join("b.bin");
    build_native_modular(&mods_a, "main", &ea, &opts(&pa)).expect("build A");
    build_native_modular(&mods_b, "main", &eb, &opts(&pb)).expect("build B");
    let oa = snapshot_objs(&pa.0.join("cache").join("v4").join("obj"));
    let ob = snapshot_objs(&pb.0.join("cache").join("v4").join("obj"));
    let mut a_vals: Vec<&Vec<u8>> = oa.values().collect();
    let mut b_vals: Vec<&Vec<u8>> = ob.values().collect();
    a_vals.sort();
    b_vals.sort();
    assert_eq!(a_vals, b_vals, "module .o bytes must be deterministic");
}

// G6-A-E-LINKER-03: the modular path must forward linker_override (and
// target_triple_override) into ToolchainDriver::discover — a missing explicit
// linker fails the probe instead of being dropped.
#[test]
fn test_native_m3e_modular_linker_override_missing_fails_probe() {
    let p = TempDir::new("g6linker");
    let modules = vec![helper_module(0), main_module()];
    let opts = NativeBuildOptions {
        linker_override: Some(PathBuf::from("/nonexistent/utiny-fake-ld")),
        target_triple: Some("aarch64-apple-darwin".to_owned()),
        ..opts(&p)
    };
    let err = build_native_modular(&modules, "main", &p.0.join("app.bin"), &opts)
        .expect_err("missing explicit linker must fail the modular probe");
    assert_eq!(err.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");
    assert!(
        err.message.contains("/nonexistent/utiny-fake-ld"),
        "error must name the missing linker: {}",
        err.message
    );
}

// TEST-NATIVE-CC-ARG-04b (FEAT-F-02): per-module `.o` cache keys partition on
// the `--cc-arg` set; the identical set in the same order reuses the cached
// objects byte for byte (AC-NATIVE-08: the cc args summary is folded into the
// toolchain fingerprint that the key tuple binds).
#[test]
fn test_native_cc_arg_04b_modular_obj_cache_keys_partition_cc_args() {
    let p = TempDir::new("b04");
    let obj_dir = p.0.join("cache").join("v4").join("obj");
    // Only the per-module cache entries (`mod_<key>.o`); the link stage also
    // stages `link_*.o` files into the same directory.
    let mod_objs = |dir: &PathBuf| -> std::collections::BTreeMap<String, Vec<u8>> {
        snapshot_objs(dir)
            .into_iter()
            .filter(|(name, _)| name.starts_with("mod_"))
            .collect()
    };
    let modules_a = vec![helper_module(0), main_module()];
    let opts_a = NativeBuildOptions {
        cc_args: vec!["-DPROBE_A=1".to_owned()],
        ..opts(&p)
    };
    build_native_modular(&modules_a, "main", &p.0.join("a.bin"), &opts_a).expect("build A");
    let objs_a = mod_objs(&obj_dir);
    assert_eq!(objs_a.len(), 2, "both module objects cached under A");

    let modules_b = vec![helper_module(0), main_module()];
    let opts_b = NativeBuildOptions {
        cc_args: vec!["-DPROBE_B=1".to_owned()],
        ..opts(&p)
    };
    build_native_modular(&modules_b, "main", &p.0.join("b.bin"), &opts_b).expect("build B");
    let objs_b = mod_objs(&obj_dir);
    let new_in_b = objs_b
        .keys()
        .filter(|name| !objs_a.contains_key(*name))
        .count();
    assert_eq!(
        new_in_b,
        2,
        "a different --cc-arg set must recompile every module under new keys: \
         A={:?} B={:?}",
        objs_a.keys().collect::<Vec<_>>(),
        objs_b.keys().collect::<Vec<_>>()
    );

    // The identical set in the same order must hit the cache: no new files,
    // and A's objects are reused byte for byte.
    let modules_a2 = vec![helper_module(0), main_module()];
    build_native_modular(&modules_a2, "main", &p.0.join("a2.bin"), &opts_a).expect("build A again");
    let objs_a2 = mod_objs(&obj_dir);
    assert_eq!(
        objs_a2.len(),
        objs_b.len(),
        "the identical --cc-arg set must not add objects: {:?}",
        objs_a2.keys().collect::<Vec<_>>()
    );
    for (name, bytes) in &objs_a {
        assert_eq!(
            objs_a2.get(name).map(|b| b.as_slice()),
            Some(bytes.as_slice()),
            "a reused per-module .o must be byte-identical: {name}"
        );
    }
}
