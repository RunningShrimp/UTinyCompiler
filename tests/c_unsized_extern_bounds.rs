//! r15 card 7: indexing an `extern T arr[];` with a constant index is legal;
//! the length-1 placeholder used for interface arrays must not trigger
//! E-CHECK-ARRAY-BOUNDS. The kernel hits this through `x86_nops[5]` and
//! `SYSCTL_FOUR` (`((void *)&sysctl_vals[4])`).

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
fn extern_unsized_array_constant_index_is_not_out_of_bounds() {
    let src = "\
extern const unsigned char * const x86_nops[];
extern const int sysctl_vals[];
#define SYSCTL_FOUR ((void *)&sysctl_vals[4])
struct ctl_table { void *extra1; void *extra2; };
static struct ctl_table table = { .extra1 = SYSCTL_FOUR, .extra2 = SYSCTL_FOUR };
int pick(int sel) {
    const unsigned char *p = x86_nops[5];
    return p ? p[0] : (int)sizeof(sysctl_vals[4]);
}
int main(void) { return table.extra2 != table.extra1; }
";
    check_clean("unsized-extern-bounds", src);
}
