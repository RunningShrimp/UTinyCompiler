//! ADR-018 Phase 5 P5.1c red tests: wasm32 joins the utiny.abi.v1 identity
//! table (ABI-IDENT-06). The native pipeline must reach wasm artifacts
//! (--emit obj and llvm-ir) under the measured wasm32 codegen profile, refuse
//! wasm64, name wasm32-unknown-unknown in the target gate explanation, and
//! lower aggregate externs the clang wasm32 way: every aggregate input crosses
//! as a byval pointer and every aggregate result returns through sret,
//! regardless of size (measured 2026-12-09 with clang 21; see the P5.1c
//! evidence note). Aggregate layouts stay the utiny VM64 numbers, so real
//! clang-C struct interop on wasm32 remains future work.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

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

const WASM32: &str = "wasm32-unknown-unknown";
const WASM32_DATALAYOUT: &str =
    "e-m:e-p:32:32-p10:8:8-p20:8:8-i64:64-i128:128-n32:64-S128-ni:1:10:20";

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .parent()
            .and_then(Path::parent)
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("build utiny");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-p51c-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_c_unit(p: &TempProject) {
    p.write("main.c", "int main(void) { return 0; }\n");
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}\n",
    );
}

fn native_build_args(triple: &str, emit: &str, out: &str) -> Vec<String> {
    vec![
        "build".to_owned(),
        "--root".to_owned(),
        ".".to_owned(),
        "--target".to_owned(),
        "native".to_owned(),
        "--target-triple".to_owned(),
        triple.to_owned(),
        "--emit".to_owned(),
        emit.to_owned(),
        "--out".to_owned(),
        out.to_owned(),
    ]
}

fn run_build(p: &TempProject, triple: &str, emit: &str, out: &str) -> Output {
    let args = native_build_args(triple, emit, out);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_cli(&p.0, &refs)
}

