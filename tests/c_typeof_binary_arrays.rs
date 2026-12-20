//! r15 card 13: binary expressions in `typeof(...)` apply array-to-pointer
//! decay and operator result types. The kernel's `ALIGN(x, a)` macro casts
//! `(typeof(x))(a)`; for `x = real_mode_blob_end - real_mode_blob` (two
//! extern byte arrays) typeof returned `unsigned char[1]` instead of
//! `long`, so `ALIGN` failed with E-TYPE-ASSIGN `unsigned long` to
//! `unsigned char[1]`.

mod common;

use utiny_compiler::{ProjectInput, Session};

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
fn typeof_binary_decays_arrays_and_types_results() {
    let src = "\
extern unsigned char real_mode_blob[];
extern unsigned char real_mode_blob_end[];
#define __ALIGN_KERNEL_MASK(x, mask) (((x) + (mask)) & ~(mask))
#define __ALIGN_KERNEL(x, a) __ALIGN_KERNEL_MASK(x, (__typeof__(x))(a) - 1)
#define ALIGN(x, a) __ALIGN_KERNEL((x), (a))
#define PAGE_SIZE 4096
static unsigned long real_mode_size_needed(void)
{
    return ALIGN(real_mode_blob_end - real_mode_blob, PAGE_SIZE);
}
static int flag_equal(void)
{
    __typeof__(real_mode_blob == real_mode_blob_end) same = 1;
    __typeof__(real_mode_blob + 1) next = real_mode_blob + 1;
    return same && next != 0;
}
int main(void) { return (int)real_mode_size_needed() + flag_equal(); }
";
    check_clean("typeof-binary-arrays", src);
}
