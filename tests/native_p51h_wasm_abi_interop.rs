//! ADR-018 Phase 5 P5.1h red tests: wasm32 small-aggregate ABI interop.
//! The 2026-12-09 clang 23.1.5 wasm32 probe measured that aggregates of
//! 4 bytes or fewer cross a call site directly as an i32 scalar (both in
//! parameter position and in return position), while anything larger than
//! four bytes crosses as a byval pointer (parameters) or a hidden sret
//! pointer (results) with alignment 4. The P5.1c wasm32 route sent every
//! aggregate through byval/sret regardless of size, which mismatches real
//! clang-C providers on the smallest aggregates: a utiny consumer linked
//! against a clang provider would read garbage through the scalar the
//! provider actually returns. These tests pin the measured scalar shape.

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
            "utiny-p51h-{tag}-{}-{}",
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

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Returns the clang that ships wasm-ld, or None when no wasm-capable
/// toolchain is installed (tests then skip instead of failing).
fn wasm_link_cc() -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = Vec::new();
    let _ = candidates;
    if let Ok(env_cc) = std::env::var("UTINY_CC") {
        let p = PathBuf::from(env_cc);
        if ships_wasm_ld(&p) {
            return Some(p);
        }
    }
    let brew = PathBuf::from("/opt/homebrew/opt/llvm/bin/clang");
    if ships_wasm_ld(&brew) {
        return Some(brew);
    }
    None
}

fn ships_wasm_ld(cc: &Path) -> bool {
    if !cc.is_file() {
        return false;
    }
    let dir = cc.parent().expect("clang parent");
    if dir.join("wasm-ld").is_file() {
        return true;
    }
    let lib_dir = dir.parent().expect("llvm prefix");
    let clang_bins = lib_dir.join("lib").join("clang");
    if let Ok(entries) = fs::read_dir(&clang_bins) {
        for entry in entries.flatten() {
            if entry.path().join("bin").join("wasm-ld").is_file() {
                return true;
            }
        }
    }
    false
}

fn register_minilang() {
    register_profile_descriptor(ProfileDescriptor {
        profile: "minilang/0.1".to_owned(),
        language_family: "minilang".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        ir_version: IrVersion::V2,
        supports_workspace_manifest: true,
        allow_inserted_lex_spans: true,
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

/// Hand-built module carrying the four discriminators:
/// - utiny_ext_sum4 takes S4 (4 bytes) by value: parameter role.
/// - utiny_ext_mk4 returns S4 by value: return role.
/// - utiny_ext_put_s12 takes S12 (12 bytes) by value: must stay byval.
/// - utiny_ext_s24 returns S24 (24 bytes) by value: must stay sret.
fn fixture_module() -> VerifiedModuleIrV2 {
    register_minilang();
    let i64_ty = TypeId(8);
    let i32_ty = TypeId(6);
    let mut table = TypeTable::new_v2();
    let s4_ty = aggregate(&mut table, "S4", "sha256:s4", vec![("a", i32_ty, 0)], 4, 4);
    let s12_ty = aggregate(
        &mut table,
        "S12",
        "sha256:s12",
        vec![("a", i32_ty, 0), ("b", i32_ty, 4), ("c", i32_ty, 8)],
        12,
        4,
    );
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
                symbol: "utiny_ext_sum4".to_owned(),
                params: vec![s4_ty],
                results: vec![i32_ty],
                source: span(),
            },
            ImportFunc {
                symbol: "utiny_ext_mk4".to_owned(),
                params: vec![],
                results: vec![s4_ty],
                source: span(),
            },
            ImportFunc {
                symbol: "utiny_ext_put_s12".to_owned(),
                params: vec![s12_ty, i64_ty],
                results: vec![],
                source: span(),
            },
            ImportFunc {
                symbol: "utiny_ext_s24".to_owned(),
                params: vec![i64_ty],
                results: vec![s24_ty],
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
                        ty: i32_ty,
                        bits: 5,
                    },
                    InstructionV2::MakeStruct { ty: s4_ty },
                    InstructionV2::CallExtern { import_idx: 0 },
                    InstructionV2::Drop,
                    InstructionV2::CallExtern { import_idx: 1 },
                    InstructionV2::Drop,
                    InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 1,
                    },
                    InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 2,
                    },
                    InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 3,
                    },
                    InstructionV2::MakeStruct { ty: s12_ty },
                    InstructionV2::ConstInt {
                        ty: i64_ty,
                        bits: 9,
                    },
                    InstructionV2::CallExtern { import_idx: 2 },
                    InstructionV2::ConstInt {
                        ty: i64_ty,
                        bits: 4,
                    },
                    InstructionV2::CallExtern { import_idx: 3 },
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

