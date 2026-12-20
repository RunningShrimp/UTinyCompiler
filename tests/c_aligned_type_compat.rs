//! r15 card 6: GNU `__attribute__((aligned(N)))` on a typedef changes a
//! type's alignment, not its identity. Kernel shapes such as
//! `typedef struct vring_avail __attribute__((aligned(2))) vring_avail_t;`
//! (field `vring_avail_t *avail` assigned from `(struct vring_avail *)`) and
//! `unsigned char ha[32] __aligned(8)` (array member decaying to a pointer)
//! failed with "cannot convert struct vring_avail* to struct vring_avail*"
//! and "cannot convert unsigned char[32] to const void*" because
//! compatibility and array-decay checks did not strip `Aligned`.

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

/// r16 card 3: pointer arithmetic on an aligned array member must decay
/// through the Aligned wrapper once. Before the fix `lower_expr_decayed`
/// missed `strip_aligned`, fell through to `lower_expr` and evaluated the
/// member twice, leaving the first pointer on the IR stack (E-IR-SHAPE in
/// sock_skb_set_dropcount via SOCK_SKB_CB(skb)->dropcount with
/// `char cb[48] __aligned(8)`).
#[test]
fn aligned_array_member_pointer_arithmetic_decays_once() {
    let src = "\
struct packet { unsigned char bytes[8] __attribute__((aligned(8))); };
int sums(const unsigned char *p, unsigned long n);
int shifted(struct packet *p) {
    const unsigned char *q = p->bytes + 4;
    return sums(q, 4);
}
int main(void) { return 0; }
";
    check_clean("aligned-array-arith", src);
}

/// r16 card 12: a local fixed array whose length is `sizeof(expr) * N` and
/// carries a trailing aligned attribute (lib/vsprintf.c num_to_str:
/// `char tmp[sizeof(num) * 3] __aligned(2);`) is not a VLA: the VLA probe
/// must fold sizeof(expr) so the declarator-tail attribute is consumed.
#[test]
fn local_sizeof_array_with_trailing_aligned_attribute() {
    let src = "\
int f(int n) {
    int tmp[sizeof(n) * 3] __attribute__((aligned(2)));
    tmp[0] = 1;
    return tmp[0];
}
int main(void) { return f(3) - 1; }
";
    check_clean("sizeof-array-aligned", src);
}

/// r16 card 14: typeof subscripting an aligned array member unwraps Aligned
/// before element lookup (8250_pci / serial headers).
#[test]
fn typeof_subscript_of_aligned_array_member() {
    let src = "\
struct S { int a[4] __attribute__((aligned(8))); };
int main(void) {
    struct S s = {{0}};
    typeof(s.a[0]) x = 1;
    return x - 1;
}
";
    check_clean("typeof-aligned-subscript", src);
}

#[test]
fn aligned_and_plain_struct_pointers_are_compatible() {
    let src = "\
struct ring_avail { short flags; short idx; short ring[1]; };
typedef struct ring_avail __attribute__((aligned(2))) ring_avail_t;
struct ring { unsigned int num; ring_avail_t *avail; };
static struct ring_avail *plain = 0;
int use_aligned(struct ring *vr, void *p) {
    vr->avail = (struct ring_avail *)p;
    plain = vr->avail;
    return plain == vr->avail;
}
int read_ring(struct ring *vr) {
    return vr->avail->ring[0];
}
int main(void) { return 0; }
";
    check_clean("aligned-pointer-compat", src);
}

#[test]
fn aligned_aggregate_and_array_member_types_compatible() {
    let src = "\
struct payload { int x; };
typedef struct payload __attribute__((aligned(8))) payload_t;
struct packet {
    unsigned char bytes[8] __attribute__((aligned(8)));
    payload_t value;
};
int sums(const unsigned char *p, unsigned long n);
int call(struct packet *p) {
    const unsigned char *q = p->bytes;
    unsigned long n = sizeof(p->bytes);
    struct payload v = p->value;
    return sums(q, n) + v.x + q[0];
}
int main(void) { return 0; }
";
    check_clean("aligned-aggregate-array", src);
}
