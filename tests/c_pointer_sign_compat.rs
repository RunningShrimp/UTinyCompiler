//! r14 card 12: the kernel builds with `-Wno-pointer-sign`, so conversions
//! between pointers to same-width integer types differing only in signedness
//! (`unsigned long *` -> `long *`, `int *` -> `unsigned int *`) are accepted
//! like clang with that flag (unwind_deferred.h:47 atomic_long_try_cmpxchg,
//! arch/x86/include/asm/amd/node.h:53). Different-width pointer targets and
//! const-discarding conversions stay errors.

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

fn diagnostics(tag: &str, src: &str) -> Vec<String> {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    out.diagnostics.iter().map(|d| d.code.clone()).collect()
}

#[test]
fn pointer_sign_only_conversions_are_accepted() {
    let src = "\
static int try_long(unsigned long *v, long *old, unsigned long nv) {
    if ((unsigned long)*old != *v) return 0;
    *v = nv;
    *old = (long)nv;
    return 1;
}
static int use_uint(unsigned int *p) { return (int)(*p & 7u); }
int main(void) {
    unsigned long bits = 1;
    unsigned long v = 1;
    if (!try_long(&v, &bits, 5)) return 1;
    if (bits != 5) return 2;
    int x = 9;
    if (use_uint(&x) != 1) return 3;
    return 0;
}
";
    check_clean("ptr-sign", src);
    assert_eq!(native_exit("ptr-sign", src), 0);
}

#[test]
fn pointer_sign_negative_cases_stay_errors() {
    let width =
        "static int f(long *p) { return (int)*p; } int main(void) { int x = 1; return f(&x); }";
    assert!(
        diagnostics("ptr-width", width)
            .iter()
            .any(|c| c == "E-TYPE-ASSIGN"),
        "int* -> long* must stay E-TYPE-ASSIGN"
    );
    let qual =
        "static int f(int *p) { return *p; } int main(void) { const int x = 1; return f(&x); }";
    assert!(
        diagnostics("ptr-const", qual)
            .iter()
            .any(|c| c == "E-TYPE-QUALIFIER-DISCARD"),
        "const int* -> int* must stay E-TYPE-QUALIFIER-DISCARD"
    );
}
