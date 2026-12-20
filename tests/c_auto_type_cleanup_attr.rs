//! r17 card 2: kernel `scoped_user_read_access` macros declare
//! `for (const __auto_type p __attribute__((__cleanup__(...))) = ...; ...)`.
//! A GNU/C23 attribute may trail the `__auto_type` declarator before `=`.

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
fn qualified_auto_type_with_trailing_attribute_in_for_init_is_accepted() {
    let src = "\
static void release(const int **p) { (void)p; }
static int read_value(const int *p) { return *p; }
int sum(const int *src, int n)
{
    int total = 0;
    for (int done = 0; !done; done = 1) {
        for (const __auto_type p __attribute__((__cleanup__(release))) = src;
             !done; done = 1) {
            total += read_value(p);
        }
    }
    return total + n;
}
int main(void) { int x = 1; return sum(&x, 0); }
";
    check_clean("auto-type-cleanup-for-init", src);
}

#[test]
fn auto_type_with_trailing_attribute_in_block_is_accepted() {
    let src = "\
static void release(const int **p) { (void)p; }
int f(const int *src)
{
    __auto_type p __attribute__((__cleanup__(release))) = src;
    return *p;
}
int main(void) { int x = 1; return f(&x); }
";
    check_clean("auto-type-cleanup-block", src);
}
