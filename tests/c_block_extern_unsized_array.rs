//! r14 card 7: a block-scope `extern char arr[];` redeclaration denotes the
//! same object as a file-scope declaration of that array (C11 6.2.2p4,
//! 6.2.7). File-scope unsized externs store the length-1 placeholder while
//! body declarations parse `IncompleteArray`, so equality rejected the
//! kernel's `include/linux/mm.h:4169` `extern char __init_begin[],
//! __init_end[];` with E-C11-DECLARATION conflicting types.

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
fn block_extern_aliases_file_scope_array() {
    let src = "\
extern const char marker[];
const char marker[4] = \"abc\";
int main(void) {
    extern const char marker[];
    return (marker[0] == 'a' && marker[1] == 'b' && marker[2] == 'c') ? 0 : 1;
}
";
    check_clean("block-extern-array", src);
    assert_eq!(native_exit("block-extern-array", src), 0);
}

#[test]
fn block_extern_incomplete_array_kernel_shape() {
    let src = "\
extern char __init_begin[], __init_end[];
static int f(void) {
    extern char __init_begin[], __init_end[];
    return __init_begin != __init_end;
}
int main(void) { return f(); }
";
    check_clean("block-extern-kernel", src);
}
