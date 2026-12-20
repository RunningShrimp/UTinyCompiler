//! r14 card 8: `extern typeof(func) name;` at file scope declares a function
//! (C11 6.7.6.3p1/p7): the kernel's `DECLARE_STATIC_CALL` expands to
//! `extern typeof(*apic->__cb) __SCT__apic_call_<cb>;`, and
//! `static_call(apic_call_read)` takes its address. The variable-declaration
//! parser recorded the signature in the visible log but returned no
//! FunctionDecl, so the name never reached extern imports/thunks and
//! `&__SCT__apic_call_read` failed E-C11-DECLARATION unknown local
//! (arch/x86/kernel/apic/apic_common.o first error apic.h:398).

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
fn typeof_function_declaration_address_resolves_to_extern_thunk() {
    let src = "\
typedef int (*fn_t)(int);
extern int target(int x);
extern typeof(target) alias1;
static fn_t pick(void) { return &alias1; }
static int call(int x) { return alias1(x); }
int main(void) {
    fn_t p = pick();
    if (p == 0) return 1;
    return call(0) & 0;
}
";
    check_clean("typeof-fn-addr", src);
}

#[test]
fn kernel_declare_static_call_shape() {
    let src = "\
#define __PASTE(a, b) a##b
struct static_call_key { void *func; };
#define STATIC_CALL_TRAMP(name) __PASTE(__SCT__, name)
#define STATIC_CALL_KEY(name) __PASTE(__SCK__, name)
#define DECLARE_STATIC_CALL(name, func) \\
    extern struct static_call_key STATIC_CALL_KEY(name); \\
    extern typeof(func) STATIC_CALL_TRAMP(name);
struct apic { int (*read)(int); int (*write)(int); };
extern struct apic *apic;
DECLARE_STATIC_CALL(apic_call_read, *apic->read);
DECLARE_STATIC_CALL(apic_call_write, *apic->write);
static int f(int reg) {
    return (&STATIC_CALL_TRAMP(apic_call_read))(reg) +
           (&STATIC_CALL_TRAMP(apic_call_write))(reg);
}
int main(void) { return f(0) & 0; }
";
    check_clean("static-call-shape", src);
}
