//! Phase 1 M1 red tests: `CodegenBackend` SPI, `BackendRegistry`, `ToolchainDriver`
//! and `E-NATIVE-*` explain rules (`SPEC-NATIVE-001` AC-NATIVE-01, AC-NATIVE-02).
//!
//! Strict TDD (AGENTS.md R2): this suite must FAIL (compile or assert) before
//! `crates/utiny-backend` is scaffolded, and PASS after M1 implementation.

use std::collections::BTreeMap;
use std::sync::Arc;

use utiny_backend::driver::{ToolchainDriver, ToolchainOptions};
use utiny_backend::registry::BackendRegistry;
use utiny_backend::spi::{CodegenBackend, CodegenOptions, EmitKind};
use utiny_core::diagnostic_explain::ExplainRule;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_core::source::digest_bytes;
use utiny_driver::Session;
use utiny_ir::v2::module::{ExportFunc, ModuleArtifact};
use utiny_ir::v2::{
    BlockIrV2, FunctionIrV2, InstructionV2, ModuleIrV2, ProgramIrV2, TerminatorV2, TypeId,
    TypeTable, VerifiedIrV2, VerifiedModuleIrV2, verify_ir_v2,
};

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

fn const_main_module() -> ModuleIrV2 {
    ensure_test_profile_registered();
    let table = TypeTable::new_v2();
    let i32_ty = TypeId(6);
    ModuleIrV2 {
        module_id: "main".to_owned(),
        language_profile: "minilang/0.1".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![ExportFunc {
            symbol: "main".to_owned(),
            local_fn_idx: 0,
            params: vec![],
            results: vec![i32_ty],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![],
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: vec![],
            results: vec![i32_ty],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 42,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    }
}

fn verified_const_main() -> VerifiedModuleIrV2 {
    let mut m = const_main_module();
    m.interface_digest = m.compute_interface_digest();
    utiny_ir::v2::module::verify_module_ir_v2(m).expect("valid module")
}

fn verified_main_program() -> VerifiedIrV2 {
    let mut m = const_main_module();
    m.interface_digest = m.compute_interface_digest();
    let type_table = m.local_type_table.clone();
    let prog = ProgramIrV2 {
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: type_table.digest(),
        aggregate_layout_digest: type_table.aggregate_layout_digest(),
        type_table,
        functions: m.functions.clone(),
        itables: vec![],
        asm_units: Vec::new(),
        extern_imports: Vec::new(),
        lazy_functions: BTreeMap::new(),
        exports: Default::default(),
    };
    verify_ir_v2(prog, "minilang/0.1").expect("valid program")
}

#[test]
fn test_native_m1_01_backend_registry_contract() {
    let mut registry = BackendRegistry::new();
    assert!(registry.get("llvm-ir").is_err());
    let err = registry
        .get("unknown-backend")
        .expect_err("unknown backend must yield E-NATIVE-BACKEND-UNKNOWN");
    assert_eq!(err.code, "E-NATIVE-BACKEND-UNKNOWN");
    assert_eq!(err.category, "project_config");

    let backend: Arc<dyn CodegenBackend> = Arc::new(utiny_backend::llvm_ir::LlvmIrBackend);
    registry
        .register(backend.clone())
        .expect("first registration succeeds");
    assert!(registry.get("llvm-ir").is_ok());
    let dup_err = registry
        .register(backend)
        .expect_err("duplicate registration must yield E-NATIVE-DUPLICATE-BACKEND");
    assert_eq!(dup_err.code, "E-NATIVE-DUPLICATE-BACKEND");

    let builtin = BackendRegistry::builtin();
    assert!(builtin.get("llvm-ir").is_ok());
    assert!(builtin.backends().contains(&"llvm-ir"));
}

#[test]
fn test_native_m1_02_backend_rejects_unverified_ir() {
    let backend = utiny_backend::llvm_ir::LlvmIrBackend;
    let mut module = const_main_module();
    module.functions[0].entry = 999;
    let artifact = ModuleArtifact::from_verified(&verified_const_main());
    let bytes = artifact.encode().expect("encode artifact");
    let mut tampered: serde_json::Value = serde_json::from_slice(&bytes).expect("parse artifact");
    tampered["module"]["functions"][0]["entry"] = serde_json::json!(999);
    let tampered_bytes = serde_json::to_vec(&tampered).expect("serialize tampered");
    let err = utiny_ir::v2::module::ModuleArtifact::decode_and_verify(&tampered_bytes)
        .expect_err("unverified IR must be rejected before entering backend");
    assert!(
        err.code == "E-IR-BLOCK"
            || err.code == "E-IR-FORMAT"
            || err.code == "E-IR-ENTRY"
            || err.code == "E-MOD-DIGEST",
        "unexpected rejection code: {}",
        err.code
    );

    let verified = verified_const_main();
    let emit_err = backend
        .compile_module_ir(&verified, EmitKind::Executable, &CodegenOptions::default())
        .expect_err("module-only compilation cannot emit final executable in M1");
    assert_eq!(emit_err.code, "E-NATIVE-EMIT-UNSUPPORTED");
}

#[test]
fn test_native_m1_03_toolchain_probe_and_fingerprint() {
    let driver = ToolchainDriver::discover(ToolchainOptions::default())
        .expect("host must have a usable clang toolchain for M1");
    assert!(driver.cc_path().is_absolute());
    assert!(!driver.cc_version().is_empty());
    assert_eq!(driver.fingerprint().len(), 64);
    assert!(
        driver.target_triple().contains("arm64")
            || driver.target_triple().contains("x86_64")
            || driver.target_triple().contains("aarch64")
    );
}

#[test]
fn test_native_m1_04_toolchain_missing_and_failure_mapping() {
    let missing_opts = ToolchainOptions {
        cc_override: Some("/definitely/missing/clang-m1".into()),
        ..ToolchainOptions::default()
    };
    let err = ToolchainDriver::discover(missing_opts)
        .expect_err("missing explicit cc must yield E-NATIVE-TOOLCHAIN-NOT-FOUND");
    assert_eq!(err.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");

    let mut probe = std::env::temp_dir();
    probe.push("utiny-m1-fake-clang.sh");
    std::fs::write(&probe, "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'fake clang 0.1'; exit 0; fi\nif [ \"$1\" = \"-dumpmachine\" ]; then echo 'arm64-apple-macosx27.0.0'; exit 0; fi\nexit 1\n").expect("write fake clang script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&probe).expect("metadata").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&probe, perms).expect("chmod fake clang");
    }

    let bad_opts = ToolchainOptions {
        cc_override: Some(probe.clone()),
        ..ToolchainOptions::default()
    };
    let driver = ToolchainDriver::discover(bad_opts).expect("discovery itself does not invoke cc");
    let verified = verified_const_main();
    let err = driver
        .compile_module_to_object(&verified, EmitKind::LlvmIr)
        .expect_err("a failing cc invocation must yield E-NATIVE-TOOLCHAIN-FAILED");
    let _ = std::fs::remove_file(&probe);
    assert_eq!(err.code, "E-NATIVE-TOOLCHAIN-FAILED");
    assert!(err.message.contains("exit"));
}

#[test]
fn test_native_m1_05_pure_offline_emit_llvm_ir_no_subprocess() {
    let driver = ToolchainDriver::offline_emitter();
    let verified = verified_const_main();
    let ir_text = driver
        .emit_llvm_ir_text(&verified)
        .expect("pure offline .ll emission must succeed without invoking clang");
    assert!(ir_text.contains("define i32 @main()"));
    assert!(ir_text.contains("ret i32 42"));
}

#[test]
fn test_native_m1_06_native_explain_rules_registered() {
    let session = Session::default();
    for code in [
        "E-NATIVE-BACKEND-UNKNOWN",
        "E-NATIVE-DUPLICATE-BACKEND",
        "E-NATIVE-EMIT-UNSUPPORTED",
        "E-NATIVE-TOOLCHAIN-NOT-FOUND",
        "E-NATIVE-TOOLCHAIN-FAILED",
    ] {
        let rule: Option<ExplainRule> = session.explain(code, None);
        assert!(rule.is_some(), "missing --explain rule for {code}");
        let rule = rule.unwrap();
        assert_eq!(rule.code, code);
        assert!(!rule.summary.is_empty());
    }
}

#[test]
fn test_native_m1_07_runtime_cache_key_deterministic() {
    use utiny_backend::runtime::{RuntimeComponent, runtime_cache_key};
    let k1 = runtime_cache_key(
        RuntimeComponent::Core,
        "fp",
        "arm64-apple-macosx27.0.0",
        2,
        true,
    );
    let k2 = runtime_cache_key(
        RuntimeComponent::Core,
        "fp",
        "arm64-apple-macosx27.0.0",
        2,
        true,
    );
    let k3 = runtime_cache_key(
        RuntimeComponent::Go,
        "fp",
        "arm64-apple-macosx27.0.0",
        2,
        true,
    );
    let k4 = runtime_cache_key(
        RuntimeComponent::Core,
        "fp2",
        "arm64-apple-macosx27.0.0",
        2,
        true,
    );
    assert_eq!(k1, k2);
    assert_ne!(k1, k3);
    assert_ne!(k1, k4);
    assert_eq!(k1.len(), 64);
    assert_eq!(RuntimeComponent::None.archive_name(), "libutiny_rt_none.a");
    assert_eq!(RuntimeComponent::Core.archive_name(), "libutiny_rt_core.a");
    assert_eq!(RuntimeComponent::Go.archive_name(), "libutiny_rt_go.a");
    assert_eq!(RuntimeComponent::Poly.archive_name(), "libutiny_rt_poly.a");
}

#[test]
fn test_native_m1_08_native_program_ir_codegen_entry_contract() {
    let backend = utiny_backend::llvm_ir::LlvmIrBackend;
    let program = verified_main_program();
    let out = backend
        .compile_program_ir(&program, EmitKind::LlvmIr, &CodegenOptions::default())
        .expect("program IR must emit .ll text");
    assert!(out.text.contains("target triple"));
    assert!(out.text.contains("define i32 @main()"));
    let digest1 = digest_bytes(out.text.as_bytes());
    let out2 = backend
        .compile_program_ir(&program, EmitKind::LlvmIr, &CodegenOptions::default())
        .expect("repeat emission must be deterministic");
    assert_eq!(digest1, digest_bytes(out2.text.as_bytes()));
}

#[test]
fn test_native_m1_09_backend_descriptor_and_emit_kind_contract() {
    use utiny_backend::spi::{BackendDescriptor, EmitKind};
    let backend = utiny_backend::llvm_ir::LlvmIrBackend;
    let desc: BackendDescriptor = backend.descriptor();
    assert_eq!(desc.backend_id, "llvm-ir");
    assert_eq!(desc.backend_family, "llvm");
    assert!(desc.requires_toolchain);
    assert!(desc.supported_emits.contains(&EmitKind::LlvmIr));
    assert!(desc.supported_emits.contains(&EmitKind::Executable));
    assert!(backend.supports_emit(EmitKind::LlvmIr));
    assert!(backend.supports_emit(EmitKind::Object));
    assert_eq!(EmitKind::LlvmIr.as_str(), "llvm-ir");
    assert_eq!(EmitKind::Object.as_str(), "obj");
    assert_eq!(EmitKind::StaticLib.as_str(), "staticlib");
    assert_eq!(EmitKind::SharedLib.as_str(), "cdylib");
    assert_eq!(EmitKind::Executable.as_str(), "exe");

    let rules = backend.explain_rules();
    assert!(rules.iter().any(|r| r.code == "E-NATIVE-UNSUPPORTED-TYPE"));
    assert!(rules.iter().any(|r| r.code == "E-NATIVE-UNSUPPORTED-INST"));
    assert!(rules.iter().any(|r| r.code == "E-NATIVE-STACK-UNDERFLOW"));
}

#[test]
fn test_native_m1_10_offline_emitter_rejects_toolchain_compile() {
    let driver = ToolchainDriver::offline_emitter();
    assert!(driver.is_offline_only());
    let verified = verified_const_main();
    let err = driver
        .compile_module_to_object(&verified, EmitKind::LlvmIr)
        .expect_err("offline emitter must reject native toolchain compilation");
    assert_eq!(err.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");

    let err2 = driver
        .compile_module_to_object(&verified, EmitKind::SharedLib)
        .expect_err("unsupported emit kind must be rejected");
    assert_eq!(err2.code, "E-NATIVE-EMIT-UNSUPPORTED");
}

#[test]
fn test_native_m1_11_module_emit_llvm_ir_direct() {
    let backend = utiny_backend::llvm_ir::LlvmIrBackend;
    let verified = verified_const_main();
    let out = backend
        .compile_module_ir(&verified, EmitKind::LlvmIr, &CodegenOptions::default())
        .expect("module .ll emission must succeed");
    assert!(out.text.contains("define i32 @main()"));
    assert!(out.text.contains("target triple"));
    let digest1 = digest_bytes(out.text.as_bytes());
    let out2 = backend
        .compile_module_ir(&verified, EmitKind::LlvmIr, &CodegenOptions::default())
        .expect("repeat module emission must be deterministic");
    assert_eq!(digest1, digest_bytes(out2.text.as_bytes()));
}

#[test]
fn test_native_m1_12_unsupported_ir_instructions_and_types_rejected() {
    use utiny_ir::v2::TypeKind;
    let backend = utiny_backend::llvm_ir::LlvmIrBackend;
    let mut m = const_main_module();

    // 1. TaggedEnum now supported (M3-c); verify it compiles cleanly
    let tagged_ty = m.local_type_table.intern(TypeKind::TaggedEnum {
        nominal_id: utiny_ir::v2::NominalId {
            profile: "minilang/0.1".to_owned(),
            file: "m.mlang".to_owned(),
            name: "Opt".to_owned(),
            def_digest: "d".to_owned(),
        },
        variants: vec![utiny_ir::v2::TaggedVariantDef {
            name: "Some".to_owned(),
            tag: 0,
            payload: vec![TypeId(6)],
        }],
    });
    m.functions[0].blocks[0].instructions = vec![
        InstructionV2::ConstInt {
            ty: TypeId(6),
            bits: 1,
        },
        InstructionV2::MakeTaggedEnum {
            ty: tagged_ty,
            variant_idx: 0,
        },
        InstructionV2::Drop,
        InstructionV2::ConstInt {
            ty: TypeId(6),
            bits: 42,
        },
    ];
    m.interface_digest = m.compute_interface_digest();
    let verified = utiny_ir::v2::module::verify_module_ir_v2(m).expect("valid module");
    let out = backend
        .compile_module_ir(&verified, EmitKind::LlvmIr, &CodegenOptions::default())
        .expect("tagged enum must compile");
    assert!(out.text.contains("define i32 @main()"));

    // 1b. DynValue container op now supported (M3-d lowers via rt_poly); verify it
    // compiles cleanly at module level (make_list + drop is valid Dyn lowering).
    let mut m1b = const_main_module();
    m1b.local_type_table.intern(TypeKind::DynValue);
    m1b.functions[0].blocks[0].instructions = vec![
        InstructionV2::DynContainerAt {
            op: utiny_ir::v2::DynContainerOp::MakeList,
            arity: 0,
            source: utiny_core::diagnostic::SourceSpan {
                file: "main.mlang".to_owned(),
                start: 0,
                end: 1,
            },
        },
        InstructionV2::Drop,
        InstructionV2::ConstInt {
            ty: TypeId(6),
            bits: 42,
        },
    ];
    m1b.interface_digest = m1b.compute_interface_digest();
    let verified1b = utiny_ir::v2::module::verify_module_ir_v2(m1b).expect("valid module");
    let out1b = backend
        .compile_module_ir(&verified1b, EmitKind::LlvmIr, &CodegenOptions::default())
        .expect("dyn container op must compile (M3-d)");
    assert!(out1b.text.contains("utiny_dyn_container_dispatch"));

    // 2. DynValue type now supported (M3-d lowers to opaque ptr); verify it compiles.
    let mut m2 = const_main_module();
    let dyn_ty = m2.local_type_table.intern(TypeKind::DynValue);
    m2.functions[0].blocks[0].instructions = vec![
        InstructionV2::Local(0, dyn_ty),
        InstructionV2::DynConst {
            lit: utiny_ir::v2::DynLiteral::Null,
        },
        InstructionV2::StoreLocal(0),
        InstructionV2::ConstInt {
            ty: TypeId(6),
            bits: 42,
        },
    ];
    m2.interface_digest = m2.compute_interface_digest();
    let verified2 = utiny_ir::v2::module::verify_module_ir_v2(m2).expect("valid module");
    let out2 = backend
        .compile_module_ir(&verified2, EmitKind::LlvmIr, &CodegenOptions::default())
        .expect("DynValue type must compile (M3-d)");
    assert!(out2.text.contains("define i32 @main()"));

    // 3. Rc type now supported (M3-c lowers to ptr); verify it compiles cleanly
    let mut m3 = const_main_module();
    let rc_ty = m3.local_type_table.intern(TypeKind::Rc { elem: TypeId(6) });
    m3.functions[0].blocks[0].instructions = vec![
        InstructionV2::Local(0, rc_ty),
        InstructionV2::ConstInt {
            ty: TypeId(6),
            bits: 42,
        },
    ];
    m3.interface_digest = m3.compute_interface_digest();
    let verified3 = utiny_ir::v2::module::verify_module_ir_v2(m3).expect("valid module");
    let out3 = backend
        .compile_module_ir(&verified3, EmitKind::LlvmIr, &CodegenOptions::default())
        .expect("Rc type must compile");
    assert!(out3.text.contains("define i32 @main()"));
}

#[test]
fn test_native_m1_13_toolchain_env_fallbacks_and_edge_paths() {
    use std::env;
    // UTINY_CC env fallback
    let orig_utiny = env::var("UTINY_CC").ok();
    let orig_cc = env::var("CC").ok();
    unsafe {
        env::set_var("UTINY_CC", "/usr/bin/clang");
    }
    let driver = ToolchainDriver::discover(ToolchainOptions::default())
        .expect("UTINY_CC fallback must succeed");
    assert!(driver.cc_path().ends_with("clang"));
    unsafe {
        match orig_utiny {
            Some(v) => env::set_var("UTINY_CC", v),
            None => env::remove_var("UTINY_CC"),
        }
    }

    // CC env fallback
    unsafe {
        env::set_var("CC", "/usr/bin/clang");
        env::remove_var("UTINY_CC");
    }
    let driver2 =
        ToolchainDriver::discover(ToolchainOptions::default()).expect("CC fallback must succeed");
    assert!(driver2.cc_path().ends_with("clang"));
    unsafe {
        match orig_cc {
            Some(v) => env::set_var("CC", v),
            None => env::remove_var("CC"),
        }
    }

    // Offline emitter accessors
    let off = ToolchainDriver::offline_emitter();
    assert_eq!(off.cc_version(), "offline");
    assert_eq!(off.target_triple(), "offline-offline-offline");
    assert_eq!(off.fingerprint().len(), 64);
}

#[test]
fn test_native_m1_14_registry_default_and_debug_contract() {
    use std::fmt::Write;
    let reg = BackendRegistry::default();
    assert!(reg.backends().is_empty());
    let mut buf = String::new();
    write!(&mut buf, "{:?}", reg).expect("debug fmt");
    assert!(buf.contains("BackendRegistry"));

    let builtin = BackendRegistry::builtin();
    assert!(!builtin.backends().is_empty());
    let mut buf2 = String::new();
    write!(&mut buf2, "{:?}", builtin).expect("debug fmt");
    assert!(buf2.contains("llvm-ir"));

    let rules = builtin.all_explain_rules();
    assert!(rules.iter().any(|r| r.code == "E-NATIVE-BACKEND-UNKNOWN"));
    assert!(rules.iter().any(|r| r.code == "E-NATIVE-TOOLCHAIN-FAILED"));
}

#[test]
fn test_native_m1_15_emit_kind_contract() {
    use utiny_backend::spi::EmitKind;
    let emit = EmitKind::Executable;
    assert_eq!(emit.as_str(), "exe");
    assert_ne!(EmitKind::LlvmIr, EmitKind::Object);
}

#[test]
fn test_native_m1_16_native_error_constructors() {
    use utiny_backend::spi::{native_codegen_error, native_config_error};
    let d1 = native_config_error("E-NATIVE-TOOLCHAIN-NOT-FOUND", "test", "help");
    assert_eq!(d1.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");
    assert_eq!(d1.category, "project_config");
    assert_eq!(d1.severity, "error");

    let d2 = native_codegen_error("E-NATIVE-TOOLCHAIN-FAILED", "test", "help");
    assert_eq!(d2.code, "E-NATIVE-TOOLCHAIN-FAILED");
    assert_eq!(d2.stage, "codegen");
}
