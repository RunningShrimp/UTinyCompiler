//! r14 card 1b: a `__builtin_mem*` call lowered before the TU's own declaration
//! of the target function is visible (the kernel's `include/vdso/unaligned.h`
//! `__get_unaligned_t` macro uses `__builtin_memcpy` inside inline functions
//! defined before `asm/string_64.h` declares `memcpy`). The builtin lowering
//! typed the arguments from the builtin prototype (`void *, void *, u64`), but
//! the extern import carries the TU's final declaration
//! (`void *, const void *, size_t`), so the IR verifier rejected the call with
//! `E-IR-TYPE` (expected `const void *`, actual `void *`). The builtin now
//! types its call from the TU's final signature map, the same map the extern
//! import is built from.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

fn check_in(tag: &str, src: &str) -> utiny_compiler::CheckOutcome {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    let input = ProjectInput::from_manifest_file(p.path().join("project.json")).expect("manifest");
    Session::new().check(&input)
}

#[test]
fn builtin_memcpy_uses_the_final_tu_declaration_signature() {
    let src = "\
static inline unsigned short rd(const void *p) {
    unsigned short v;
    __builtin_memcpy(&v, (void *)p, sizeof(v));
    return v;
}
void *memcpy(void *d, const void *s, unsigned long n);
int main(void) { return 0; }
";
    let out = check_in("mem-decl-order", src);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(
        out.ok && !msgs.iter().any(|m| m.contains("E-IR-TYPE")),
        "the builtin call must be converted to the TU's memcpy signature: {msgs:?}"
    );
}
