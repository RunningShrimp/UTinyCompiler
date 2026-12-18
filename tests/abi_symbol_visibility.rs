//! ADR-018 Phase 3 P3.1n ABI-SYM-04: the dynamic symbol table of the linked
//! shared image must equal the ABI manifest's export set. Every non-export
//! definition is emitted with LLVM `hidden` visibility (a private external on
//! Mach-O, a non-dynamic global on ELF), and module-scope constant tables are
//! `private`, so linking a module object cannot leak internal symbols.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use utiny_backend::abi_manifest::emit_abi_manifest;
use utiny_backend::codegen::emit_module;
use utiny_backend::spi::CodegenOptions;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::module::{ExportFunc, ModuleIrV2, VerifiedModuleIrV2, verify_module_ir_v2};
use utiny_ir::v2::types::{TypeId, TypeTable};
use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2};

fn register_minilang() {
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

fn identity_i32(name: &str) -> FunctionIrV2 {
    FunctionIrV2 {
        name: name.to_owned(),
        params: vec![TypeId(6)],
        results: vec![TypeId(6)],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![InstructionV2::LoadLocal(0)],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    }
}

fn export(symbol: &str, local_fn_idx: usize, is_public: bool, is_hidden: bool) -> ExportFunc {
    ExportFunc {
        symbol: symbol.to_owned(),
        local_fn_idx,
        params: vec![TypeId(6)],
        results: vec![TypeId(6)],
        is_public,
        is_hidden,
        source: None,
    }
}

fn fixture_module() -> VerifiedModuleIrV2 {
    register_minilang();
    let mut m = ModuleIrV2 {
        module_id: "main".to_owned(),
        language_profile: "minilang/0.1".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:main".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: TypeTable::new_v2(),
        exports: vec![
            export("abi_vis_add", 0, true, false),
            export("abi_vis_sub", 1, true, false),
            export("abi_hidden_helper", 2, true, true),
            export("abi_private_export", 3, false, false),
        ],
        imports: Vec::new(),
        functions: vec![
            identity_i32("add"),
            identity_i32("sub"),
            identity_i32("hidden_helper"),
            identity_i32("private_export"),
            identity_i32("internal_helper"),
        ],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    m.interface_digest = m.compute_interface_digest();
    verify_module_ir_v2(m).expect("fixture module must verify")
}

fn emitted() -> String {
    emit_module(&fixture_module(), &CodegenOptions::default())
        .expect("module emission must succeed")
}

fn assert_all(ll: &str, needles: &[&str]) {
    for needle in needles {
        assert!(
            ll.contains(needle),
            "module IR is missing {needle:?}:\n{ll}"
        );
    }
}

#[test]
fn test_abi_sym_04_non_exported_definitions_are_hidden() {
    let ll = emitted();
    assert_all(
        &ll,
        &[
            "define i32 @abi_vis_add(i32 %arg0)",
            "define hidden i32 @abi_vis_add.utiny_internal(i32 %arg0)",
            "define i32 @abi_vis_sub(i32 %arg0)",
            "define hidden i32 @abi_vis_sub.utiny_internal(i32 %arg0)",
            "define hidden i32 @hidden_helper(i32 %arg0)",
            "define hidden i32 @private_export(i32 %arg0)",
            "define hidden i32 @internal_helper(i32 %arg0)",
        ],
    );
    assert!(
        !ll.contains("define hidden i32 @abi_vis_add("),
        "the visible C ABI wrapper must stay default-visible:\n{ll}"
    );
    assert!(
        !ll.contains("@abi_hidden_helper") && !ll.contains("@abi_private_export"),
        "hidden and private exports must not expose a C ABI symbol:\n{ll}"
    );
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("utiny-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(command: &mut Command, what: &str) -> std::process::Output {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("cannot run {what}: {error}"));
    assert!(
        output.status.success(),
        "{what} failed with {}:\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn dynamic_symbols(lib: &Path) -> BTreeSet<String> {
    let mut command = Command::new("nm");
    #[cfg(target_os = "macos")]
    command.args(["-gU", "--defined-only"]);
    #[cfg(not(target_os = "macos"))]
    command.args(["-D", "--defined-only"]);
    command.arg(lib);
    let output = run(&mut command, "nm");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let symbol = line.split_whitespace().last().expect("a symbol token");
            symbol.strip_prefix('_').unwrap_or(symbol).to_owned()
        })
        .collect()
}

#[test]
fn test_abi_sym_04_dynamic_exports_match_the_manifest() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang is not available");
        return;
    }
    let ll = emitted();
    let dir = TempDir::new("abi-sym-04");
    let ll_path = dir.0.join("module.ll");
    std::fs::write(&ll_path, &ll).expect("write IR");
    let obj_path = dir.0.join("module.o");
    run(
        Command::new("clang")
            .args(["-x", "ir", "-c"])
            .arg(&ll_path)
            .arg("-o")
            .arg(&obj_path),
        "clang -c",
    );
    #[cfg(target_os = "macos")]
    let lib_path = dir.0.join("libmodule.dylib");
    #[cfg(not(target_os = "macos"))]
    let lib_path = dir.0.join("libmodule.so");
    run(
        Command::new("clang")
            .args(["-shared", "-o"])
            .arg(&lib_path)
            .arg(&obj_path),
        "clang -shared",
    );

    let manifest = emit_abi_manifest(&[fixture_module()]).expect("manifest emission must succeed");
    let expected: BTreeSet<String> = ["abi_vis_add", "abi_vis_sub"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert!(
        manifest.contains("\"abi_vis_add\"") && manifest.contains("\"abi_vis_sub\""),
        "the manifest must list both visible exports:\n{manifest}"
    );
    assert!(
        !manifest.contains("abi_hidden_helper") && !manifest.contains("abi_private_export"),
        "the manifest must list only visible exports:\n{manifest}"
    );
    let observed = dynamic_symbols(&lib_path);
    assert_eq!(
        observed, expected,
        "dynamic exports must equal the manifest symbol set"
    );
}
