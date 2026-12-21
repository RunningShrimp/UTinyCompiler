//! ADR-018 Phase 3 P3.1? ABI-CC-05: exported functions must expose the same C
//! ABI shapes as extern calls, in the export direction. A 24-byte exported
//! result crosses through a hidden sret pointer, a 24-byte exported parameter
//! crosses as a pointer (byval on SysV), and a register-sized integer aggregate
//! is coerced into its measured register classes. The internal definition keeps
//! the plain utiny signature under a ".utiny_internal" suffix; the public
//! symbol is a wrapper with the C ABI signature.
use std::path::{Path, PathBuf};
use std::process::Command;

/// The rust:1.85 container runs on aarch64-linux and only ships the host
/// multiarch sysroot; cross-target fixtures that need another sysroot are
/// skipped there instead of failing on missing glibc headers.
fn sysroot_available(triple: &str) -> bool {
    if cfg!(target_os = "macos") {
        return true;
    }
    if triple == "aarch64-unknown-linux-gnu" {
        return true;
    }
    !Path::new("/usr/include").exists()
}

use utiny_backend::codegen::emit_module;
use utiny_backend::spi::CodegenOptions;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::module::{ExportFunc, ModuleIrV2, VerifiedModuleIrV2, verify_module_ir_v2};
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

fn struct_ty(
    table: &mut TypeTable,
    name: &str,
    fields: &[(&str, TypeId, u64)],
    size: u64,
    align: u64,
) -> TypeId {
    table.push_raw(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "minilang/0.1".to_owned(),
            file: "m.mlang".to_owned(),
            name: name.to_owned(),
            def_digest: format!("sha256:{name}"),
        },
        fields: fields
            .iter()
            .map(|(field, ty, offset)| StructFieldDef {
                name: (*field).to_owned(),
                ty: *ty,
                byte_offset: *offset,
                bitfield: None,
                embedded: false,
            })
            .collect(),
        size,
        align,
        has_flex_array: false,
        flex_member: None,
    })
}

