//! ADR-018 Phase 3 P3.1e: extern native calls whose aggregates do not fit in
//! registers must follow the measured C ABI (sret result pointer, byval input
//! pointer on SysV). The fixtures hand-build a verified module so the emitter
//! can be exercised without a linker or a C compiler in the loop.
use std::path::{Path, PathBuf};
use std::process::Command;

use utiny_backend::codegen::emit_module;
use utiny_backend::spi::CodegenOptions;
use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::module::{
    ExportFunc, ImportFunc, ModuleIrV2, VerifiedModuleIrV2, verify_module_ir_v2,
};
use utiny_ir::v2::types::{NominalId, StructFieldDef, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2};

const SYSV_TRIPLE: &str = "x86_64-unknown-linux-gnu";
const AAPCS_TRIPLE: &str = "aarch64-apple-darwin";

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

fn span() -> SourceSpan {
    SourceSpan {
        file: "m.mlang".to_owned(),
        start: 0,
        end: 1,
    }
}

/// S24 = struct { a: i64, b: i64, c: i64 } (24 bytes, align 8): the smallest
/// shape that clang lowers with sret and byval on both supported targets.
fn s24(table: &mut TypeTable) -> TypeId {
    table.push_raw(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "minilang/0.1".to_owned(),
            file: "m.mlang".to_owned(),
            name: "S24".to_owned(),
            def_digest: "sha256:s24".to_owned(),
        },
        fields: vec![
            StructFieldDef {
                name: "a".to_owned(),
                ty: TypeId(8),
                byte_offset: 0,
                bitfield: None,
                embedded: false,
            },
            StructFieldDef {
                name: "b".to_owned(),
                ty: TypeId(8),
                byte_offset: 8,
                bitfield: None,
                embedded: false,
            },
            StructFieldDef {
                name: "c".to_owned(),
                ty: TypeId(8),
                byte_offset: 16,
                bitfield: None,
                embedded: false,
            },
        ],
        size: 24,
        align: 8,
        has_flex_array: false,
        flex_member: None,
    })
}

fn fixture_module() -> VerifiedModuleIrV2 {
    register_minilang();
    let i64_ty = TypeId(8);
    let i32_ty = TypeId(6);
    let mut table = TypeTable::new_v2();
    let s24_ty = s24(&mut table);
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
            results: vec![i32_ty],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![
            ImportFunc {
                symbol: "utiny_ext_s24".to_owned(),
                params: vec![i64_ty],
                results: vec![s24_ty],
                source: span(),
            },
            ImportFunc {
                symbol: "utiny_ext_put_s24".to_owned(),
                params: vec![s24_ty, i64_ty],
                results: vec![],
                source: span(),
            },
        ],
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: vec![],
            results: vec![i32_ty],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![
                    InstructionV2::ConstInt {
                        ty: i64_ty,
                        bits: 1,
                    },
                    InstructionV2::ConstInt {
                        ty: i64_ty,
                        bits: 2,
                    },
                    InstructionV2::ConstInt {
                        ty: i64_ty,
                        bits: 3,
                    },
                    InstructionV2::MakeStruct { ty: s24_ty },
                    InstructionV2::ConstInt {
                        ty: i64_ty,
                        bits: 9,
                    },
                    InstructionV2::CallExtern { import_idx: 1 },
                    InstructionV2::ConstInt {
                        ty: i64_ty,
                        bits: 4,
                    },
                    InstructionV2::CallExtern { import_idx: 0 },
                    InstructionV2::Drop,
                    InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 0,
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    m.interface_digest = m.compute_interface_digest();
    verify_module_ir_v2(m).expect("fixture module must verify")
}

fn opts_for(triple: &str) -> CodegenOptions {
    CodegenOptions {
        target_triple: Some(triple.to_owned()),
        ..CodegenOptions::default()
    }
}

fn emit_for(triple: &str) -> String {
    let vmod = fixture_module();
    emit_module(&vmod, &opts_for(triple)).expect("module emission must succeed")
}

#[test]
fn test_native_p31e_01_sysv_uses_sret_and_byval() {
    let ll = emit_for(SYSV_TRIPLE);
    let needles = [
        "declare void @utiny_ext_s24(ptr sret({i64, i64, i64}) align 8, i64)",
        "declare void @utiny_ext_put_s24(ptr byval({i64, i64, i64}) align 8, i64)",
        "call void @utiny_ext_put_s24(ptr byval({i64, i64, i64}) align 8 ",
        "call void @utiny_ext_s24(ptr sret({i64, i64, i64}) align 8 ",
        "load {i64, i64, i64}, ptr",
    ];
    for needle in needles {
        assert!(
            ll.contains(needle),
            "SysV module IR is missing {needle:?}:\n{ll}"
        );
    }
}

#[test]
fn test_native_p31e_02_aapcs_passes_large_param_as_bare_pointer() {
    let ll = emit_for(AAPCS_TRIPLE);
    let needles = [
        "declare void @utiny_ext_put_s24(ptr, i64)",
        "declare void @utiny_ext_s24(ptr sret({i64, i64, i64}) align 8, i64)",
        "call void @utiny_ext_put_s24(ptr ",
    ];
    for needle in needles {
        assert!(
            ll.contains(needle),
            "AAPCS64 module IR is missing {needle:?}:\n{ll}"
        );
    }
    assert!(
        !ll.contains("byval("),
        "AAPCS64 passes large composites by reference without byval:\n{ll}"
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

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).expect("write fixture");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn clang_available() -> bool {
    Command::new("clang")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn test_native_p31e_03_emitted_module_parses_with_clang() {
    if !clang_available() {
        eprintln!("skipping: clang is not available");
        return;
    }
    let ll = emit_for(SYSV_TRIPLE);
    let dir = TempDir::new("p31e");
    let ll_path = dir.write("main.ll", &ll);
    let obj_path = dir.0.join("main.o");
    let output = Command::new("clang")
        .args(["-x", "ir", "-c"])
        .arg(&ll_path)
        .arg("-o")
        .arg(&obj_path)
        .output()
        .expect("run clang");
    assert!(
        output.status.success(),
        "clang rejected the ABI-lowered module IR:\nstdout: {}\nstderr: {}\nir:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        ll
    );
    assert!(
        Path::new(&obj_path).exists(),
        "clang did not write an object"
    );
}
