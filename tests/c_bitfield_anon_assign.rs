//! r14 card 13: stores to a bit-field reached through anonymous struct/union
//! members (kernel `struct_group(priv_flags_fast, unsigned long
//! priv_flags:32; ...)` in struct net_device: `dev->priv_flags &= ...` in
//! netdevice.h:5708; `skb->slow_gro |= ...` in skbuff.h:1219). The
//! bit-field assignment path required a direct member (path len 1), fell
//! through to lower_addr_of and failed E-TYPE-BITFIELD.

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
fn struct_group_anonymous_bitfield_stores() {
    let src = "\
#define __struct_group(TAG, NAME, ATTRS, MEMBERS...) \
    union { struct { MEMBERS }; struct { MEMBERS } NAME; }
struct net_device {
    __struct_group(priv_flags_fast, priv_flags_fast, ,
        unsigned long priv_flags:32; unsigned long lltx:1; );
};
struct sk_buff { unsigned char slow_gro:1; };
static int read_flags(const struct net_device *dev) { return dev->priv_flags & 1; }
static void clear_flags(struct net_device *dev) { dev->priv_flags &= ~1UL; }
static void set_flags(struct net_device *dev) { dev->priv_flags = 5; }
static void set_gro(struct sk_buff *skb, int v) { skb->slow_gro |= !!v; }
int main(void) { return 0; }
";
    check_clean("bitfield-anon", src);
}

#[test]
fn direct_struct_bitfield_compound_store() {
    let src = "\
struct direct { unsigned a:3; unsigned b:5; };
static void bump(struct direct *d) { d->a += 1; d->b &= 7; }
int main(void) { return 0; }
";
    check_clean("bitfield-direct", src);
}
