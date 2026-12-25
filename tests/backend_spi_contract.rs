//! Phase 2 P2-4 red tests (1/2): the downstream `CodegenBackend` SPI contract
//! with two real backends (`llvm-ir` on verified IR v2, `c11-emit` on SSA LIR):
//! registry, descriptors, symmetric dispatch, pipeline routing, driver request
//! and CLI flags (`ADR-018` Phase 2 P2-4, `SPEC-NATIVE-001` AC-NATIVE-01).

mod common;

use std::fs;
use std::path::Path;

use common::lir_testkit::{TempProject, build_c11, lower_all, verified_v2};
use common::native_testkit::{
    C11_BACKEND, LLVM_IR_BACKEND, NativeOutcome, NativeRun, expect_run, is_native_object,
    native_outcome, native_request, run_binary, run_cli,
};
use utiny_backend::pipeline::{NativeBuildOptions, build_native_artifact_with_backend};
use utiny_backend::registry::BackendRegistry;
use utiny_backend::spi::{CodegenOptions, EmitKind, PipelineInput};
use utiny_compiler::{ProjectInput, Session};
use utiny_core::diagnostic::Diagnostic;

const HELLO: &str = "#include <stdio.h>\nint main(void) { puts(\"hello c11\"); return 7; }\n";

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

// P2-4-01: the built-in registry offers the three backends and nothing else
// (`asm-emit` joined with FEAT-F-04, the preprocess-only assembly pipeline).
#[test]
fn test_backend_p2_4_01_builtin_registry_offers_both_backends() {
    let reg = BackendRegistry::builtin();
    assert_eq!(reg.backends(), ["asm-emit", "c11-emit", "llvm-ir"]);
    assert!(reg.get(C11_BACKEND).is_ok());
    assert!(reg.get(LLVM_IR_BACKEND).is_ok());
    assert!(reg.get("asm-emit").is_ok());
    assert_eq!(reg.get("gcc").unwrap_err().code, "E-NATIVE-BACKEND-UNKNOWN");
}

// P2-4-02: `c11-emit` is a C-family backend that consumes SSA LIR and emits C11
// text or everything the host toolchain links from it.
#[test]
fn test_backend_p2_4_02_c11_descriptor_and_pipeline_input() {
    let reg = BackendRegistry::builtin();
    let c11 = reg.get(C11_BACKEND).expect("c11-emit is built in");
    let d = c11.descriptor();
    assert_eq!(d.backend_id, "c11-emit");
    assert_eq!(d.backend_family, "c11");
    assert_eq!(
        d.supported_emits,
        &[
            EmitKind::C11,
            EmitKind::Object,
            EmitKind::StaticLib,
            EmitKind::SharedLib,
            EmitKind::Executable,
        ]
    );
    assert!(d.requires_toolchain);
    assert_eq!(EmitKind::C11.as_str(), "c11");
    assert_eq!(c11.pipeline_input(), PipelineInput::Lir);
    assert!(!c11.supports_emit(EmitKind::LlvmIr));

    let llvm = reg.get(LLVM_IR_BACKEND).expect("llvm-ir is built in");
    assert_eq!(llvm.pipeline_input(), PipelineInput::VerifiedIrV2);
    assert!(!llvm.supports_emit(EmitKind::C11));
}

// P2-4-03: each backend answers the SPI for its own pipeline input and reports
// `E-NATIVE-EMIT-UNSUPPORTED` for the other's; the Phase 1 path is unchanged.
#[test]
fn test_backend_p2_4_03_spi_dispatch_is_symmetric() {
    let p = TempProject::new("p24-03");
    let outcome = build_c11(&p, HELLO);
    let funcs = lower_all(&outcome);
    let reg = BackendRegistry::builtin();
    let c11 = reg.get(C11_BACKEND).unwrap();
    let llvm = reg.get(LLVM_IR_BACKEND).unwrap();
    let opts = CodegenOptions::default();

    let out = c11
        .compile_lir(&funcs, EmitKind::C11, &opts)
        .expect("c11-emit emits C11 text from LIR");
    assert_eq!(out.backend_id, "c11-emit");
    assert_eq!(out.emit, EmitKind::C11);
    assert!(out.text.contains("int main(void)"), "{}", out.text);

    assert_emit_unsupported(c11.compile_program_ir(verified_v2(&outcome), EmitKind::C11, &opts));
    assert_emit_unsupported(llvm.compile_lir(&funcs, EmitKind::C11, &opts));
    assert_emit_unsupported(c11.compile_lir(&funcs, EmitKind::LlvmIr, &opts));
    // Object bytes come from the pipeline and the host toolchain, never from the SPI.
    assert_emit_unsupported(c11.compile_lir(&funcs, EmitKind::Object, &opts));

    let ll = llvm
        .compile_program_ir(verified_v2(&outcome), EmitKind::LlvmIr, &opts)
        .expect("llvm-ir still emits .ll");
    assert!(ll.text.contains("define i32 @main()"));
}

