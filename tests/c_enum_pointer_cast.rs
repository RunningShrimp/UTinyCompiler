//! r18 card 27: explicit casts from an enum operand to a pointer or integer
//! (kernel `mm/rmap.c`: `(void *)flags` where `flags` has type
//! `enum ttu_flags`). C11 6.5.4p4 allows pointer <-> integer casts, and an
//! enum value has its underlying integer type for the conversion; the IR
//! `IntToPtr` / `PtrToInt` cast requires an integer carrier, so the enum
//! wrapper must be unwrapped before the cast is emitted.

use std::fs;

use utiny_compiler::{Diagnostic, ProjectInput, Session};

fn manifest_in(dir: &std::path::Path) -> ProjectInput {
    fs::write(
        dir.join("project.json"),
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}",
    )
    .expect("write manifest");
    ProjectInput::from_manifest_file(dir.join("project.json")).expect("load manifest")
}

fn check_in(tag: &str, src: &str) -> (bool, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("utiny-enum-cast-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    fs::write(dir.join("main.c"), src).expect("write source");
    let out = Session::new().check(&manifest_in(&dir));
    let msgs = diag_lines(&out.diagnostics);
    let _ = fs::remove_dir_all(&dir);
    (out.ok, msgs)
}

fn diag_lines(diags: &[Diagnostic]) -> Vec<String> {
    diags
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect()
}

const POSITIVE: &str = r#"
enum ttu_flags { TTU_NONE = 0, TTU_A = 2, TTU_B = 4 };
struct vm_area { int start; };

static void *from_constant(void)
{
    return (void *)TTU_A;
}

static void *from_variable(enum ttu_flags flags)
{
    return (void *)flags;
}

static struct vm_area *as_object_pointer(enum ttu_flags flags)
{
    return (struct vm_area *)flags;
}

static unsigned long as_unsigned_long(enum ttu_flags flags)
{
    return (unsigned long)flags;
}

static unsigned long constant_as_unsigned_long(void)
{
    return (unsigned long)TTU_A;
}

int main(void)
{
    enum ttu_flags flags = TTU_B;
    void *p = from_constant();
    void *q = from_variable(flags);
    struct vm_area *vp = as_object_pointer(flags);
    unsigned long ul = as_unsigned_long(flags);
    unsigned long ulc = constant_as_unsigned_long();
    void *roundtrip = (void *)(unsigned long)flags;
    return (p == (void *)2 && q == (void *)4 && vp == (struct vm_area *)4
        && ul == 4 && ulc == 2 && roundtrip == (void *)4) ? 0 : 1;
}
"#;

#[test]
fn enum_explicit_casts_to_pointer_and_integer_check_clean() {
    let (ok, diags) = check_in("positive", POSITIVE);
    assert!(
        ok,
        "enum explicit casts must check clean (expected no E-IR-CAST): {diags:?}"
    );
}

#[test]
fn enum_implicit_pointer_assignment_is_still_rejected() {
    let (ok, diags) = check_in(
        "neg_implicit",
        "enum ttu_flags { TTU_A = 2 };\n\
         int main(void) { enum ttu_flags flags = TTU_A; void *p = flags; return p != 0; }\n",
    );
    assert!(!ok, "implicit enum -> pointer must remain an error");
    assert!(
        diags.iter().any(|d| d.starts_with("[E-TYPE-")),
        "expected a type diagnostic; got: {diags:?}"
    );
}

#[test]
fn enum_explicit_cast_to_aggregate_is_still_rejected() {
    let (ok, diags) = check_in(
        "neg_aggregate",
        "enum ttu_flags { TTU_A = 2 };\n\
         struct rec { int x; };\n\
         int main(void) { enum ttu_flags flags = TTU_A; struct rec r = (struct rec)flags; return r.x; }\n",
    );
    assert!(!ok, "enum -> struct explicit cast must remain an error");
    assert!(
        diags.iter().any(|d| d.starts_with("[E-TYPE-")),
        "expected a type diagnostic; got: {diags:?}"
    );
}

#[test]
fn unrelated_pointer_assignment_is_still_rejected() {
    let (ok, diags) = check_in(
        "neg_ptr",
        "struct a { int x; }; struct b { int y; };\n\
         int main(void) { struct a a = { 1 }; struct b *bp = &a; return bp != 0; }\n",
    );
    assert!(
        !ok,
        "unrelated implicit pointer conversion must remain an error"
    );
    assert!(
        diags.iter().any(|d| d.starts_with("[E-TYPE-")),
        "expected a type diagnostic; got: {diags:?}"
    );
}

#[test]
fn enum_to_uintptr_typedef_and_enum_arithmetic_are_unchanged() {
    let (ok, diags) = check_in(
        "uintptr_arith",
        "typedef unsigned long uintptr_t;\n\
         enum ttu_flags { TTU_A = 2, TTU_B = 4 };\n\
         int main(void) {\n\
             enum ttu_flags flags = TTU_B;\n\
             enum ttu_flags copy = flags;\n\
             uintptr_t addr = (uintptr_t)flags;\n\
             flags = (enum ttu_flags)(copy + 1);\n\
             return (addr == 4 && flags == 5 && (copy - TTU_A) == 2) ? 0 : 1;\n\
         }\n",
    );
    assert!(
        ok,
        "enum uintptr cast and arithmetic must check clean: {diags:?}"
    );
}
