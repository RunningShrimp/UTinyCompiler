//! r14 card 2: designated-initializer member lookup through anonymous
//! struct/union members (C11 6.7.2.1p13) and chained designator paths
//! (`.a.b`, `[i].x`, `[i][j]`). The kernel shapes: IRQ_WORK_INIT `.node =
//! { .u_flags = ... }` (anonymous union inside __call_single_node), sockptr_t
//! `(sp_t){ .kernel = p, .is_kernel = true }`, struct iov_iter `.ubuf`, and
//! `filter.h` `.v6.saddr = ...`. Every snippet was checked with clang gnu11.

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
fn anonymous_member_designated_initializers() {
    let globals = "\
struct A { union { int x; long y; }; int z; };
struct node { struct { int a; int b; }; };
struct A a1 = { .x = 1 };
struct A a2 = { .y = 2, .z = 3 };
struct node n1 = { .a = 4, .b = 5 };
struct node n2 = { .b = 6, .a = 7 };
typedef struct { union { void *kernel; void *user; }; _Bool is_kernel; } sp_t;
sp_t K(void *p) { return (sp_t) { .kernel = p, .is_kernel = 1 }; }
int main(void) { return 0; }
";
    check_clean("anon-desig-globals", globals);
    let src = "\
struct A { union { int x; long y; }; int z; };
struct node { struct { int a; int b; }; };
typedef struct { union { void *kernel; void *user; }; _Bool is_kernel; } sp_t;
int main(void) {
    struct A a1 = { .x = 1 };
    struct A a2 = { .y = 2, .z = 3 };
    struct node n1 = { .a = 4, .b = 5 };
    struct node n2 = { .b = 6, .a = 7 };
    int v = 9;
    sp_t s = (sp_t) { .kernel = &v, .is_kernel = 1 };
    if (a1.x != 1 || a2.z != 3 || (int)a2.y != 2) return 1;
    if (n1.a != 4 || n1.b != 5 || n2.a != 7 || n2.b != 6) return 2;
    if (s.kernel != &v || !s.is_kernel) return 3;
    return 0;
}
";
    check_clean("anon-desig", src);
    assert_eq!(native_exit("anon-desig", src), 0);
}

#[test]
fn chained_designators_through_anonymous_union() {
    let src = "\
struct ipv6 { int saddr; int daddr; };
struct ctx { union { struct ipv6 v6; struct { int saddr; int daddr; } v4; }; int family; };
int main(void) {
    struct ctx c = { .family = 2, .v6.saddr = 7, .v6.daddr = 8 };
    struct ctx d = { .v6.saddr = 1, .v6.daddr = 2, .family = 3 };
    if (c.v6.saddr != 7 || c.v6.daddr != 8 || c.family != 2) return 1;
    if (d.v6.saddr != 1 || d.v6.daddr != 2 || d.family != 3) return 2;
    return 0;
}
";
    check_clean("chain-anon", src);
    assert_eq!(native_exit("chain-anon", src), 0);
}

#[test]
fn nested_and_array_designator_paths() {
    let globals = "\
struct P { int x; int y; };
int m[2][2] = { [1][0] = 5, [1][1] = 6 };
struct P arr[3] = { [1].x = 1, [1].y = 2, [2] = { .y = 4 } };
int seq[4] = { 1, 2, [3] = 9 };
int main(void) { return 0; }
";
    check_clean("array-paths-globals", globals);
    let src = "\
struct P { int x; int y; };
int main(void) {
    int m[2][2] = { [1][0] = 5, [1][1] = 6 };
    struct P arr[3] = { [1].x = 1, [1].y = 2, [2] = { .y = 4 } };
    int seq[4] = { 1, 2, [3] = 9 };
    if (m[0][0] != 0 || m[1][0] != 5 || m[1][1] != 6) return 1;
    if (arr[0].x != 0 || arr[1].x != 1 || arr[1].y != 2 || arr[2].x != 0 || arr[2].y != 4) return 2;
    if (seq[0] != 1 || seq[1] != 2 || seq[2] != 0 || seq[3] != 9) return 3;
    return 0;
}
";
    check_clean("array-paths", src);
    assert_eq!(native_exit("array-paths", src), 0);
}
