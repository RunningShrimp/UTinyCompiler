//! Downstream `CodegenBackend` SPI contract for the sole built-in `llvm-ir`
//! backend (verified IR v2): registry, descriptor, SPI dispatch, pure-offline
//! deterministic emission, pipeline routing, driver request, toolchain emit
//! forms, CLI flags, and bitfield lowering (`SPEC-NATIVE-001` AC-NATIVE-01).

mod common;

use std::fs;
use std::path::Path;

use common::native_testkit::{
    LLVM_IR_BACKEND, NativeOutcome, NativeRun, TempProject, expect_run, is_native_object,
    native_outcome, native_request, run_binary, run_cli,
};
use utiny_backend::pipeline::{NativeBuildOptions, build_native_artifact_with_backend};
use utiny_backend::registry::BackendRegistry;
use utiny_backend::spi::{
    BackendDescriptor, CodegenBackend, CodegenOptions, CodegenOutput, EmitKind,
    native_codegen_error,
};
use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_compiler::ir::v2::{VerifiedIrV2, VerifiedModuleIrV2};
use utiny_compiler::{BuildOutcome, ProjectInput, Session};

const C11_MANIFEST: &str = "{\"language_profile\":\"c11/0.3\",\"target\":\"native\",\"files\":[\"main.c\"],\"stdlib\":true}";
const HELLO: &str = "#include <stdio.h>\nint main(void) { puts(\"hello c11\"); return 7; }\n";

fn build_c11(p: &TempProject, src: &str) -> BuildOutcome {
    p.write("main.c", src);
    p.write("project.json", C11_MANIFEST);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect("c11 frontend build must succeed")
}

fn synthetic_v2(p: &TempProject) -> VerifiedIrV2 {
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::{
        BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, TerminatorV2, TypeId, TypeTable,
        verify_ir_v2,
    };

    p.write("main.c", "int main(void) { return 0; }\n");
    p.write("project.json", C11_MANIFEST);
    let i32_ty = TypeId(6);
    let table = TypeTable::new_v2();
    let prog = ProgramIrV2 {
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:backend-spi-synthetic".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: vec![],
            results: vec![i32_ty],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 0,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        itables: vec![],
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    verify_ir_v2(prog, "synthetic/0.1").expect("synthetic verified IR v2")
}

fn vm_exit_and_stdout(outcome: &BuildOutcome) -> (i32, Vec<u8>) {
    let exec =
        common::native_oracle::run_compiled_program_native(&outcome.program, None, &[], true)
            .expect("native execution must succeed");
    let exit = match exec.values.first() {
        Some(common::native_oracle::ScalarVal::Int { bits, .. }) => *bits as i64 as i32,
        _ => exec.exit_code,
    };
    (exit, exec.stdout)
}

fn cache_opts(p: &TempProject) -> NativeBuildOptions {
    NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        ..NativeBuildOptions::default()
    }
}

fn assert_emit_unsupported<T: std::fmt::Debug>(result: Result<T, Box<Diagnostic>>) {
    assert_eq!(result.unwrap_err().code, "E-NATIVE-EMIT-UNSUPPORTED");
}

fn expect_native(outcome: NativeOutcome, tag: &str) -> NativeRun {
    let run = expect_run(outcome, tag);
    assert!(
        !run.stderr.contains("utiny runtime trap"),
        "{tag} must not fault: {}",
        run.stderr
    );
    run
}

struct TextOnlyBackend;