// P2-4-04: `--emit c11` is pure offline - it works with a compiler path that
// does not exist - and the same verified program emits byte-identical C.
#[test]
fn test_backend_p2_4_04_c11_emit_is_pure_offline_and_deterministic() {
    let p = TempProject::new("p24-04");
    let outcome = build_c11(&p, HELLO);
    let c11 = BackendRegistry::builtin().get(C11_BACKEND).unwrap();
    let opts = NativeBuildOptions {
        cc_override: Some(Path::new("/nonexistent/utiny-no-cc").to_path_buf()),
        ..cache_opts(&p)
    };
    let (a, b) = (p.0.join("a.c"), p.0.join("b.c"));
    let info = build_native_artifact_with_backend(
        verified_v2(&outcome),
        &a,
        EmitKind::C11,
        &opts,
        c11.as_ref(),
    )
    .expect("emitting C11 text needs no toolchain");
    assert_eq!(info.emit, EmitKind::C11);
    assert_eq!(info.artifact_path, a);
    assert!(info.toolchain_fingerprint.is_empty());
    assert!(info.runtime_archives.is_empty());
    assert!(
        info.zero_runtime,
        "the generated C carries its own runtime shims"
    );
    build_native_artifact_with_backend(
        verified_v2(&outcome),
        &b,
        EmitKind::C11,
        &opts,
        c11.as_ref(),
    )
    .expect("second emission");
    let (ta, tb) = (
        fs::read_to_string(&a).unwrap(),
        fs::read_to_string(&b).unwrap(),
    );
    assert!(ta.contains("int main(void)"));
    assert_eq!(ta, tb, "the same verified program emits byte-identical C");
}

// P2-4-05: a backend never receives an emit form it does not list, and an
// unknown backend id is a diagnostic before anything is lowered or compiled.
#[test]
fn test_backend_p2_4_05_pipeline_rejects_mismatched_backend_and_emit() {
    let p = TempProject::new("p24-05");
    let outcome = build_c11(&p, HELLO);
    let reg = BackendRegistry::builtin();
    let opts = cache_opts(&p);
    let out = p.0.join("x.out");
    let mismatched = [
        (reg.get(LLVM_IR_BACKEND).unwrap(), EmitKind::C11),
        (reg.get(C11_BACKEND).unwrap(), EmitKind::LlvmIr),
    ];
    for (backend, emit) in mismatched {
        let err = build_native_artifact_with_backend(
            verified_v2(&outcome),
            &out,
            emit,
            &opts,
            backend.as_ref(),
        )
        .unwrap_err();
        assert_eq!(err.code, "E-NATIVE-EMIT-UNSUPPORTED", "{err:?}");
        assert!(!out.exists(), "a rejected build publishes nothing");
    }

    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).unwrap();
    let Err(report) = Session::new().build_native_artifact(
        &input,
        &out,
        &native_request("gcc", 0, true, &p.0.join("cache")),
    ) else {
        panic!("an unknown backend fails the build")
    };
    assert_eq!(report.diagnostics[0].code, "E-NATIVE-BACKEND-UNKNOWN");
    assert!(!out.exists());
}

// P2-4-06: `NativeBuildRequest.backend` selects the backend; the default stays
// `llvm-ir`, and both produce the VM's answer for the same verified program.
#[test]
fn test_backend_p2_4_06_native_request_selects_the_backend() {
    let p = TempProject::new("p24-06");
    let outcome = build_c11(&p, HELLO);
    assert_eq!(
        utiny_driver::artifact_io::NativeBuildRequest::default().backend,
        LLVM_IR_BACKEND
    );
    let vm = common::lir_testkit::vm_exit_and_stdout(&outcome);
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
    let c11 = expect_native(
        native_outcome(
            &p,
            &native_request(C11_BACKEND, 0, true, &cache),
            &p.0.join("c11.bin"),
        ),
        "c11-emit",
    );
    assert_eq!(
        (c11.exit_code, c11.stdout.clone()),
        (7, b"hello c11\n".to_vec())
    );
    assert_eq!((c11.exit_code, c11.stdout), (llvm.exit_code, llvm.stdout));
}

