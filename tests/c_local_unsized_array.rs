//! r18 card 11: block-scope unsized arrays complete their outer length from
//! the initializer even after trailing attributes, multiple dimensions and
//! function-pointer element declarators.

mod common;

use common::lir_testkit::{TempProject, build_c11, vm_exit_and_stdout};

const SRC: &str = r#"
struct item { int v; };
static int plus1(int x) { return x + 1; }
static int plus2(int x) { return x + 2; }
static int (*const file_dispatch[])(int) = { plus1, plus2 };

static int boot_like(void)
{
    static const unsigned long gdt[] __attribute__((aligned(16))) = {
        [1] = 0x1234UL,
        [3] = 0x5678UL,
    };
    return (int)(gdt[1] + gdt[3]);
}

static int struct_like(void)
{
    static struct item __attribute__((used)) items[] = {
        { 10 }, { 20 }, { 30 },
    };
    return items[0].v + items[1].v + items[2].v;
}

static int grid_like(int i, int j)
{
    static unsigned char p[][2] = {
        { 16, 14 }, { 16, 13 }, { 15, 17 },
    };
    return p[i][j];
}

static int dispatch_like(int x)
{
    static int (*dispatch[])(int) = { plus1, plus2 };
    return dispatch[x & 1](x);
}

int main(void)
{
    if (boot_like() != (int)(0x1234UL + 0x5678UL)) return 1;
    if (struct_like() != 60) return 2;
    if (grid_like(2, 1) != 17) return 3;
    if (dispatch_like(4) != 5 || dispatch_like(5) != 7) return 4;
    if (file_dispatch[0](10) != 11 || file_dispatch[1](10) != 12) return 5;
    return 0;
}
"#;

#[test]
fn local_unsized_arrays_complete_from_initializer() {
    let p = TempProject::new("local-unsized");
    let outcome = build_c11(&p, SRC);
    let (exit, _) = vm_exit_and_stdout(&outcome);
    assert_eq!(exit, 0, "VM exit");
}
