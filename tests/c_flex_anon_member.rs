//! r17 card 6: flexible array members declared inside an anonymous struct
//! inside a union (`DECLARE_FLEX_ARRAY` in struct bpf_prog / dev_pagemap)
//! must resolve through `->` like a direct flexible array member.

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
fn flex_array_in_anonymous_union_member_through_arrow() {
    let src = "\
struct range { unsigned long start; unsigned long end; };
struct dev_pagemap {
    int nr_range;
    union {
        struct range range;
        struct { struct { } __empty_ranges; struct range ranges[]; };
    };
};
unsigned long f(struct dev_pagemap *pgmap)
{
    return pgmap->ranges[pgmap->nr_range].start + pgmap->ranges[0].end;
}
int main(void) { return 0; }
";
    check_clean("flex-anon-union", src);
}

#[test]
fn two_flex_arrays_in_anonymous_union_members() {
    let src = "\
struct bpf_insn { unsigned char code; };
struct sock_filter { unsigned short code; };
struct bpf_prog {
    unsigned int len;
    union {
        struct { struct { } __empty_insns; struct sock_filter insns[]; };
        struct { struct { } __empty_insnsi; struct bpf_insn insnsi[]; };
    };
};
unsigned int run(struct bpf_prog *prog)
{
    return prog->insnsi[0].code + prog->insns[0].code + prog->len;
}
int main(void) { return 0; }
";
    check_clean("flex-anon-two", src);
}
