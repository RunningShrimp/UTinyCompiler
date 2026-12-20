//! r15 card 3: GNU local label declarations (`__label__ name;`) are scoped
//! to the enclosing block/statement expression. The kernel expands every
//! wait_event family macro into a statement expression starting with
//! `__label__ __out;` and every `unsafe_get_user` into a `do { __label__
//! local_label; ... } while (0)`; without local-label parsing and scoping
//! these TUs fail with E-C11-SYNTAX.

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
fn statement_expression_with_local_label_and_goto() {
    let src = "\
#define WAIT(cond) ({ \
    __label__ out; \
    long ret = 0; \
    do { \
        if (cond) \
            break; \
        ret = 1; \
        goto out; \
    } while (0); \
out: \
    ret; \
})
int twice(int a, int b) {
    long x = WAIT(a);
    long y = WAIT(b);
    return (int)(x * 10 + y);
}
int main(void) { return twice(1, 0); }
";
    check_clean("local-label-wait", src);
}

#[test]
fn local_labels_are_scoped_to_their_block() {
    let src = "\
int scoped(int x) {
    int r = 0;
    {
        __label__ done;
        if (x)
            goto done;
        r = 1;
    done:
        r += 2;
    }
    {
        __label__ done;
        if (!x)
            goto done;
        r += 20;
    done:
        r += 4;
    }
    return r;
}
int main(void) { return scoped(1); }
";
    check_clean("local-label-scopes", src);
}

#[test]
fn asm_goto_with_declared_local_label() {
    let src = "\
int use_asm(void) {
    int failed = 0;
    do {
        __label__ local_label;
        asm goto(\"nop\" : : : : local_label);
        if (0) {
        local_label:
            failed = 1;
        }
    } while (0);
    return failed;
}
int main(void) { return use_asm(); }
";
    check_clean("local-label-asm-goto", src);
}