fn emit_wasm32() -> String {
    let vmod = fixture_module();
    let opts = CodegenOptions {
        target_triple: Some(WASM32.to_owned()),
        ..CodegenOptions::default()
    };
    emit_module(&vmod, &opts).expect("module emission must succeed")
}

#[test]
fn test_native_p51h_01_four_byte_aggregate_params_cross_as_i32() {
    let ll = emit_wasm32();
    let needle_decl = "declare i32 @utiny_ext_sum4(i32)";
    assert!(
        ll.contains(needle_decl),
        "a 4-byte aggregate parameter must cross as a bare i32 on wasm32:\n{ll}"
    );
    let needle_call = "call i32 @utiny_ext_sum4(i32 ";
    assert!(
        ll.contains(needle_call),
        "the call site must pass the 4-byte aggregate as i32:\n{ll}"
    );
}

#[test]
fn test_native_p51h_02_four_byte_aggregate_results_return_as_i32() {
    let ll = emit_wasm32();
    let needle = "declare i32 @utiny_ext_mk4()";
    assert!(
        ll.contains(needle),
        "a 4-byte aggregate result must return as i32 without a hidden sret pointer:\n{ll}"
    );
}

#[test]
fn test_native_p51h_03_larger_aggregates_keep_byval_and_sret() {
    let ll = emit_wasm32();
    let needles = [
        "declare void @utiny_ext_put_s12(ptr byval({i32, i32, i32}) align 4, i64)",
        "declare void @utiny_ext_s24(ptr sret({i64, i64, i64}) align 8, i64)",
    ];
    for needle in needles {
        assert!(
            ll.contains(needle),
            "aggregates larger than 4 bytes must keep the measured byval/sret shape:\n{ll}"
        );
    }
}

const PROVIDER_C: &str = "struct S4 { int x; };\nstruct S4 mk4(void) { struct S4 s; s.x = 1; return s; }\nint sum4(struct S4 s) { return s.x; }\n";
const CONSUMER_C: &str = "struct S4 { int x; };\nstruct S4 mk4(void);\nint sum4(struct S4 s);\nint main(void) { struct S4 s = mk4(); return sum4(s) + s.x; }\n";
const INTEROP_NODE: &str = "const fs=require(\"fs\");const w=new WebAssembly.Module(fs.readFileSync(process.argv[1]));const i=new WebAssembly.Instance(w,{});console.log(i.exports.main());";

/// The true differential: a clang-compiled provider linked against a utiny
/// consumer must round-trip the 4-byte aggregate through the scalar shape
/// both sides agree on. Skipped when no wasm-capable toolchain is installed.
#[test]
fn test_native_p51h_04_clang_provider_interop_round_trips_small_aggregate() {
    let Some(cc) = wasm_link_cc() else {
        eprintln!("skip: no wasm-capable clang (wasm-ld) installed");
        return;
    };
    let cc_str = cc.to_str().expect("cc path");
    let p = TempProject::new("interop");
    p.write("main.c", CONSUMER_C);
    p.write("provider.c", PROVIDER_C);
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
    let consumer_o = p.path().join("consumer.o");
    let provider_o = p.path().join("provider.o");
    let out_wasm = p.path().join("out.wasm");

    let cc_out = Command::new(&cc)
        .args(["--target=wasm32-unknown-unknown", "-c", "provider.c", "-o"])
        .arg(&provider_o)
        .current_dir(p.path())
        .output()
        .expect("spawn clang provider compile");
    assert!(
        cc_out.status.success(),
        "clang provider compile failed: {}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let build = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            WASM32,
            "--cc",
            cc_str,
            "--emit",
            "obj",
            "--out",
            consumer_o.to_str().expect("consumer path"),
        ],
    );
    assert!(
        build.status.success(),
        "utiny consumer obj build failed: {}{}",
        stdout_of(&build),
        stderr_of(&build)
    );

    let link = Command::new(&cc)
        .args([
            "--target=wasm32-unknown-unknown",
            "-nostdlib",
            "-Wl,--no-entry",
            "-Wl,--export-all",
        ])
        .arg(&consumer_o)
        .arg(&provider_o)
        .arg("-o")
        .arg(&out_wasm)
        .output()
        .expect("spawn final wasm link");
    assert!(
        link.status.success(),
        "final wasm link failed: {}",
        String::from_utf8_lossy(&link.stderr)
    );

    let node_out = Command::new("node")
        .arg("-e")
        .arg(INTEROP_NODE)
        .arg(&out_wasm)
        .output()
        .expect("spawn node");
    let got = stdout_of(&node_out);
    assert!(
        node_out.status.success() && got.trim() == "2",
        "interop must return 2 (mk4().x=1 plus sum4=1), got {got:?} stderr={}",
        stderr_of(&node_out)
    );
}