fn run_build_maybe_cc(
    p: &TempProject,
    triple: &str,
    emit: &str,
    out: &str,
    cc: Option<&Path>,
) -> Output {
    let mut args = native_build_args(triple, emit, out);
    if let Some(cc) = cc {
        args.push("--cc".to_owned());
        args.push(cc.to_string_lossy().into_owned());
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_cli(&p.0, &refs)
}

// A cc can drive a wasm link only when it ships its own wasm-ld (the driver
// clears the environment, so PATH lookups cannot find one). Accept the cc
// named by UTINY_CC, otherwise the Homebrew llvm clang when present.
fn wasm_link_cc() -> Option<PathBuf> {
    if let Ok(from_env) = std::env::var("UTINY_CC") {
        let candidate = PathBuf::from(from_env);
        if ships_wasm_ld(&candidate) {
            return Some(candidate);
        }
    }
    let brew = PathBuf::from("/opt/homebrew/opt/llvm/bin/clang");
    if ships_wasm_ld(&brew) {
        return Some(brew);
    }
    None
}

fn ships_wasm_ld(cc: &Path) -> bool {
    let Some(bin_dir) = cc.parent() else {
        return false;
    };
    if bin_dir.join("wasm-ld").exists() {
        return true;
    }
    let clang_lib = bin_dir.join("../lib/clang");
    let Ok(entries) = fs::read_dir(clang_lib) else {
        return false;
    };
    entries
        .into_iter()
        .flatten()
        .any(|entry| entry.path().join("bin/wasm-ld").exists())
}

// P5.1c-01: wasm32 --emit obj produces a real wasm module (magic 0x00 0x61
// 0x73 0x6D, version 1), proving clang compiles both the module and the
// embedded runtime for the wasm32 target.
#[test]
fn test_native_p51c_01_wasm32_emits_wasm_object() {
    let p = TempProject::new("obj");
    write_c_unit(&p);
    let out = run_build(&p, WASM32, "obj", "app.o");
    assert!(
        out.status.success(),
        "wasm32 --emit obj must succeed: {}",
        stderr_of(&out)
    );
    let bytes = fs::read(p.0.join("app.o")).expect("read app.o");
    assert!(
        bytes.len() >= 8 && bytes[..8] == [0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00],
        "app.o is not a wasm module: {:?}",
        &bytes[..bytes.len().min(16)]
    );
}

// P5.1c-02: wasm32 --emit llvm-ir stamps the wasm target triple and the
// measured wasm32 data layout.
#[test]
fn test_native_p51c_02_wasm32_llvm_ir_stamps_wasm_target() {
    let p = TempProject::new("ll");
    write_c_unit(&p);
    let out = run_build(&p, WASM32, "llvm-ir", "app.ll");
    assert!(
        out.status.success(),
        "wasm32 --emit llvm-ir must succeed: {}",
        stderr_of(&out)
    );
    let ll = fs::read_to_string(p.0.join("app.ll")).expect("read app.ll");
    assert!(
        ll.contains("target triple = \"wasm32-unknown-unknown\""),
        "module IR must carry the wasm32 triple:\n{ll}"
    );
    assert!(
        ll.contains(WASM32_DATALAYOUT),
        "module IR must carry the measured wasm32 data layout:\n{ll}"
    );
}

// P5.1c-03: linking a wasm executable follows wasm-ld availability. The
// original negative assertion (clean E-NATIVE-LINKER-FAILED while wasm-ld was
// absent) was invalidated on 2026-12-09 when the user approved installing an
// llvm toolchain that bundles wasm-ld: with a wasm-capable cc the link must
// succeed and produce a wasm binary; without one it must still fail cleanly
// and leave no artifact.
#[test]
fn test_native_p51c_03_wasm32_exe_follows_toolchain_availability() {
    let p = TempProject::new("exe");
    write_c_unit(&p);
    let wasm_cc = wasm_link_cc();
    let out = run_build_maybe_cc(&p, WASM32, "exe", "app", wasm_cc.as_deref());
    if let Some(cc) = wasm_cc {
        assert!(
            out.status.success(),
            "wasm32 --emit exe must succeed with wasm-capable cc {}: {}",
            cc.display(),
            stderr_of(&out)
        );
        let bytes = fs::read(p.0.join("app")).expect("read linked wasm artifact");
        assert!(
            bytes.len() >= 8 && bytes[..8] == [0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00],
            "linked artifact must carry the wasm magic header, got {} bytes",
            bytes.len()
        );
    } else {
        assert!(
            !out.status.success(),
            "wasm32 --emit exe must fail while wasm-ld is unavailable"
        );
        let err = stderr_of(&out);
        assert!(
            err.contains("E-NATIVE-LINKER-FAILED"),
            "link failure must surface E-NATIVE-LINKER-FAILED: {err}"
        );
        assert!(
            !p.0.join("app").exists(),
            "a failed link must not leave an artifact"
        );
    }
}

// P5.1c-04: wasm64 stays outside the identity table.
#[test]
fn test_native_p51c_04_wasm64_is_not_in_the_identity_table() {
    let p = TempProject::new("w64");
    write_c_unit(&p);
    let out = run_build(&p, "wasm64-unknown-unknown", "obj", "app.o");
    assert!(
        !out.status.success(),
        "wasm64 must be refused by the identity gate"
    );
    let err = stderr_of(&out);
    assert!(
        err.contains("E-ABI-TARGET-UNSUPPORTED"),
        "refusal must surface E-ABI-TARGET-UNSUPPORTED: {err}"
    );
}

// P5.1c-05: the target gate explanation names wasm32-unknown-unknown.
#[test]
fn test_native_p51c_05_explain_names_wasm32() {
    let p = TempProject::new("expl");
    write_c_unit(&p);
    let out = run_cli(&p.0, &["--explain", "E-ABI-TARGET-UNSUPPORTED"]);
    assert!(out.status.success(), "explain must succeed");
    let text = stdout_of(&out);
    assert!(
        text.contains(WASM32),
        "--explain E-ABI-TARGET-UNSUPPORTED must name wasm32-unknown-unknown:\n{text}"
    );
}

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

fn aggregate(
    table: &mut TypeTable,
    name: &str,
    digest: &str,
    fields: Vec<(&str, TypeId, u64)>,
    size: u64,
    align: u64,
) -> TypeId {
    table.push_raw(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "minilang/0.1".to_owned(),
            file: "m.mlang".to_owned(),
            name: name.to_owned(),
            def_digest: digest.to_owned(),
        },
        fields: fields
            .into_iter()
            .map(|(fname, ty, offset)| StructFieldDef {
                name: fname.to_owned(),
                ty,
                byte_offset: offset,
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

/// S4 = struct { a: i32 } (4 bytes): small enough that SysV coerces it into
/// one i32 register chunk, so the byval pointer below is the wasm32
/// discriminator. S24 = struct { a, b, c: i64 }: 24 bytes, the classic
/// hidden-pointer shape on every target.
fn fixture_module() -> VerifiedModuleIrV2 {
    register_minilang();
    let i64_ty = TypeId(8);
    let i32_ty = TypeId(6);
    let mut table = TypeTable::new_v2();
    let s4_ty = aggregate(&mut table, "S4", "sha256:s4", vec![("a", i32_ty, 0)], 4, 4);
    let s24_ty = aggregate(
        &mut table,
        "S24",
        "sha256:s24",
        vec![("a", i64_ty, 0), ("b", i64_ty, 8), ("c", i64_ty, 16)],
        24,
        8,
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
            ImportFunc {
                symbol: "utiny_ext_put_s4".to_owned(),
                params: vec![s4_ty, i64_ty],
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
                        ty: i32_ty,
                        bits: 5,
                    },
                    InstructionV2::MakeStruct { ty: s4_ty },
                    InstructionV2::ConstInt {
                        ty: i64_ty,
                        bits: 3,
                    },
                    InstructionV2::CallExtern { import_idx: 2 },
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

fn emit_for(triple: &str) -> String {
    let vmod = fixture_module();
    let opts = CodegenOptions {
        target_triple: Some(triple.to_owned()),
        ..CodegenOptions::default()
    };
    emit_module(&vmod, &opts).expect("module emission must succeed")
}

// P5.1c-06 (superseded by P5.1h, 2026-12-09): the original claim that every
// wasm32 aggregate input crosses byval and every aggregate result returns
// through sret regardless of size was invalidated by clang probes — a
// single-field struct whose field fills one scalar slot crosses as that
// scalar (4-byte {i32} S4 becomes plain i32). Larger aggregates (S24) keep
// crossing through memory: inputs byval, results through sret.
#[test]
fn test_native_p51c_06_wasm32_aggregates_cross_byval_sret_or_scalar() {
    let ll = emit_for(WASM32);
    let needles = [
        "declare void @utiny_ext_put_s4(i32, i64)",
        "call void @utiny_ext_put_s4(i32 ",
        "declare void @utiny_ext_put_s24(ptr byval({i64, i64, i64}) align 8, i64)",
        "declare void @utiny_ext_s24(ptr sret({i64, i64, i64}) align 8, i64)",
        "call void @utiny_ext_s24(ptr sret({i64, i64, i64}) align 8 ",
    ];
    for needle in needles {
        assert!(
            ll.contains(needle),
            "wasm32 module IR is missing {needle:?}:\n{ll}"
        );
    }
    assert!(
        !ll.contains("declare void @utiny_ext_put_s4(ptr byval({i32}) align 4, i64)"),
        "wasm32 must not pass a scalarized single-field aggregate byval:\n{ll}"
    );
}
