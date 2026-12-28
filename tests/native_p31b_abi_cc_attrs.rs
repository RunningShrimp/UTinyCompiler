//! P3.1b red tests: ABI-CC-02 extension attributes on definitions,
//! declarations and call sites (`SPEC-ABI-001` draft.2).
//!
//! Strict TDD (AGENTS.md R2): all assertions here must fail before the
//! emitter learns `signext`/`zeroext`; clang emits the attributes on both the
//! `define` and every call site for integers narrower than 32 bits.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend::spi::EmitKind;
use utiny_compiler::{ProjectInput, Session};
use utiny_driver::artifact_io::NativeBuildRequest;

const SOURCE: &str = r#"
extern "C" {
signed char f_i8(signed char a) { return a; }
unsigned char f_u8(unsigned char a) { return a; }
signed short f_i16(signed short a) { return a; }
unsigned short f_u16(unsigned short a) { return a; }
bool f_b(bool a) { return a; }
int f_i32(int a) { return a; }
}

int main() {
    signed char a = f_i8(-1);
    unsigned char b = f_u8(255);
    signed short c = f_i16(-2);
    unsigned short d = f_u16(65535);
    bool e = f_b(true);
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
    p.write("main.cpp", SOURCE);
    p.write(
        "project.json",
        r#"{"language_profile":"cpp20/0.1","target":"native","files":["main.cpp"],"stdlib":true}"#,
    );
    let session = Session::new();
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let ll = p.0.join("out.ll");
    let req = NativeBuildRequest {
        emit: EmitKind::LlvmIr,
        cache_dir: Some(p.0.join(".cache")),
        ..NativeBuildRequest::default()
    };
    session
        .build_native_artifact(&input, &ll, &req)
        .expect("cpp bridge llvm-ir build must succeed");
    fs::read_to_string(&ll).expect("read emitted llvm-ir")
}

#[test]
fn test_p31b_01_definitions_carry_extension_attributes() {
    let ir = emitted_ir("defs");
    assert!(
        !ir.contains(".utiny_internal"),
        "real clang++ IR must not contain legacy .utiny_internal:\n{ir}"
    );
    for (fn_name, ret_attr, arg_attr) in [
        ("@f_i8(", "signext i8", "i8 noundef signext"),
        ("@f_u8(", "zeroext i8", "i8 noundef zeroext"),
        ("@f_i16(", "signext i16", "i16 noundef signext"),
        ("@f_u16(", "zeroext i16", "i16 noundef zeroext"),
        ("@f_b(", "zeroext i1", "i1 noundef zeroext"),
    ] {
        let def_line = ir
            .lines()
            .find(|l| l.starts_with("define ") && l.contains(fn_name))
            .unwrap_or_else(|| panic!("missing definition for {fn_name}:\n{ir}"));
        assert!(
            def_line.contains(ret_attr) && def_line.contains(arg_attr),
            "definition `{def_line}` missing `{ret_attr}` / `{arg_attr}`"
        );
    }
    let i32_line = ir
        .lines()
        .find(|l| l.starts_with("define ") && l.contains("@f_i32("))
        .unwrap_or_else(|| panic!("missing definition for @f_i32:\n{ir}"));
    assert!(
        !i32_line.contains("signext i32") && !i32_line.contains("zeroext i32"),
        "i32 must not carry signext/zeroext: {i32_line}"
    );
}

#[test]
fn test_p31b_02_call_sites_carry_extension_attributes() {
    let ir = emitted_ir("calls");
    for (needle_ret, needle_arg) in [
        ("call signext i8 @f_i8(", "i8 noundef signext"),
        ("call zeroext i8 @f_u8(", "i8 noundef zeroext"),
        ("call signext i16 @f_i16(", "i16 noundef signext"),
        ("call zeroext i16 @f_u16(", "i16 noundef zeroext"),
        ("call zeroext i1 @f_b(", "i1 noundef zeroext"),
        ("call i32 @f_i32(", "i32 noundef "),
    ] {
        let call_line = ir
            .lines()
            .find(|l| l.contains(needle_ret))
            .unwrap_or_else(|| panic!("missing call `{needle_ret}`:\n{ir}"));
        assert!(
            call_line.contains(needle_arg),
            "call `{call_line}` missing `{needle_arg}`"
        );
    }
}
/// Module emission: an `ImportFunc` with narrow integer parameters must be
/// declared with the same extension attributes clang puts on `declare`.
#[test]
fn test_p31b_03_module_import_declare_carries_extension_attributes() {
    use utiny_base::diagnostic::SourceSpan;
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
    use utiny_ir::v2::types::{TypeId, TypeTable};
    use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2};

    let i8_signed = TypeId(2);
    let i32_ty = TypeId(6);
    let span = SourceSpan {
        file: "m.mlang".to_owned(),
        start: 0,
        end: 1,
    };
    let mut m = ModuleIrV2 {
        module_id: "main".to_owned(),
        language_profile: "synthetic/0.1".to_owned(),
        target: TARGET_NATIVE.to_owned(),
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
