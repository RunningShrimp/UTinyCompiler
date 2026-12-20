//! r18 card 9: struct bit-fields lower to LIR byte load/store + shifts/masks.

mod common;

use common::lir_testkit::{
    TempProject, build_c11, lir_exit_and_stdout, lower_all, vm_exit_and_stdout,
};
use common::native_testkit::{C11_BACKEND, NativeOutcome, native_for};

const SRC: &str = r#"
struct flags {
    unsigned int a : 3;
    unsigned int b : 5;
    int s : 6;
    unsigned int full : 18;
};
struct mixed {
    _Bool flag : 1;
    unsigned char c : 5;
    signed char sc : 3;
    unsigned short h : 9;
    unsigned long w : 40;
};
static unsigned int read_fields(struct flags f)
{
    return f.a + (f.b << 3) + (unsigned int)(f.s + 32) + (f.full << 8);
}
static unsigned long read_mixed(struct mixed m)
{
    if (!m.flag || m.c != 29 || m.sc != -3 || m.h != 401) return 1;
    return m.w;
}
int main(void)
{
    struct flags f;
    f.a = 5;
    f.b = 17;
    f.s = -7;
    f.full = 12345;
    f.b += 2;
    if (f.a != 5 || f.b != 19 || f.s != -7) return 1;
    struct flags g = f;
    if (g.s != -7 || g.full != 12345) return 2;
    unsigned int packed = read_fields(g);
    if (packed != (5u + (19u << 3) + (25u) + (12345u << 8))) return 3;
    struct flags h = { 5, 19, -7, 12345 };
    if (h.a != 5 || h.b != 19 || h.s != -7 || h.full != 12345) return 4;
    struct mixed m = { .flag = 1, .c = 29, .sc = -3, .h = 401, .w = 0x123456789aUL };
    if (read_mixed(m) != 0x123456789aUL) return 5;
    return 0;
}
"#;

#[test]
fn bitfield_structs_run_in_vm_lir_and_c11_emit() {
    let p = TempProject::new("bitfields");
    let outcome = build_c11(&p, SRC);
    let (vm_exit, _) = vm_exit_and_stdout(&outcome);
    assert_eq!(vm_exit, 0, "VM oracle exit");
    let funcs = lower_all(&outcome);
    let (lir_exit, _) = lir_exit_and_stdout(&funcs);
    assert_eq!(lir_exit, 0, "LIR interpreter exit");
    match native_for(&p, C11_BACKEND, 0, false, "bitfields") {
        NativeOutcome::Run(run) => assert_eq!(run.exit_code, 0, "stderr={}", run.stderr),
        NativeOutcome::Failed(diag) => panic!("c11-emit failed: {} {}", diag.code, diag.message),
    }
}
