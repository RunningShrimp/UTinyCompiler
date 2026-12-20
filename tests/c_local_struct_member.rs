//! r14 card 5: a plain (never `&`-taken) local struct whose array member
//! decays to a pointer (the kernel's vma_flags_t in include/linux/mm.h:
//! `vma_flags_t dst; unsigned long *bitmap_dst = dst.__vma_flags;`, 126
//! RP17 first-error TUs, 464 containing). The local must live in a stack
//! cell so its member has an address; `collect_addressed_names` now marks
//! the base of a `.` member access, and the memory path covers bit-field
//! stores and array decay (W9L-C1 / W9M-1 fixes).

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
fn plain_local_struct_array_member_decays_and_stores() {
    let src = "\
typedef struct { unsigned long f[1]; } flags_t;
static unsigned long get(const flags_t *src) {
    flags_t dst;
    unsigned long *p = dst.f;
    *p = src->f[0] & 3UL;
    return dst.f[0];
}
int main(void) {
    flags_t s;
    s.f[0] = 7;
    if (get(&s) != 3) return 1;
    return 0;
}
";
    check_clean("struct-cell", src);
    assert_eq!(native_exit("struct-cell", src), 0);
}

#[test]
fn local_struct_bitfields_and_member_reads_still_work() {
    let src = "\
struct bits { unsigned a : 3; unsigned b : 5; int arr[2]; };
static int use(void) {
    struct bits v;
    v.a = 5;
    v.b = 17;
    v.arr[0] = 4;
    v.arr[1] = 6;
    int *p = v.arr;
    int pick = (v.a == 5) ? v.arr[1] : v.arr[0];
    return (v.a + v.b) + *p + pick;
}
int main(void) { return use() - (22 + 4 + 6); }
";
    // c11-emit/LIR still refuses bit-field struct fields, so this stays a
    // frontend check: lowering the bit-field store needs the local cell.
    check_clean("struct-cell-bits", src);
}

#[test]
fn local_struct_member_reads_writes_and_array_decay_run() {
    let src = "\
struct pair { int x; long arr[2]; };
static long use(int seed) {
    struct pair v;
    v.x = seed;
    v.arr[0] = (long)seed + 1;
    v.arr[1] = v.arr[0] * 2;
    long *p = v.arr;
    return v.x + *p + p[1] + v.arr[0];
}
int main(void) {
    if (use(5) != 29) return 1;
    return 0;
}
";
    check_clean("struct-cell-reads", src);
    assert_eq!(native_exit("struct-cell-reads", src), 0);
}
