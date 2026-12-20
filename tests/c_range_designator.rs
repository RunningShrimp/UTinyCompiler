//! r15 card 9: GNU array range designators `[lo ... hi] = value` (including
//! expressions in the bounds) initialize every element in the inclusive
//! range. The kernel uses them in `NODE_MASK_NONE`, `CPU_MASK_NONE`,
//! `MM_STRUCT_FLEXIBLE_ARRAY_INIT`, `vector_irq`, `cpuid_to_apicid` and
//! `base64_rev_maps`.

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
fn range_designators_in_aggregate_initializers() {
    let src = "\
typedef unsigned long u64;
#define BITS_PER_LONG 64
#define BITS_TO_LONGS(nr) (((nr) + BITS_PER_LONG - 1) / BITS_PER_LONG)
typedef struct { u64 bits[1]; } nodemask_t;
#define NODE_MASK_NONE ((nodemask_t) { { [0 ... BITS_TO_LONGS(4)-1] = 0UL } })
struct big { int map[256]; };
static const struct big table = {
    .map = { [0 ... 31] = -1, [128 ... 255] = -1 },
};
static const char *names[] = { [0 ... 3] = \"x\" };
static unsigned long cpuid_to_apicid[] = { [0 ... 7] = 9 };
void set(nodemask_t *targets)
{
    *targets = NODE_MASK_NONE;
}
int main(void) {
    nodemask_t n;
    set(&n);
    return table.map[0] + table.map[200] + names[2][0] + (int)cpuid_to_apicid[7];
}
";
    check_clean("range-designators", src);
}