impl CodegenBackend for TextOnlyBackend {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            backend_id: "text-only",
            backend_family: "test",
            supported_emits: &[EmitKind::LlvmIr],
            requires_toolchain: false,
        }
    }

    fn compile_module_ir(
        &self,
        _module: &VerifiedModuleIrV2,
        _emit: EmitKind,
        _opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput> {
        Err(native_codegen_error("E-NATIVE-EMIT-UNSUPPORTED", "n/a", ""))
    }

    fn compile_program_ir(
        &self,
        _program: &VerifiedIrV2,
        _emit: EmitKind,
        _opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput> {
        Err(native_codegen_error("E-NATIVE-EMIT-UNSUPPORTED", "n/a", ""))
    }
}

// P2-4-01: the built-in registry offers only `llvm-ir`.
#[test]
fn test_backend_p2_4_01_builtin_registry_offers_llvm_ir_only() {
    let reg = BackendRegistry::builtin();
    assert_eq!(reg.backends(), ["llvm-ir"]);
    assert!(reg.get(LLVM_IR_BACKEND).is_ok());
    assert_eq!(
        reg.get("c11-emit").unwrap_err().code,
        "E-NATIVE-BACKEND-UNKNOWN"
    );
    assert_eq!(reg.get("gcc").unwrap_err().code, "E-NATIVE-BACKEND-UNKNOWN");
}

// P2-4-02: `llvm-ir` descriptor lists all supported emit forms.
#[test]
fn test_backend_p2_4_02_llvm_ir_descriptor() {
    let reg = BackendRegistry::builtin();
    let llvm = reg.get(LLVM_IR_BACKEND).expect("llvm-ir is built in");
    let d = llvm.descriptor();
    assert_eq!(d.backend_id, "llvm-ir");
    assert_eq!(d.backend_family, "llvm");
    assert_eq!(
        d.supported_emits,
        &[
            EmitKind::LlvmIr,
            EmitKind::Object,
            EmitKind::StaticLib,
            EmitKind::SharedLib,
            EmitKind::Executable,
        ]
    );
    assert!(d.requires_toolchain);
    assert_eq!(EmitKind::LlvmIr.as_str(), "llvm-ir");
    assert!(llvm.supports_emit(EmitKind::LlvmIr));
}

// P2-4-03: `llvm-ir` emits textual LLVM IR and rejects linking emit forms on the SPI.
#[test]
fn test_backend_p2_4_03_spi_dispatch() {
    let p = TempProject::new("p24-03");
    let v2 = synthetic_v2(&p);
    let llvm = BackendRegistry::builtin().get(LLVM_IR_BACKEND).unwrap();
    let opts = CodegenOptions::default();

    let ll = llvm
        .compile_program_ir(&v2, EmitKind::LlvmIr, &opts)
        .expect("llvm-ir emits .ll");
    assert_eq!(ll.backend_id, "llvm-ir");
    assert_eq!(ll.emit, EmitKind::LlvmIr);
    assert!(ll.text.contains("define i32 @main("), "{}", ll.text);

    assert_emit_unsupported(llvm.compile_program_ir(&v2, EmitKind::Executable, &opts));
}

// P2-4-04: `--emit llvm-ir` is pure offline - it works with a compiler path
// that does not exist - and emits byte-identical `.ll`.
#[test]
fn test_backend_p2_4_04_llvm_ir_emit_is_pure_offline_and_deterministic() {
    let p = TempProject::new("p24-04");
    let v2 = synthetic_v2(&p);
    let llvm = BackendRegistry::builtin().get(LLVM_IR_BACKEND).unwrap();
    let opts = NativeBuildOptions {
        cc_override: Some(Path::new("/nonexistent/utiny-no-cc").to_path_buf()),
        ..cache_opts(&p)
    };
    let (a, b) = (p.0.join("a.ll"), p.0.join("b.ll"));
    let info = build_native_artifact_with_backend(&v2, &a, EmitKind::LlvmIr, &opts, llvm.as_ref())
        .expect("emitting LLVM IR text needs no toolchain");
    assert_eq!(info.emit, EmitKind::LlvmIr);
    assert_eq!(info.artifact_path, a);
    assert!(info.toolchain_fingerprint.is_empty());
    assert!(info.runtime_archives.is_empty());
    build_native_artifact_with_backend(&v2, &b, EmitKind::LlvmIr, &opts, llvm.as_ref())
        .expect("second emission");
    let (ta, tb) = (
        fs::read_to_string(&a).unwrap(),
        fs::read_to_string(&b).unwrap(),
    );
    assert!(ta.contains("define i32 @main("));
    assert_eq!(ta, tb, "the same verified program emits byte-identical .ll");
}

// P2-4-05: a backend never receives an emit form it does not list, and an
// unknown backend id is a diagnostic before anything is compiled.
#[test]
fn test_backend_p2_4_05_pipeline_rejects_unsupported_emit_and_unknown_backend() {
    let p = TempProject::new("p24-05");
    let v2 = synthetic_v2(&p);
    let opts = cache_opts(&p);
    let out = p.0.join("x.out");
    let err = build_native_artifact_with_backend(
        &v2,
        &out,
        EmitKind::Executable,
        &opts,
        &TextOnlyBackend,
    )
    .unwrap_err();
    assert_eq!(err.code, "E-NATIVE-EMIT-UNSUPPORTED", "{err:?}");
    assert!(!out.exists(), "a rejected build publishes nothing");

    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).unwrap();
    for bad in ["gcc", "c11-emit"] {
        let Err(report) = Session::new().build_native_artifact(
            &input,
            &out,
            &native_request(bad, 0, true, &p.0.join("cache")),
        ) else {
            panic!("unknown backend `{bad}` must fail the build")
        };
        assert_eq!(report.diagnostics[0].code, "E-NATIVE-BACKEND-UNKNOWN");
        assert!(!out.exists());
    }
}

