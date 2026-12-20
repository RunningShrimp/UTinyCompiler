//! r14 card 3: `__builtin_frame_address`, `__builtin_return_address` and
//! `__builtin_prefetch` (the RP17 first-error walls of 75 + 13 + 14 kernel
//! TUs: stacktrace.h:96, ftrace.h:1177, blk-mq.h:801). Every snippet was
//! checked with clang gnu11 and runs through the native c11-emit lane; the
//! VM refuses frame/return address with E-UNSUPPORTED-FEATURE.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_in(tag: &str, src: &str) -> utiny_compiler::CheckOutcome {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    Session::new().check(&manifest_in(&p, false))
}

fn native_exit(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    manifest_in(&p, false);
    p.write("main.c", src);
    let run = expect_run(native_for(&p, C11_BACKEND, 0, false, tag), tag);
    assert_eq!(
        run.stderr, "",
        "{tag}: emitted C must compile and run cleanly"
    );
    run.exit_code
}

#[test]
fn frame_and_return_address_check_and_run_natively() {
    let src = "\
unsigned long fa(void) { return (unsigned long)__builtin_frame_address(0); }
unsigned long ra(void) { return (unsigned long)__builtin_return_address(0); }
int main(void) {
    if (fa() == 0) return 1;
    if (ra() == 0) return 2;
    if ((unsigned long)__builtin_frame_address(1) == 0) return 3;
    return 0;
}
";
    let out = check_in("addr-run", src);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "check must accept the address builtins: {msgs:?}");
    assert_eq!(native_exit("addr-run", src), 0);
}

#[test]
fn emitted_c_keeps_the_clang_address_builtins() {
    let p = TempProject::new("addr-emit");
    let src = "\
unsigned long fa(void) { return (unsigned long)__builtin_frame_address(0); }
unsigned long ra(void) { return (unsigned long)__builtin_return_address(0); }
int main(void) { return (int)(fa() + ra()) & 0; }
";
    p.write("main.c", src);
    let input = manifest_in(&p, false);
    let out_c = p.path().join("emit.c");
    let req = utiny_driver::artifact_io::NativeBuildRequest {
        backend: C11_BACKEND.to_owned(),
        emit: utiny_backend::spi::EmitKind::C11,
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    };
    utiny_driver::Session::new()
        .build_native_artifact(&input, &out_c, &req)
        .unwrap_or_else(|e| panic!("c11-emit --emit c must succeed: {e:?}"));
    let text = std::fs::read_to_string(&out_c).expect("read the emitted C");
    assert!(
        text.contains("__builtin_frame_address(0)"),
        "emitted C keeps __builtin_frame_address:\n{text}"
    );
    assert!(
        text.contains("__builtin_return_address(0)"),
        "emitted C keeps __builtin_return_address:\n{text}"
    );
}

#[test]
fn prefetch_evaluates_arguments_and_runs_natively() {
    let src = "\
int main(void) {
    int x = 1;
    int calls = 0;
    int *p = &x;
    __builtin_prefetch(p);
    __builtin_prefetch(p + calls, 1, 3);
    __builtin_prefetch(&x, 0);
    return x - 1;
}
";
    let out = check_in("prefetch", src);
    assert!(
        out.ok,
        "prefetch must be accepted: {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
    assert_eq!(native_exit("prefetch", src), 0);
}

#[test]
fn address_builtin_arguments_are_validated() {
    let out = check_in(
        "addr-nonconst",
        "unsigned long f(int n) { return (unsigned long)__builtin_frame_address(n); }\nint main(void){return 0;}\n",
    );
    assert!(!out.ok, "a non-constant level must be rejected");
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E-C11-CALL-TYPE"),
        "expected E-C11-CALL-TYPE, got: {:?}",
        out.diagnostics
            .iter()
            .map(|d| d.code.clone())
            .collect::<Vec<_>>()
    );
    let out = check_in(
        "prefetch-int",
        "int main(void) { __builtin_prefetch(5); return 0; }\n",
    );
    assert!(!out.ok, "an integer prefetch address must be rejected");
}

#[test]
fn vm_reports_the_address_builtins_instead_of_panicking() {
    let p = TempProject::new("addr-vm");
    p.write(
        "main.c",
        "unsigned long fa(void) { return (unsigned long)__builtin_frame_address(0); }\nint main(void) { return (int)fa(); }\n",
    );
    let out = Session::new()
        .build(&manifest_in(&p, false))
        .unwrap_or_else(|e| panic!("the program must build: {e:?}"));
    let CompiledProgram::V2(v) = &out.program else {
        panic!("expected a V2 program");
    };
    let err = execute_v2_with_output(v, RunLimitsV2::default())
        .expect_err("the VM must refuse __builtin_frame_address");
    assert_eq!(err.code, "E-UNSUPPORTED-FEATURE");
    assert!(
        err.message.contains("frame_address") || err.message.contains("address"),
        "the message names the builtin: {}",
        err.message
    );
}
