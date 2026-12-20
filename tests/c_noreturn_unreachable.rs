//! r14 card 9: non-returning statements terminate control flow.
//! `__builtin_unreachable()` and calls to `noreturn`-attributed functions
//! (kernel x86 BUG() ends in `__builtin_unreachable()`,
//! BUILD_BUG()/compiletime_assert call a `__noreturn extern void` helper)
//! must satisfy E-CHECK-MISSING-RETURN on the enclosing non-void function.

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
fn builtin_unreachable_terminates_nonvoid_function() {
    let src = "\
static int read_apic(void) { __builtin_unreachable(); }
static unsigned int read_bug(void) {
    __builtin_unreachable();
}
int main(void) { return 0; }
";
    check_clean("unreachable-return", src);
}

#[test]
fn noreturn_function_call_terminates() {
    let src = "\
void die(const char *msg) __attribute__((__noreturn__));
static int f(void) { die(\"boom\"); }
static void g(void) { die(\"void\"); }
int main(void) { return 0; }
";
    check_clean("noreturn-call", src);
}

#[test]
fn kernel_bug_do_while_shape() {
    let src = "\
#define HAVE_ARCH_BUG
#define BUG() do { __builtin_unreachable(); } while (0)
static unsigned int native_apic_msr_read(unsigned int reg) { BUG(); }
int main(void) { return 0; }
";
    check_clean("bug-dowhile", src);
}

#[test]
fn kernel_build_bug_compiletime_assert_shape() {
    let src = "\
#define __compiletime_error(message) __attribute__((__error__(message)))
#define __noreturn __attribute__((__noreturn__))
#define __compiletime_assert(condition, msg, prefix, suffix) \\
    do { \\
        __noreturn extern void prefix##suffix(void) __compiletime_error(msg); \\
        if (!(condition)) prefix##suffix(); \\
    } while (0)
#define compiletime_assert(condition, msg) \\
    __compiletime_assert(condition, msg, __compiletime_assert_, __LINE__)
#define BUILD_BUG_ON_MSG(cond, msg) compiletime_assert(!(cond), msg)
#define BUILD_BUG() BUILD_BUG_ON_MSG(1, \"BUILD_BUG failed\")
static inline int folio_add_return_large_mapcount(void) { BUILD_BUG(); }
int main(void) { return 0; }
";
    check_clean("build-bug-noreturn", src);
}
