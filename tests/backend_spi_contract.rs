//! `utiny` backend CLI and bitfield native contract tests (`SPEC-NATIVE-001` AC-NATIVE-01).

mod common;

use std::fs;

use common::native_testkit::{
    LLVM_IR_BACKEND, NativeOutcome, NativeRun, TempProject, expect_run, native_outcome,
    native_request, run_binary, run_cli,
};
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

fn expect_native(outcome: NativeOutcome, tag: &str) -> NativeRun {
    let run = expect_run(outcome, tag);
    assert!(
        !run.stderr.contains("utiny runtime trap"),
        "{tag} must not fault: {}",
        run.stderr
    );
    run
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
