//! r18-c29: `typeof(__builtin_offsetof(TYPE, flex[runtime_idx]))`.
//! Kernel `fs/readdir.c:25` defines
//! `dirent_size(dirent, len) offsetof(typeof(*(dirent)), d_name[len])` and
//! wraps it in `ALIGN(..., sizeof(long))`, whose macro applies
//! `__typeof__(x)` to the `__builtin_offsetof` call
//! (`include/uapi/linux/const.h:48`, `fs/readdir.c:268`). `typeof` is
//! unevaluated and only needs the builtin's result type (`size_t`, i.e.
//! `unsigned long`), so a run-time subscript must be validated structurally
//! (array designator, existing member chain, complete element) rather than
//! folded as an integer constant. Baseline r18 `868f7f8` reported
//! `E-TYPE-ARRAY-LENGTH: expected integer constant, found namlen` and
//! cascaded into an undeclared `reclen` plus an unsupported `sizeof(expr)`
//! diagnostic. Reference: clang 21.1.8 `-std=gnu11 -fsyntax-only` x86_64
//! accepts all positive shapes and rejects unknown members, incomplete
//! structs, non-array subscripts and run-time indices in constant contexts.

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

fn check_in(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    (
        out.ok,
        out.diagnostics
            .iter()
            .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
            .collect(),
    )
}

fn check_clean(tag: &str, src: &str) {
    let (ok, diags) = check_in(tag, src);
    assert!(
        ok,
        "{tag}: check must accept the TU, got:\n{}",
        diags.join("\n")
    );
}

/// The exact kernel macro shape: `ALIGN` casts the offsetof result with
/// `__typeof__(x)`, and `dirent_size` passes `typeof(*(dirent))` as the
/// offsetof type plus a run-time subscript `d_name[namlen + 2]`.
#[test]
fn kernel_align_dirent_size_macro_shape_is_clean() {
    let src = "\
struct linux_dirent {
    unsigned long d_ino;
    unsigned long d_off;
    unsigned short d_reclen;
    char d_name[];
};
#define offsetof(TYPE, MEMBER) __builtin_offsetof(TYPE, MEMBER)
#define __ALIGN_KERNEL(x, a) __ALIGN_KERNEL_MASK(x, (__typeof__(x))(a) - 1)
#define __ALIGN_KERNEL_MASK(x, mask) (((x) + (mask)) & ~(mask))
#define ALIGN(x, a) __ALIGN_KERNEL((x), (a))
#define dirent_size(dirent, len) offsetof(typeof(*(dirent)), d_name[len])

static int filldir(int namlen)
{
    struct linux_dirent *dirent = 0;
    int reclen = ALIGN(dirent_size(dirent, namlen + 2), sizeof(long));
    return reclen;
}
int main(void) { return filldir(3); }
";
    check_clean("kernel-align", src);
}

