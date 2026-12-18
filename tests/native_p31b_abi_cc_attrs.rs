//! P3.1b red tests: ABI-CC-02 extension attributes on definitions,
//! declarations and call sites (`SPEC-ABI-001` draft.2).
//!
//! Strict TDD (AGENTS.md R2): all assertions here must fail before the
//! emitter learns `signext`/`zeroext`; clang emits the attributes on both the
//! `define` and every call site for integers narrower than 32 bits.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend::codegen::emit_program;
use utiny_backend::spi::CodegenOptions;
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

const SOURCE: &str = r#"
signed char f_i8(signed char a) { return a; }
unsigned char f_u8(unsigned char a) { return a; }
signed short f_i16(signed short a) { return a; }
unsigned short f_u16(unsigned short a) { return a; }
_Bool f_b(_Bool a) { return a; }
int f_i32(int a) { return a; }

int main(void) {
    signed char a = f_i8(-1);
    unsigned char b = f_u8(255);
    signed short c = f_i16(-2);
    unsigned short d = f_u16(65535);
    _Bool e = f_b(1);
    int g = f_i32(4);
    return (int)a + (int)b + (int)c + (int)d + (int)e + g + 1;
}
"#;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-p31b-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write fixture");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn emitted_ir(tag: &str) -> String {
    let p = TempProject::new(tag);
    p.write("main.c", SOURCE);
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#,
    );
    // Register the builtin frontends before the manifest loader sees a 0.3
    // workspace manifest (same ordering requirement as lir_p2_1g).
    let session = Session::new();
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let outcome = session
        .build(&input)
        .expect("c11 frontend build must succeed");
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a v2 program"),
    };
    emit_program(verified, &CodegenOptions::default()).expect("llvm-ir emission must succeed")
}

#[test]
fn test_p31b_01_definitions_carry_extension_attributes() {
    let ir = emitted_ir("defs");
    // P3.1r: c11/0.3 whole-program exports are renamed to `<symbol>.utiny_internal`
    // and wrapped by a C ABI entry point; both definitions must carry the
    // extension attributes measured from clang.
    for needle in [
        "define signext i8 @f_i8(i8 signext %arg0)",
        "define zeroext i8 @f_u8(i8 zeroext %arg0)",
        "define signext i16 @f_i16(i16 signext %arg0)",
        "define zeroext i16 @f_u16(i16 zeroext %arg0)",
        "define zeroext i1 @f_b(i1 zeroext %arg0)",
        "define i32 @f_i32(i32 %arg0)",
        "define hidden signext i8 @f_i8.utiny_internal(i8 signext %arg0)",
        "define hidden zeroext i8 @f_u8.utiny_internal(i8 zeroext %arg0)",
        "define hidden signext i16 @f_i16.utiny_internal(i16 signext %arg0)",
        "define hidden zeroext i16 @f_u16.utiny_internal(i16 zeroext %arg0)",
        "define hidden zeroext i1 @f_b.utiny_internal(i1 zeroext %arg0)",
        "define hidden i32 @f_i32.utiny_internal(i32 %arg0)",
    ] {
        assert!(
            ir.contains(needle),
            "missing `{needle}` in emitted IR:\n{ir}"
        );
    }
    assert!(
        !ir.contains("signext i32"),
        "i32 must not carry signext:\n{ir}"
    );
    assert!(
        !ir.contains("zeroext i32"),
        "i32 must not carry zeroext:\n{ir}"
    );
}

#[test]
fn test_p31b_02_call_sites_carry_extension_attributes() {
    let ir = emitted_ir("calls");
    // P3.1r: internal call sites target the renamed definition, still carrying
    // the extension attributes on the narrow integer arguments.
    for needle in [
        "call signext i8 @f_i8.utiny_internal(i8 signext ",
        "call zeroext i8 @f_u8.utiny_internal(i8 zeroext ",
        "call signext i16 @f_i16.utiny_internal(i16 signext ",
        "call zeroext i16 @f_u16.utiny_internal(i16 zeroext ",
        "call zeroext i1 @f_b.utiny_internal(i1 zeroext ",
        "call i32 @f_i32.utiny_internal(i32 ",
    ] {
        assert!(
            ir.contains(needle),
            "missing `{needle}` in emitted IR:\n{ir}"
        );
    }
}
/// Module emission: an `ImportFunc` with narrow integer parameters must be
/// declared with the same extension attributes clang puts on `declare`.
#[test]
fn test_p31b_03_module_import_declare_carries_extension_attributes() {
    use utiny_core::diagnostic::SourceSpan;
    use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_core::project::{
        EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2,
        register_profile_descriptor,
    };
    use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
    use utiny_ir::v2::types::{TypeId, TypeTable};
    use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2};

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

    let i8_signed = TypeId(2);
    let i32_ty = TypeId(6);
    let span = SourceSpan {
        file: "m.mlang".to_owned(),
        start: 0,
        end: 1,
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
        local_type_table: TypeTable::new_v2(),
        exports: vec![ExportFunc {
            symbol: "main".to_owned(),
            local_fn_idx: 0,
            params: vec![],
            results: vec![i32_ty],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![ImportFunc {
            symbol: "utiny_ext_i8".to_owned(),
            params: vec![i8_signed],
            results: vec![i8_signed],
            source: span,
        }],
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: vec![],
            results: vec![i32_ty],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![
                    InstructionV2::ConstInt {
                        ty: i8_signed,
                        bits: 7,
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
    let vmod = verify_module_ir_v2(m).expect("valid module");
    let ll =
        utiny_backend::codegen::emit_module(&vmod, &utiny_backend::spi::CodegenOptions::default())
            .expect("module emission must succeed");
    assert!(
        ll.contains("declare signext i8 @utiny_ext_i8(i8 signext)"),
        "missing attributed import declare:\n{ll}"
    );
    assert!(
        ll.contains("call signext i8 @utiny_ext_i8(i8 signext "),
        "missing attributed extern call:\n{ll}"
    );
}