// P2-4-07: with the host toolchain `c11-emit` also produces obj, staticlib,
// cdylib and a runnable executable, linking no separate runtime archive.
#[test]
fn test_backend_p2_4_07_c11_toolchain_emit_forms() {
    let p = TempProject::new("p24-07");
    let outcome = build_c11(&p, HELLO);
    let c11 = BackendRegistry::builtin().get(C11_BACKEND).unwrap();
    let opts = cache_opts(&p);

    let obj = p.0.join("form.o");
    let info = build_native_artifact_with_backend(
        verified_v2(&outcome),
        &obj,
        EmitKind::Object,
        &opts,
        c11.as_ref(),
    )
    .expect("obj");
    assert!(
        is_native_object(&fs::read(&obj).unwrap()),
        "relocatable object"
    );
    assert!(info.runtime_archives.is_empty());
    assert!(info.llvm_ir.is_empty(), "no LLVM IR is involved");

    let lib = p.0.join("form.a");
    build_native_artifact_with_backend(
        verified_v2(&outcome),
        &lib,
        EmitKind::StaticLib,
        &opts,
        c11.as_ref(),
    )
    .expect("staticlib");
    assert!(
        fs::read(&lib).unwrap().starts_with(b"!<arch>\n"),
        "ar archive"
    );

    let dylib = p.0.join("form.dylib");
    build_native_artifact_with_backend(
        verified_v2(&outcome),
        &dylib,
        EmitKind::SharedLib,
        &opts,
        c11.as_ref(),
    )
    .expect("cdylib");
    assert!(
        is_native_object(&fs::read(&dylib).unwrap()),
        "shared library"
    );

    let exe = p.0.join("form.bin");
    build_native_artifact_with_backend(
        verified_v2(&outcome),
        &exe,
        EmitKind::Executable,
        &opts,
        c11.as_ref(),
    )
    .expect("exe");
    let run = expect_native(NativeOutcome::Run(run_binary(&exe)), "c11 exe");
    assert_eq!((run.exit_code, run.stdout), (7, b"hello c11\n".to_vec()));
}

// P2-4-08: the CLI accepts `--backend llvm-ir|c11-emit` and `--emit c11`.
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
            "c11-emit",
            "--emit",
            "c11",
            "--out",
            "gen.c",
        ],
    );
    assert!(text.status.success(), "{}", stderr_of(&text));
    assert!(
        fs::read_to_string(p.0.join("gen.c"))
            .unwrap()
            .contains("int main(void)")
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
            "c11-emit",
            "--opt-level",
            "2",
            "--out",
            "app",
        ],
    );
    assert!(build.status.success(), "{}", stderr_of(&build));
    let run = expect_native(
        NativeOutcome::Run(run_binary(&p.0.join("app"))),
        "cli c11 exe",
    );
    assert_eq!((run.exit_code, run.stdout), (7, b"hello c11\n".to_vec()));

    // A pair the backend does not support is the compiler's diagnostic, not a crash.
    let mixed = run_cli(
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
            "c11",
            "--out",
            "no.c",
        ],
    );
    assert!(!mixed.status.success());
    assert!(
        stderr_of(&mixed).contains("E-NATIVE-EMIT-UNSUPPORTED"),
        "{}",
        stderr_of(&mixed)
    );
    assert!(!p.0.join("no.c").exists());

    // Unknown names stay usage errors.
    for bad in [
        ["--backend", "gcc"],
        ["--backend", "c11"],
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

// P2-4-09: a program utiny-lir cannot lower is a diagnostic (and nothing
// published) through `c11-emit`, while the Phase 1 backend still builds it:
// the coverage boundary is the LIR's, and it is reported, not crashed on.
// A mutable file-scope global is that boundary: the llvm-ir backend keeps the
// shared program-level cell, while whole-program LIR lowering only replays
// const cells (E-LIR-UNSUPPORTED-INST).
#[test]
fn test_backend_p2_4_09_unlowerable_program_is_a_diagnostic_not_a_crash() {
    let p = TempProject::new("p24-09");
    build_c11(
        &p,
        "int counter = 0;\nint bump(void) { counter = counter + 1; return counter; }\nint main(void) { return bump() == 1 ? 0 : 1; }\n",
    );
    let cache = p.0.join("cache");
    let out = p.0.join("app.bin");
    let NativeOutcome::Failed(diag) =
        native_outcome(&p, &native_request(C11_BACKEND, 0, true, &cache), &out)
    else {
        panic!("c11-emit must refuse what utiny-lir cannot lower")
    };
    assert!(diag.code.starts_with("E-LIR-UNSUPPORTED-"), "{}", diag.code);
    assert!(!out.exists(), "a refused build publishes nothing");

    let run = expect_native(
        native_outcome(
            &p,
            &native_request(LLVM_IR_BACKEND, 0, true, &cache),
            &p.0.join("llvm.bin"),
        ),
        "llvm-ir on the same program",
    );
    assert_eq!(run.exit_code, 0);
}
