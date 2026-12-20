//! r14 card 4c: an enum used as a pointer/array subscript or pointer-arithmetic
//! index (the kernel's `pid_has_task`: `&pid->tasks[type]`, `h->vals[k]`).
//! The enum value is lowered as the `UnwrapNamed` wrapper type; the IR
//! verifier's `pop_any_int` for PtrAddAt requires an integer TypeId, so the
//! index must be unwrapped to the enum's underlying integer first (as the
//! array-value subscript path already did).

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
fn enum_subscript_and_pointer_arithmetic_indices_run() {
    let src = "\
enum kind { K0, K1, K2, K3 };
struct holder { int vals[4]; };
static int get_value(struct holder *h, enum kind k) { return h->vals[k]; }
static int *addr_of(struct holder *h, enum kind k) { return &h->vals[k]; }
static int sum_enum(enum kind a, enum kind b) {
    int arr[5] = { 1, 2, 3, 4, 5 };
    return arr[a] + arr[b];
}
static int ptr_add(enum kind k) {
    int arr[5] = { 10, 20, 30, 40, 50 };
    int *p = arr + k;
    return *p + *(k + arr) + *(2 + arr);
}
int main(void) {
    struct holder h = { { 10, 20, 30, 40 } };
    if (get_value(&h, K2) != 30) return 1;
    int *p = addr_of(&h, K1);
    if (*p != 20) return 2;
    if (sum_enum(K1, K2) != 5) return 3;
    if (ptr_add(K2) != 90) return 4;
    return 0;
}
";
    check_clean("enum-idx", src);
    assert_eq!(native_exit("enum-idx", src), 0);
}
