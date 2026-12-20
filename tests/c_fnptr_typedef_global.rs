//! r16 card 21: `extern fn_ptr_typedef name;` (serial8250_isa_config in
//! drivers/tty/serial/8250/8250.h) is a global function-pointer OBJECT, not
//! a function-type tentative declaration. The variable path keyed only on
//! C11Type::FuncPtr, so the global was entered in fn_signatures instead of
//! globals and assignment to it failed with unknown local.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

#[test]
fn function_pointer_typedef_object_is_a_global_variable() {
    let src = "\
typedef void (*config_fn)(int);
config_fn config_hook;
static int total;
static void impl(int v) { total += v; }
static void install(config_fn fn) { config_hook = fn; }
int main(void) {
    install(impl);
    config_hook(5);
    return total == 5 ? 0 : 1;
}
";
    let p = TempProject::new("fnptr-typedef-global");
    p.write("main.c", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#,
    );
    let input = ProjectInput::from_manifest_file(p.path().join("project.json")).expect("manifest");
    let outcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("fnptr typedef global build failed: {:?}", e.diagnostics));
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    let rc: i32 = exec
        .values
        .first()
        .expect("i32 return")
        .display_cli()
        .trim()
        .parse()
        .expect("i32");
    assert_eq!(rc, 0);
}
