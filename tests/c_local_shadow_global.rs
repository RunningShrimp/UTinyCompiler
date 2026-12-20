//! r16 card 20: a block-scope local may shadow a file-scope variable
//! (C11 6.2.1p4, different scopes). The duplicate-declaration check treated
//! the global binding surfaced in the function's root scope as a same-scope
//! duplicate, so arch/x86/include/asm/page_64.h's `unsigned long y` collided
//! with a TU's `static double __initdata y` (arch/x86/kernel/fpu/bugs.c).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

#[test]
fn local_variable_may_shadow_file_scope_global() {
    let src = "\
static int y = 7;
static int __phys_nodebug(unsigned long x)
{
    unsigned long y = x - 4;
    return (int)(y + (x > y ? 1 : 0));
}
int main(void) {
    if (y != 7) return 1;
    return __phys_nodebug(10) == 7 ? 0 : 2;
}
";
    let p = TempProject::new("local-shadow-global");
    p.write("main.c", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#,
    );
    let input = ProjectInput::from_manifest_file(p.path().join("project.json")).expect("manifest");
    let outcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("shadowing build failed: {:?}", e.diagnostics));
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
