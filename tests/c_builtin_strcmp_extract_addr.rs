//! r17 card 5: GNU `__builtin_strcmp` (kernel sched/fair.c vruntime_cmp uses
//! it on string-literal operators) and `__builtin_extract_return_addr`
//! (lib/vsprintf.c symbol_string, an identity on x86_64).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

#[test]
fn builtin_strcmp_literals_fold_like_clang() {
    let src = "\
int f(void)
{
    if (!__builtin_strcmp(\">\", \"<\")) return 1;
    if (__builtin_strcmp(\"abc\", \"abc\") != 0) return 2;
    if (__builtin_strcmp(\"a\", \"ab\") >= 0) return 3;
    if (__builtin_strcmp(\"b\", \"a\") <= 0) return 4;
    return 0;
}
int main(void) { return f(); }
";
    check_clean("builtin-strcmp", src);
}

#[test]
fn builtin_strcmp_and_extract_return_addr_run_in_the_vm() {
    let p = TempProject::new("builtin-strcmp-vm");
    p.write(
        "main.c",
        "\
int f(void)
{
    if (!__builtin_strcmp(\">\", \"<\")) return 1;
    if (__builtin_strcmp(\"abc\", \"abc\") != 0) return 2;
    if (__builtin_strcmp(\"a\", \"ab\") >= 0) return 3;
    if (__builtin_strcmp(\"b\", \"a\") <= 0) return 4;
    return 0;
}
static void *id(void *p) { return __builtin_extract_return_addr(p); }
int main(void)
{
    int x;
    int r = f();
    if (r)
        return r;
    return id(&x) == &x ? 0 : 5;
}
",
    );
    let outcome = Session::new().build(&manifest_in(&p)).expect("must build");
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    let ret = match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => -1,
    };
    assert_eq!(ret, 0, "VM return marks the first wrong builtin result");
}
