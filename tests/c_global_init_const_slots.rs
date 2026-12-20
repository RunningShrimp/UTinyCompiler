//! r15 card 21: constant integer expressions in file-scope initializers are
//! folded to a single ConstInt in the synthetic globals-init function instead
//! of lowering every shift/arithmetic operation with its own temporary local
//! slot. A large constant table such as arch/x86/events/intel/cstate.c's
//! intel_cstates_match[] exhausted the 1024-slot function limit
//! (E-LOCAL-SLOT-LIMIT) before any code ran.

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
fn large_constant_global_initializer_does_not_exhaust_slots() {
    let mut src = String::from(
        "\
typedef unsigned int u32;
typedef unsigned short u16;
typedef unsigned long u64;
struct entry { u16 a; u16 b; u32 c; u64 d; };
static struct entry table[] = {
",
    );
    for i in 0..160u32 {
        let a = 0x1000u32 + i;
        let b = 0x2000u32 + i;
        let c = 0x3000u32 + i;
        let d = 0x4000u32 + i;
        src.push_str(&format!(
            "  {{ .a = (({a:#x}u & 0xffu) << 1) >> 1, \
             .b = (({b:#x}u | 0x0fu) << 2) & 0xffffu, \
             .c = (({c:#x}u >> 4) | ({c:#x}u << 3)), \
             .d = (({d:#x}u >> 2) << 4) }},\n"
        ));
    }
    src.push_str("};\nint main(void) { return table[0].a == 0; }\n");
    check_clean("global-init-const-slots", &src);
}

#[test]
fn constant_global_initializer_keeps_overflow_and_divzero_errors() {
    let src = "\
static int overflow = 2147483647 + 1;
static int divzero = 1 / 0;
int main(void) { return 0; }
";
    let p = TempProject::new("global-init-const-diagnostics");
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        codes.contains(&"E-CHECK-CONST-OVERFLOW"),
        "signed constant overflow must stay diagnostic, got: {codes:?}"
    );
    assert!(
        codes.contains(&"E-CHECK-DIV-ZERO"),
        "constant division by zero must stay diagnostic, got: {codes:?}"
    );
}
