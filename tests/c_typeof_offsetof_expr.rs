//! r15 card 18: `typeof(__builtin_offsetof(T, m) + n + 1)` in a declaration.
//! The kernel's alloc_hooks_tag() declares `typeof(_kmalloc_noprof(...))
//! _res` where the first call argument is an offsetof plus a runtime length
//! (`fs/filesystems.c:276`); `_res` was never declared and the offsetof
//! constant parser consumed the trailing `+ newlen` expression.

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
fn typeof_offsetof_call_stops_before_binary_expression() {
    let src = "\
typedef unsigned long size_t;
typedef struct {} kmalloc_token_t;
struct file_systems_string {
    unsigned long gen;
    int len;
    char string[];
};
static inline void *alloc(size_t size, int flags, kmalloc_token_t token)
{
    return 0;
}
static void *run(size_t newlen)
{
    void *new = ({ typeof(alloc(__builtin_offsetof(struct file_systems_string, string) + newlen + 1, 0, ((kmalloc_token_t){}))) _res; _res = alloc(1, 0, ((kmalloc_token_t){})); _res; });
    return new;
}
int main(void) { return run(4) != 0; }
";
    check_clean("typeof-offsetof-binary", src);
}
