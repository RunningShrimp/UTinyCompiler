//! TEST-C-SYNTAX-11 … TEST-C-SYNTAX-14 — the GNU `__attribute` spelling
//! variant (no trailing `__`), which gcc/clang treat exactly like
//! `__attribute__`.
//!
//! linux-7.3.8 `include/linux/compiler_types.h:436-441` defines `noinstr`
//! through `__attribute((__section__(section)))` — the no-trailing-`__`
//! spelling — and `include/linux/irq-entry-common.h:593-595`
//! (`irqentry_state_t noinstr irqentry_enter(struct pt_regs *regs);`) is
//! the first diagnostic of 4 probed kernel TUs. `__attribute` is an
//! implementation-reserved identifier used as a GNU keyword, so both
//! spellings follow the existing `__attribute__` behavior (accepted
//! wherever it is accepted; the ISO `[[...]]` C23 path is untouched).

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "utiny-syntax-attrspelling-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn manifest(profile: &str) -> String {
    format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    )
}

fn try_build(p: &TempProject, profile: &str, src: &str) -> Result<(), Vec<Diagnostic>> {
    p.write("main.c", src);
    p.write("project.json", &manifest(profile));
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .map(|_| ())
        .map_err(|r| r.diagnostics)
}

/// Builds and asserts acceptance (the build already runs the verify gate,
/// so a successful build proves the source parses, lowers and verifies).
fn assert_build_ok(p: &TempProject, profile: &str, src: &str) {
    if let Err(diags) = try_build(p, profile, src) {
        panic!("must build under {profile}: {diags:?}");
    }
}

/// TEST-C-SYNTAX-11 — the irq-entry-common.h:593-595 shape: `noinstr`
/// expands through `__noinstr_section(".noinstr.text")` to the no-tail
/// spelling `__attribute((__section__(...)))` sitting between the
/// declaration specifiers and the declarator.
#[test]
fn noinstr_macro_chain_with_no_tail_attribute_spelling() {
    let p = TempProject::new("noinstr-chain");
    assert_build_ok(
        &p,
        "c11-native/0.5",
        r#"typedef unsigned long irqentry_state_t;
struct pt_regs { long ip; };
#define noinline __attribute__((noinline))
#define notrace __attribute__((no_instrument_function))
#define __no_kcsan
#define __no_sanitize_address
#define __no_profile
#define __no_sanitize_coverage
#define __no_sanitize_memory
#define __noinstr_section(section) \
	noinline notrace __attribute((__section__(section))) \
	__no_kcsan __no_sanitize_address __no_profile __no_sanitize_coverage \
	__no_sanitize_memory
#define noinstr __noinstr_section(".noinstr.text")
irqentry_state_t noinstr irqentry_enter(struct pt_regs *regs);
int main(void) { return 0; }
"#,
    );
}

/// TEST-C-SYNTAX-12 — generalized forms of the no-tail spelling at the
/// positions where `__attribute__` is already consumed: between
/// specifiers and declarator, trailing a complete function declarator,
/// and trailing a struct body (layout-neutral names, per the doc below).
/// The struct-trailing sample was `__attribute((mode(word)))`, but clang
/// itself rejects `mode` on a struct ("only applies to variables, enums,
/// typedefs, and non-static data members") and K-31a's capture layer must
/// refuse layout-affecting attributes at type positions
/// (E-C11-ATTR-UNSUPPORTED, see kernel_attr_layout_fidelity), so the
/// sample uses the clang-valid neutral `used` spelling instead.
#[test]
fn no_tail_spelling_at_specifier_trailing_and_struct_positions() {
    let p = TempProject::new("attr-spelling-positions");
    assert_build_ok(
        &p,
        "c11-native/0.5",
        r#"int cold_fn(void) __attribute((noreturn));
int slow __attribute((used));
struct tag { int a; } __attribute((used));
int main(void) { return 0; }
"#,
    );
}

/// TEST-C-SYNTAX-13 — guard: the established `__attribute__` spelling
/// keeps its existing behavior under both profiles (accepted, as it was
/// before this change — the fix only adds the missing spelling).
#[test]
fn established_double_underscore_spelling_behavior_unchanged() {
    for profile in ["c11-native/0.5", "c11/0.3"] {
        let p = TempProject::new("std-spelling");
        try_build(
            &p,
            profile,
            r#"int g(void) __attribute__((__section__(".text")));
int main(void) { return 0; }
"#,
        )
        .unwrap_or_else(|d| {
            panic!("__attribute__ spelling must stay accepted under {profile}: {d:?}")
        });
    }
}

/// TEST-C-SYNTAX-14 — negative control: an unterminated `__attribute((`
/// must still fail with E-C11-SYNTAX.
#[test]
fn unterminated_attribute_still_rejected() {
    let p = TempProject::new("neg-unterminated-attr");
    let diags = try_build(
        &p,
        "c11-native/0.5",
        r#"int f(void) __attribute((noreturn
int main(void) { return 0; }
"#,
    )
    .expect_err("unterminated __attribute must fail");
    assert!(
        diags.iter().any(|d| d.code == "E-C11-SYNTAX"),
        "expected E-C11-SYNTAX, got: {diags:?}"
    );
}
