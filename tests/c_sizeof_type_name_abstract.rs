//! r16 card 6: body-channel `sizeof(type-name)` and `_Alignof(type-name)`
//! must parse the full abstract declarator (array suffixes and function
//! pointers). The body parser stopped after pointer stars, so the kernel
//! `_IOR`/`_IOW` macros (`sizeof(int[1])` in the size sanity check) failed
//! with "expected symbol )" in drivers/char/random.c and other ioctl users.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

fn vm_run_in(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#,
    );
    let input = ProjectInput::from_manifest_file(p.path().join("project.json")).expect("manifest");
    let outcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("{tag} must build: {:?}", e.diagnostics));
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("{tag}: expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    exec.values
        .first()
        .expect("i32 return")
        .display_cli()
        .trim()
        .parse()
        .expect("i32")
}

#[test]
fn sizeof_and_alignof_abstract_type_names() {
    let src = "\
#define IOC(dir, type, nr, size) ((dir) << 30 | (type) << 8 | (nr) | (size) << 16)
int main(void) {
    int r = 0;
    r += (sizeof(int[1]) != sizeof(int));
    r += (sizeof(int[3]) != 3 * sizeof(int));
    r += (sizeof(void (*)(int)) != sizeof(void *));
    r += (_Alignof(int[4]) != _Alignof(int));
    unsigned int cmd = 0x80045200u;
    switch (cmd) {
    case IOC(2u, 'R', 0x00, sizeof(int)):
        r += 0;
        break;
    default:
        r += 4;
        break;
    }
    return r;
}
";
    assert_eq!(vm_run_in("sizeof-abstract", src), 0);
}

/// r16 card 15: a local fixed array sized by `sizeof(member)` expression
/// (`unsigned char comm[sizeof(me->comm)]`, kernel/sys.c prctl; also
/// ARRAY_SIZE) must fold the constant sizeof operand through the expression
/// typer, not fail in the identifier-only const branch.
#[test]
fn sizeof_member_expression_local_array_length() {
    let src = "\
struct task_struct { char comm[16]; };
int f(struct task_struct *me) {
    unsigned char comm[sizeof(me->comm)];
    comm[0] = me->comm[0];
    return sizeof(comm);
}
int main(void) { struct task_struct t = {{0}}; return f(&t) == 16 ? 0 : 1; }
";
    assert_eq!(vm_run_in("sizeof-member-array", src), 0);
}
