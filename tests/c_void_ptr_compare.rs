//! r14 card 4b: relational comparison of `void *` pointers (the kernel's
//! range.h `memory_contains(base, size, addr)`: `addr >= base && addr <
//! base + size`). The frontend's implicit `void *` IR type has
//! `allow_arithmetic = false`, so the IR verifier rejected `<`/`>=` on void
//! pointers with E-IR-PTR-ARITH once the surrounding TU passed the frontend
//! (exposed by the int128 lowering in arch/x86/kernel/hpet.o and
//! arch/x86/kernel/bootflag.o). Ordering comparisons now cast void pointers
//! to the same-qualified `unsigned char *` comparison type.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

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

fn native_exit(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    manifest_in(&p);
    p.write("main.c", src);
    let run = expect_run(native_for(&p, C11_BACKEND, 0, false, tag), tag);
    assert_eq!(
        run.stderr, "",
        "{tag}: emitted C must compile and run cleanly"
    );
    run.exit_code
}

#[test]
fn void_pointer_relational_comparison_runs() {
    let src = "\
static int in_range(void *base, unsigned long size, void *p) {
    return (p >= base) && (p < (void *)((char *)base + size));
}
static int ge(void *a, void *b) { return a >= b; }
static int lt(const void *a, const void *b) { return a < b; }
int main(void) {
    unsigned char buf[16];
    void *b = buf;
    if (!in_range(b, 16, (void *)(buf + 3))) return 1;
    if (in_range(b, 16, (void *)(buf + 16))) return 2;
    if (!in_range(b, 16, (void *)(buf + 0))) return 3;
    if (in_range(b, 8, (void *)(buf + 8))) return 4;
    if (!ge((void *)(buf + 4), (void *)(buf + 2))) return 5;
    if (ge((void *)(buf + 2), (void *)(buf + 4))) return 6;
    if (!lt((const void *)(buf + 1), (const void *)(buf + 9))) return 7;
    return 0;
}
";
    check_clean("void-cmp", src);
    assert_eq!(native_exit("void-cmp", src), 0);
}