/// `typeof(__builtin_offsetof(...))` with a run-time subscript as a global
/// declaration type, local declaration type, and `sizeof` operand; the
/// `_Static_assert` pins the synthesized result type to `unsigned long`
/// (`size_t`), not a guessed `int`.
#[test]
fn typeof_offsetof_runtime_subscript_in_declaration_and_sizeof() {
    let src = "\
struct s { unsigned short a; char name[]; };
int runtime_idx;
_Static_assert(sizeof(__typeof__(__builtin_offsetof(struct s, name[runtime_idx]))) == sizeof(unsigned long), \"offsetof typeof result is size_t\");
typeof(__builtin_offsetof(struct s, name[runtime_idx])) global_v;
int main(void)
{
    typeof(__builtin_offsetof(struct s, name[runtime_idx])) local_v = 0;
    __typeof__(__builtin_offsetof(struct s, name[runtime_idx])) local_v2 = 0;
    unsigned long w1 = sizeof(typeof(__builtin_offsetof(struct s, name[runtime_idx])));
    unsigned long w2 = sizeof(__typeof__(__builtin_offsetof(struct s, name[runtime_idx])));
    return (int)(w1 + w2 + sizeof(local_v) + sizeof(local_v2) + sizeof(global_v));
}
";
    check_clean("decl-sizeof", src);
}

/// Unknown member inside `typeof(__builtin_offsetof(...))` keeps the shared
/// designator diagnostic (constant-context contract `E-TYPE-STRUCT-FIELD`).
#[test]
fn typeof_offsetof_unknown_member_is_still_rejected() {
    let (ok, diags) = check_in(
        "unknown-member",
        "struct node { int x; int arr[2]; };\n\
         int f(void)\n\
         {\n\
         \ttypeof(__builtin_offsetof(struct node, nosuch)) a = 0;\n\
         \treturn (int)a;\n\
         }\n",
    );
    assert!(!ok, "check must reject the unknown member");
    assert!(
        diags.iter().any(|d| {
            d.contains("[E-TYPE-STRUCT-FIELD]")
                && d.contains("has no member for __builtin_offsetof")
        }),
        "expected the unknown-member diagnostic; got:\n{}",
        diags.join("\n")
    );
}

/// An incomplete struct base type is still rejected in the type-only path.
#[test]
fn typeof_offsetof_incomplete_struct_is_still_rejected() {
    let (ok, diags) = check_in(
        "incomplete",
        "struct opaque;\n\
         int f(void)\n\
         {\n\
         \ttypeof(__builtin_offsetof(struct opaque, x)) b = 0;\n\
         \treturn (int)b;\n\
         }\n",
    );
    assert!(!ok, "check must reject the incomplete struct");
    assert!(
        diags.iter().any(|d| d.contains("[E-TYPE-STRUCT-FIELD]")),
        "expected the incomplete/invalid offsetof diagnostic; got:\n{}",
        diags.join("\n")
    );
}

/// A run-time subscript on a non-array member is still refused.
#[test]
fn typeof_offsetof_subscript_on_non_array_is_still_rejected() {
    let (ok, diags) = check_in(
        "non-array",
        "struct node { int x; int arr[2]; };\n\
         int f(int idx)\n\
         {\n\
         \ttypeof(__builtin_offsetof(struct node, x[idx])) c = 0;\n\
         \treturn (int)c;\n\
         }\n",
    );
    assert!(!ok, "check must reject the non-array subscript");
    assert!(
        diags.iter().any(|d| {
            d.contains("[E-TYPE-STRUCT-FIELD]") && d.contains("requires an array type")
        }),
        "expected the non-array subscript diagnostic; got:\n{}",
        diags.join("\n")
    );
}

/// A run-time subscript is accepted only as a type-only operand: members
/// after it are still resolved, and an unknown member after it is rejected.
#[test]
fn typeof_offsetof_member_after_runtime_subscript_is_checked() {
    let (ok, diags) = check_in(
        "member-after-runtime",
        "struct sub { int y; };\n\
         struct holder { int pad; struct sub arr[2]; };\n\
         int f(int idx)\n\
         {\n\
         \ttypeof(__builtin_offsetof(struct holder, arr[idx].nosuch)) v = 0;\n\
         \treturn (int)v;\n\
         }\n",
    );
    assert!(
        !ok,
        "check must reject the unknown member after a subscript"
    );
    assert!(
        diags.iter().any(|d| {
            d.contains("[E-TYPE-STRUCT-FIELD]")
                && d.contains("has no member for __builtin_offsetof")
        }),
        "expected the unknown-member diagnostic; got:\n{}",
        diags.join("\n")
    );
}

/// A `[...]` with no index expression is still a structural syntax error.
#[test]
fn typeof_offsetof_empty_subscript_is_still_rejected() {
    let (ok, diags) = check_in(
        "empty-subscript",
        "struct s { unsigned short a; char name[]; };\n\
         int f(void)\n\
         {\n\
         \ttypeof(__builtin_offsetof(struct s, name[])) v = 0;\n\
         \treturn (int)v;\n\
         }\n",
    );
    assert!(!ok, "check must reject an empty subscript");
    assert!(
        diags.iter().any(|d| d.contains("offsetof subscript")),
        "expected the empty-subscript diagnostic; got:\n{}",
        diags.join("\n")
    );
}

/// Constant contexts keep the constant-subscript contract: a `_Static_assert`
/// still refuses a run-time index.
#[test]
fn constant_context_still_refuses_runtime_offsetof_subscript() {
    let (ok, diags) = check_in(
        "const-context",
        "struct node { int x; int arr[2]; };\n\
         int f(int idx)\n\
         {\n\
         \t_Static_assert(__builtin_offsetof(struct node, arr[idx]) == 0, \"c\");\n\
         \treturn idx;\n\
         }\n",
    );
    assert!(
        !ok,
        "check must reject the run-time index in _Static_assert"
    );
    assert!(
        diags.iter().any(|d| d.contains("constant")),
        "expected a 'not a constant' diagnostic; got:\n{}",
        diags.join("\n")
    );
}
