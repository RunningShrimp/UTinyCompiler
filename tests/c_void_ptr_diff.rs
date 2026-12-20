//! r15 card 11: GNU `void * - void *` lowers the byte difference through
//! `PtrToInt` before the i64 subtraction. The frontend cast each operand to
//! `unsigned char *` and then emitted `IntOpAt Sub ty=i64` on pointer stack
//! values, which the IR verifier rejected with
//! "operand has the wrong type: expected TypeId(8) actual TypeId(...)" in
//! `skb_remcsum_process`, `fb_address_init`, `swap_ex`, compressed `memcpy`.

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
fn void_pointer_difference_lowers_through_integer_carrier() {
    let src = "\
long diff(void *a, void *b) { return a - b; }
int overlaps(void *dest, const void *src, unsigned long n)
{
    return dest > src && dest - src < n;
}
static int swap_ex(void *a, void *b, int size)
{
    int delta = b - a;
    return delta + size;
}
int main(void) { char buf[8]; return (int)(diff(&buf[1], &buf[0]) + overlaps(buf, buf, 8) + swap_ex(&buf[0], &buf[1], 0)); }
";
    check_clean("void-ptr-diff", src);
}