// P2-4-06: `NativeBuildRequest.backend` defaults to `llvm-ir`, and produces
// the VM's answer for the same verified program.
#[test]
fn test_backend_p2_4_06_native_request_uses_llvm_ir() {
    let p = TempProject::new("p24-06");
    let outcome = build_c11(&p, HELLO);
    assert_eq!(
        utiny_driver::artifact_io::NativeBuildRequest::default().backend,
        LLVM_IR_BACKEND
    );
    let vm = vm_exit_and_stdout(&outcome);
    assert_eq!((vm.0, vm.1), (7, b"hello c11\n".to_vec()));

    let cache = p.0.join("cache");
    let llvm = expect_native(
        native_outcome(
            &p,
            &native_request(LLVM_IR_BACKEND, 0, true, &cache),
            &p.0.join("llvm.bin"),
        ),
        "llvm-ir",
    );
    assert_eq!((llvm.exit_code, llvm.stdout), (7, b"hello c11\n".to_vec()));
}

// P2-4-07: with the host toolchain `llvm-ir` produces obj, staticlib, cdylib
// and a runnable executable.
#[test]
fn test_backend_p2_4_07_llvm_ir_toolchain_emit_forms() {
    let p = TempProject::new("p24-07");
    let v2 = synthetic_v2(&p);
    let llvm = BackendRegistry::builtin().get(LLVM_IR_BACKEND).unwrap();
    let opts = cache_opts(&p);

    let obj = p.0.join("form.o");
    let info =
        build_native_artifact_with_backend(&v2, &obj, EmitKind::Object, &opts, llvm.as_ref())
            .expect("obj");
    assert!(
        is_native_object(&fs::read(&obj).unwrap()),
        "relocatable object"
    );
    assert!(!info.llvm_ir.is_empty());

    let lib = p.0.join("form.a");
    build_native_artifact_with_backend(&v2, &lib, EmitKind::StaticLib, &opts, llvm.as_ref())
        .expect("staticlib");
    assert!(
        fs::read(&lib).unwrap().starts_with(b"!<arch>\n"),
        "ar archive"
    );

    let dylib = p.0.join("form.dylib");
    build_native_artifact_with_backend(&v2, &dylib, EmitKind::SharedLib, &opts, llvm.as_ref())
        .expect("cdylib");
    assert!(
        is_native_object(&fs::read(&dylib).unwrap()),
        "shared library"
    );

    let exe = p.0.join("form.bin");
    build_native_artifact_with_backend(&v2, &exe, EmitKind::Executable, &opts, llvm.as_ref())
        .expect("exe");
    let run = expect_native(NativeOutcome::Run(run_binary(&exe)), "llvm-ir exe");
    assert_eq!((run.exit_code, run.stdout), (0, Vec::new()));
}

// P2-4-08: the CLI accepts `--backend llvm-ir` and `--emit llvm-ir` and rejects
// removed `c11-emit` / `c11` and unknown names as usage errors.
#[test]
fn test_backend_p2_4_08_cli_backend_and_emit_flags() {
    let p = TempProject::new("p24-08");
    build_c11(&p, HELLO);
    let stderr_of = |out: &std::process::Output| String::from_utf8_lossy(&out.stderr).into_owned();

    let text = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--backend",
            "llvm-ir",
            "--emit",
            "llvm-ir",
            "--out",
            "gen.ll",
        ],
    );
    assert!(text.status.success(), "{}", stderr_of(&text));
    assert!(
        fs::read_to_string(p.0.join("gen.ll"))
            .unwrap()
            .contains("define i32 @main()")
    );

    let build = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--backend",
            "llvm-ir",
            "--opt-level",
            "2",
            "--out",
            "app",
        ],
    );
    assert!(build.status.success(), "{}", stderr_of(&build));
    let run = expect_native(
        NativeOutcome::Run(run_binary(&p.0.join("app"))),
        "cli llvm-ir exe",
    );
    assert_eq!((run.exit_code, run.stdout), (7, b"hello c11\n".to_vec()));

    for bad in [
        ["--backend", "c11-emit"],
        ["--backend", "gcc"],
        ["--backend", "c11"],
        ["--emit", "c11"],
        ["--emit", "llvm"],
    ] {
        let out = run_cli(
            &p.0,
            &[
                "build",
                "--manifest",
                "project.json",
                "--target",
                "native",
                bad[0],
                bad[1],
                "--out",
                "x",
            ],
        );
        assert!(!out.status.success(), "{bad:?} must be rejected");
        assert!(
            stderr_of(&out).contains("accepts"),
            "{bad:?}: {}",
            stderr_of(&out)
        );
    }
}

// P2-4-09: `llvm-ir` builds and runs bitfields cleanly.
#[test]
fn test_backend_p2_4_09_llvm_ir_builds_bitfields() {
    let p = TempProject::new("p24-09");
    build_c11(
        &p,
        "#include <stdlib.h>\nstruct P { unsigned x : 1; };\nint main(void) { struct P p; p.x = 0; return p.x; }\n",
    );
    let cache = p.0.join("cache");
    let run = expect_native(
        native_outcome(
            &p,
            &native_request(LLVM_IR_BACKEND, 0, true, &cache),
            &p.0.join("llvm.bin"),
        ),
        "llvm-ir on bitfield program",
    );
    assert_eq!(run.exit_code, 0);
}