fn identity_fn(name: &str, ty: TypeId) -> FunctionIrV2 {
    FunctionIrV2 {
        name: name.to_owned(),
        params: vec![ty],
        results: vec![ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![InstructionV2::LoadLocal(0)],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    }
}

fn fixture_module() -> VerifiedModuleIrV2 {
    register_minilang();
    let i64_ty = TypeId(8);
    let i32_ty = TypeId(6);
    let mut table = TypeTable::new_v2();
    let s24_ty = struct_ty(
        &mut table,
        "S24",
        &[("a", i64_ty, 0), ("b", i64_ty, 8), ("c", i64_ty, 16)],
        24,
        8,
    );
    let a12_ty = struct_ty(
        &mut table,
        "A12",
        &[("a", i32_ty, 0), ("b", i32_ty, 4), ("c", i32_ty, 8)],
        12,
        4,
    );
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
        exports: vec![
            ExportFunc {
                symbol: "abi_export_s24".to_owned(),
                local_fn_idx: 0,
                params: vec![s24_ty],
                results: vec![s24_ty],
                is_public: true,
                is_hidden: false,
                source: None,
            },
            ExportFunc {
                symbol: "abi_export_a12".to_owned(),
                local_fn_idx: 1,
                params: vec![a12_ty],
                results: vec![a12_ty],
                is_public: true,
                is_hidden: false,
                source: None,
            },
        ],
        imports: Vec::new(),
        functions: vec![
            identity_fn("ext_s24", s24_ty),
            identity_fn("ext_a12", a12_ty),
        ],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    m.interface_digest = m.compute_interface_digest();
    verify_module_ir_v2(m).expect("fixture module must verify")
}

/// CC-05 export-direction variants: small integer aggregates and narrow
/// scalars that were measured against clang on the import direction
/// (tests/native_p31j_abi_coerce.rs) must keep the same shapes when utiny
/// exports them. Each entry is an identity function exported under 'symbol'.
fn variant_module(symbols: &[&str]) -> VerifiedModuleIrV2 {
    register_minilang();
    let i8_ty = TypeId(2);
    let i64_ty = TypeId(8);
    let mut table = TypeTable::new_v2();
    let a3_ty = struct_ty(
        &mut table,
        "A3",
        &[("a", i8_ty, 0), ("b", i8_ty, 1), ("c", i8_ty, 2)],
        3,
        1,
    );
    let a9_ty = struct_ty(&mut table, "A9", &[("a", i64_ty, 0), ("b", i8_ty, 8)], 9, 8);
    let mut exports = Vec::new();
    let mut functions = Vec::new();
    for (index, symbol) in symbols.iter().enumerate() {
        let ty = match *symbol {
            "abi_export_a3" => a3_ty,
            "abi_export_a9" => a9_ty,
            "abi_export_i8" => TypeId(2),
            "abi_export_u8" => TypeId(3),
            "abi_export_i16" => TypeId(4),
            other => unreachable!("unknown variant symbol {other}"),
        };
        exports.push(ExportFunc {
            symbol: (*symbol).to_owned(),
            local_fn_idx: index,
            params: vec![ty],
            results: vec![ty],
            is_public: true,
            is_hidden: false,
            source: None,
        });
        functions.push(identity_fn(&format!("impl_{symbol}"), ty));
    }
    let mut m = ModuleIrV2 {
        module_id: "variants".to_owned(),
        language_profile: "minilang/0.1".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:variants".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports,
        imports: Vec::new(),
        functions,
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    m.interface_digest = m.compute_interface_digest();
    verify_module_ir_v2(m).expect("variant module must verify")
}

fn emit_variant_for(triple: &str, symbols: &[&str]) -> String {
    emit_module(&variant_module(symbols), &opts_for(triple)).expect("variant emission must succeed")
}
fn opts_for(triple: &str) -> CodegenOptions {
    CodegenOptions {
        target_triple: Some(triple.to_owned()),
        ..CodegenOptions::default()
    }
}

fn emit_for(triple: &str) -> String {
    emit_module(&fixture_module(), &opts_for(triple)).expect("module emission must succeed")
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
fn test_abi_export_cc05_01_sysv_export_shapes() {
    let ll = emit_for(SYSV_TRIPLE);
    if !sysroot_available(SYSV_TRIPLE) {
        eprintln!(
            "skip: SysV fixtures need an x86_64 sysroot (absent on aarch64-linux containers)"
        );
        return;
    }
    assert_all(
        &ll,
        &[
            "define void @abi_export_s24(ptr sret({i64, i64, i64}) align 8 %sret, ptr byval({i64, i64, i64}) align 8 %arg0)",
            "define hidden {i64, i64, i64} @abi_export_s24.utiny_internal({i64, i64, i64} %arg0)",
            "define { i64, i32 } @abi_export_a12(i64 %arg0_0, i32 %arg0_1)",
            "define hidden {i32, i32, i32} @abi_export_a12.utiny_internal({i32, i32, i32} %arg0)",
            "call {i64, i64, i64} @abi_export_s24.utiny_internal({i64, i64, i64} %p0)",
            "store {i64, i64, i64} %r0, ptr %sret, align 8",
            "call {i32, i32, i32} @abi_export_a12.utiny_internal({i32, i32, i32} %p0)",
            "ret { i64, i32 } %c0",
        ],
    );
}

#[test]
fn test_abi_export_cc05_02_aapcs_export_shapes() {
    let ll = emit_for(AAPCS_TRIPLE);
    assert_all(
        &ll,
        &[
            "define void @abi_export_s24(ptr sret({i64, i64, i64}) align 8 %sret, ptr %arg0)",
            "define hidden {i64, i64, i64} @abi_export_s24.utiny_internal({i64, i64, i64} %arg0)",
            "define [2 x i64] @abi_export_a12([2 x i64] %arg0_0)",
            "store [2 x i64] %arg0_0, ptr %w0, align 8",
            "call {i32, i32, i32} @abi_export_a12.utiny_internal({i32, i32, i32} %p0)",
            "ret [2 x i64] %c0",
        ],
    );
    assert!(
        !ll.contains("byval("),
        "AAPCS64 passes large exported inputs as bare pointers:\n{ll}"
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

fn clang_available() -> bool {
    Command::new("clang")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn test_abi_export_cc05_03_c_interop_roundtrip() {
    let host_triple = if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
        AAPCS_TRIPLE
    } else if cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        SYSV_TRIPLE
    } else {
        eprintln!("skipping: the host target is not one of the two ABI identities");
        return;
    };
    if !clang_available() {
        eprintln!("skipping: clang is not available");
        return;
    }
    let ll = emit_for(host_triple);
    let dir = TempDir::new("abi-export-cc05");
    let ll_path = dir.0.join("exports.ll");
    std::fs::write(&ll_path, &ll).expect("write IR");
    let obj_path = dir.0.join("exports.o");
    let compile = Command::new("clang")
        .args(["-x", "ir", "-c"])
        .arg(&ll_path)
        .arg("-o")
        .arg(&obj_path)
        .output()
        .expect("run clang on module IR");
    assert!(
        compile.status.success(),
        "clang rejected the export-wrapper IR:\nstderr: {}\nir:\n{}",
        String::from_utf8_lossy(&compile.stderr),
        ll
    );
    let c_path = dir.0.join("main.c");
    std::fs::write(
        &c_path,
        r#"#include <stdint.h>
struct S24 {
    int64_t a;
    int64_t b;
    int64_t c;
};
struct S24 abi_export_s24(struct S24 s);
struct A12 {
    int32_t a;
    int32_t b;
    int32_t c;
};
struct A12 abi_export_a12(struct A12 v);
int main(void) {
    struct S24 s = {7, 8, 9};
    s = abi_export_s24(s);
    struct A12 v = {4, 5, 6};
    v = abi_export_a12(v);
    if (s.a != 7 || s.b != 8 || s.c != 9) {
        return 1;
    }
    if (v.a != 4 || v.b != 5 || v.c != 6) {
        return 2;
    }
    return 0;
}
"#,
    )
    .expect("write C main");
    let exe_path = dir.0.join("interop");
    let link = Command::new("clang")
        .arg(&c_path)
        .arg(&obj_path)
        .arg("-o")
        .arg(&exe_path)
        .output()
        .expect("link C main against module object");
    assert!(
        link.status.success(),
        "link failed:\nstderr: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    assert!(
        Path::new(&exe_path).exists(),
        "linker did not write the executable"
    );
    let run = Command::new(&exe_path)
        .output()
        .expect("run interop executable");
    assert_eq!(
        run.status.code(),
        Some(0),
        "the C caller observed wrong values through the export ABI (expected exit 0)"
    );
}

#[test]
fn test_abi_export_cc05_04_sysv_small_aggregate_and_scalar_shapes() {
    let ll = emit_variant_for(
        SYSV_TRIPLE,
        &[
            "abi_export_a3",
            "abi_export_a9",
            "abi_export_i8",
            "abi_export_u8",
            "abi_export_i16",
        ],
    );
    assert_all(
        &ll,
        &[
            "define i24 @abi_export_a3(i24 %arg0_0)",
            "define { i64, i8 } @abi_export_a9(i64 %arg0_0, i8 %arg0_1)",
            "define signext i8 @abi_export_i8(i8 signext %arg0)",
            "define zeroext i8 @abi_export_u8(i8 zeroext %arg0)",
            "define signext i16 @abi_export_i16(i16 signext %arg0)",
            "define hidden signext i8 @abi_export_i8.utiny_internal(i8 signext %arg0)",
        ],
    );
}

#[test]
fn test_abi_export_cc05_05_aapcs_small_aggregate_and_scalar_shapes() {
    let ll = emit_variant_for(
        AAPCS_TRIPLE,
        &[
            "abi_export_a3",
            "abi_export_a9",
            "abi_export_i8",
            "abi_export_u8",
            "abi_export_i16",
        ],
    );
    assert_all(
        &ll,
        &[
            "define i24 @abi_export_a3(i64 %arg0_0)",
            "define [2 x i64] @abi_export_a9([2 x i64] %arg0_0)",
            "define signext i8 @abi_export_i8(i8 signext %arg0)",
            "define zeroext i8 @abi_export_u8(i8 zeroext %arg0)",
            "define signext i16 @abi_export_i16(i16 signext %arg0)",
        ],
    );
    assert!(
        !ll.contains("byval("),
        "small register-class aggregates never cross as memory arguments:\n{ll}"
    );
}

#[test]
fn test_abi_export_cc05_06_c_interop_small_aggregates_and_scalars() {
    let host_triple = if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
        AAPCS_TRIPLE
    } else if cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        SYSV_TRIPLE
    } else {
        eprintln!("skipping: the host target is not one of the two ABI identities");
        return;
    };
    if !clang_available() {
        eprintln!("skipping: clang is not available");
        return;
    }
    let ll = emit_variant_for(
        host_triple,
        &["abi_export_a3", "abi_export_a9", "abi_export_u8"],
    );
    let dir = TempDir::new("abi-export-cc05-variants");
    let ll_path = dir.0.join("variants.ll");
    std::fs::write(&ll_path, &ll).expect("write variant IR");
    let obj_path = dir.0.join("variants.o");
    let compile = Command::new("clang")
        .args(["-x", "ir", "-c"])
        .arg(&ll_path)
        .arg("-o")
        .arg(&obj_path)
        .output()
        .expect("run clang on variant module IR");
    assert!(
        compile.status.success(),
        "clang rejected the variant export-wrapper IR:\nstderr: {}\nir:\n{}",
        String::from_utf8_lossy(&compile.stderr),
        ll
    );
    let c_path = dir.0.join("main.c");
    std::fs::write(
        &c_path,
        r#"#include <stdint.h>
struct A3 {
    signed char a;
    signed char b;
    signed char c;
};
struct A3 abi_export_a3(struct A3 v);
struct A9 {
    int64_t a;
    signed char b;
};
struct A9 abi_export_a9(struct A9 v);
unsigned char abi_export_u8(unsigned char v);
int main(void) {
    struct A3 t = {2, 3, 4};
    t = abi_export_a3(t);
    struct A9 n = {7, 8};
    n = abi_export_a9(n);
    unsigned char u = abi_export_u8(200);
    if (t.a != 2 || t.b != 3 || t.c != 4) {
        return 1;
    }
    if (n.a != 7 || n.b != 8) {
        return 2;
    }
    if (u != 200) {
        return 3;
    }
    return 0;
}
"#,
    )
    .expect("write variant C main");
    let exe_path = dir.0.join("interop-variants");
    let link = Command::new("clang")
        .arg(&c_path)
        .arg(&obj_path)
        .arg("-o")
        .arg(&exe_path)
        .output()
        .expect("link variant C main against module object");
    assert!(
        link.status.success(),
        "variant link failed:\nstderr: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&exe_path)
        .output()
        .expect("run variant interop executable");
    assert_eq!(
        run.status.code(),
        Some(0),
        "the C caller observed wrong values through the variant export ABI (expected exit 0)"
    );
}
