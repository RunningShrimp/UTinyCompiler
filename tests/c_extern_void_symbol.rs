//! r18 card 47: GNU `extern const void` symbol declarations (kernel
//! `kernel/ksysfs.c`: `extern const void __start_notes; extern const void
//! __stop_notes;` and `#define notes_size (&__stop_notes - &__start_notes)`).
//!
//! The C11 type environment maps a `void`-pointee pointer to an opaque IR
//! pointer whose target is `TypeKind::Unit`. `GlobalCell` used to reject that
//! target with E-IR-TYPE ("value slot or signature cannot be unit"). A global
//! cell for a void-typed extern object only carries the symbol address, so
//! `GlobalCell` now accepts a `Unit` target while every load/store/arithmetic
//! use of a unit target keeps its E-IR-TYPE rejection.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";
const ISO: &str = "c11/0.2";

fn manifest_in(p: &TempProject, profile: &str) -> ProjectInput {
    // The native profile manifest accepts `stdlib`; the ISO profile schema
    // rejects the field (see abi_dump_cli.rs).
    let stdlib = if profile == ISO {
        ""
    } else {
        ",\"stdlib\":false"
    };
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn diags_of(out: &utiny_compiler::CheckOutcome) -> Vec<String> {
    out.diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect()
}

fn check(tag: &str, profile: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, profile));
    (out.ok, diags_of(&out))
}

fn check_clean(tag: &str, profile: &str, src: &str) {
    let (ok, msgs) = check(tag, profile, src);
    assert!(ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

fn check_err(tag: &str, profile: &str, src: &str, code: &str) {
    let (ok, msgs) = check(tag, profile, src);
    assert!(!ok, "{tag}: check must reject the TU");
    let needle = format!("[{code}]");
    assert!(
        msgs.iter().any(|m| m.starts_with(&needle)),
        "{tag}: expected {needle}, got: {msgs:?}"
    );
}

#[test]
fn extern_const_void_symbol_addresses_and_gnu_ptr_diff_check_clean() {
    let src = "\
extern const void a, b;
long diff(void) { return &b - &a; }
void *gp = (void *)&a;
const void *gq = &a;
struct holder { void *private_ptr; long size; };
static struct holder h;
void init(void) {
    if (&b - &a > 0) {
        h.private_ptr = (void *)&a;
        h.size = &b - &a;
    }
    void *p = (void *)&a;
    const void *q = &a;
    gp = p;
    gq = q;
}
";
    check_clean("extern-void-native", NATIVE, src);
}

#[test]
fn extern_const_void_symbol_casts_and_typed_load_store_check_clean() {
    let src = "\
extern const void a;
int load(void) { return *(const int *)&a; }
void store(void) { *(int *)&a = 1; }
";
    check_clean("extern-void-cast", NATIVE, src);
}

#[test]
fn extern_const_void_sizeof_follows_dialect() {
    let src = "extern const void a;\nlong f(void) { return sizeof(a); }\n";
    // clang 21.1.8 -std=gnu11 accepts sizeof(void) as 1 (a warning only with
    // -pedantic); C11Native keeps that GNU extension.
    check_clean("extern-void-sizeof-gnu", NATIVE, src);
    // Strict ISO profiles keep rejecting sizeof on a void type.
    check_err("extern-void-sizeof-iso", ISO, src, "E-TYPE-INCOMPLETE");
}

#[test]
fn unit_value_use_and_void_symbol_load_still_rejected() {
    // A void expression converted to an integer is still a type error.
    check_err(
        "void-value-to-int",
        NATIVE,
        "int main(void) { int x = (void)0; return x; }\n",
        "E-TYPE-ASSIGN",
    );
    // Reading a void symbol as a value lowers to LoadPtrAt over a Unit
    // target; the IR verifier must keep rejecting that dereference.
    check_err(
        "void-symbol-read",
        NATIVE,
        "extern const void a;\nvoid f(void) { a; }\n",
        "E-IR-TYPE",
    );
}

#[test]
fn ordinary_void_pointer_operations_still_check_clean() {
    let src = "\
static int same(void *p, const void *q) { return p == q; }
static void *step(void *p, long n) { return p + n; }
int main(void) {
    int x = 0;
    void *p = &x;
    const void *q = p;
    void *r = (void *)q;
    if (!same(p, q)) return 1;
    if (step(p, 0) != p) return 2;
    return (r == p) ? 0 : 3;
}
";
    check_clean("ordinary-void-ptr", NATIVE, src);
}
