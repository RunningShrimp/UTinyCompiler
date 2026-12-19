//! W12-B: `__builtin_object_size(ptr, type)` in a function body (GNU,
//! `c11-native/0.5`; kernel uaccess.h:400 `ksize >
//! __builtin_object_size(dst, 1)`, ucopysize.h:47 `int sz =
//! __builtin_object_size(addr, 0)`), 2026-12-19. Root cause: the body
//! channel had no arm for the builtin, so every call lowered as a call of an
//! undeclared function (`E-C11-DECLARATION: function __builtin_object_size
//! is not declared at this point`, 565 TUs in RP15). The call now folds at
//! parse time into a `size_t` literal: the size of the complete object a
//! statically known address designates (minus the constant byte offset into
//! it), else "unknown" — `(size_t)-1` for types 0/1, 0 for types 2/3.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 at `-O0`
//! (probe 2026-12-19, `fix/w12b/probe/clang_values*.run.txt`). Type 0/2 is
//! `sizeof(object) - offset`; type 1/3 is the size of the innermost member
//! or array region the byte lies in minus the offset inside it. Pointer
//! parameters, pointer variables and run-time indices are unknown there too
//! (its `-O2` values come from optimization, which this fold does not do).
//! The operand is not evaluated.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";
const STRICT: &str = "c11/0.3";

const DECLS: &str = "typedef unsigned long size_t;\n\
                     struct S { int a; char b[8]; long c; };\n\
                     struct N { struct S s; short t; };\n\
                     union U { int i; char c[6]; };\n";

/// Every measured shape plus the unknown ones, the two kernel shapes, the
/// unevaluated operand and the constant contexts the body parser reaches
/// (static and file-scope initializers, `case` label). A
/// nonzero return is the number of wrong values.
const PROGRAM: &str = r#"typedef unsigned long size_t;
struct S { int a; char b[8]; long c; };
struct N { struct S s; short t; };
union U { int i; char c[6]; };
/* The `c11-emit` backend lowers no mutable file-scope object, so every
 * file-scope object here is const. */
const int g = 1;
const int ga[10] = { 1 };
const struct S gs = { 1, { 0 }, 0 };
const struct N gn = { { 1, { 0 }, 0 }, 0 };
const unsigned long gsz = __builtin_object_size(ga, 0);
static const unsigned long gsz2 = __builtin_object_size(&gs.b[2], 1);
#define UNK ((size_t)-1)
#define BOS(p, t) __builtin_object_size(p, t)

/* 0 when the condition holds, else 1. */
static int ck(int cond) { return cond ? 0 : 1; }

/* kernel uaccess.h:400 / :497: the destinations are parameters. */
static unsigned long copy_shape(void *dst, const void *src, unsigned long size)
{
	if (size > __builtin_object_size(dst, 1))
		return size;
	if (size > __builtin_object_size(src, 1))
		return size;
	return 0;
}

/* kernel ucopysize.h:47, where the kernel writes `int sz = ...` without the
 * cast; see kernel_line_narrows_size_t_to_int for that line's diagnostic. */
static int check_copy_shape(const void *addr, size_t bytes)
{
	int sz = (int)__builtin_object_size(addr, 0);

	if (sz >= 0 && (size_t)sz < bytes)
		return -1;
	return sz;
}

static int param_unknown(const void *p)
{
	int r = 0;

	r += __builtin_object_size(p, 0) != UNK;
	r += __builtin_object_size(p + 1, 1) != UNK;
	r += __builtin_object_size(p, 2) != 0;
	r += __builtin_object_size(p + 1, 3) != 0;
	return r;
}

int main(void)
{
	int fails = 0;
	int x = 0;
	int a[10];
	char buf[10];
	struct S s;
	struct N n;
	union U u;
	int m[3][4];
	struct S sa[2];
	int i = 3;
	char *q = &buf[3];
	const char *const cq = &buf[3];
	static int ssz = __builtin_object_size(&ga, 0);
	static int smin = (int)__builtin_object_size((void *)0, 0);
	enum { K1 = 1 };

	a[0] = buf[0] = 1;
	s.a = n.s.a = u.i = m[0][0] = sa[0].a = 1;

	/* complete objects; arrays with a constant index */
	ck(BOS(&x, 0) == 4);
	ck(BOS(&x, 3) == 4);
	ck(BOS(&a[0], 0) == 40);
	ck(BOS(&a[0], 1) == 40);
	ck(BOS(&a[3], 0) == 28);
	ck(BOS(&a[3], 1) == 28);
	ck(BOS(&a[3], 3) == 28);
	ck(BOS(a + 3, 0) == 28);
	ck(BOS(a + 3, 1) == 28);
	ck(BOS(&a[10], 0) == 0);
	ck(BOS(&a[10], 1) == 0);
	ck(BOS(&a[11], 2) == 0);
	ck(BOS(&a[-1], 0) == 0);
	ck(BOS(a - 1, 1) == 0);
	ck(BOS(&buf[3] + 0, 1) == 7);
	/* members */
	ck(BOS(&s, 0) == 24);
	ck(BOS(&s, 1) == 24);
	ck(BOS(&s.a, 0) == 24);
	ck(BOS(&s.a, 1) == 4);
	ck(BOS(&s.b, 0) == 20);
	ck(BOS(&s.b, 1) == 8);
	ck(BOS(&s.b[2], 0) == 18);
	ck(BOS(&s.b[2], 1) == 6);
	ck(BOS(&s.b[8], 0) == 12);
	ck(BOS(&s.b[8], 1) == 0);
	ck(BOS(&s.c, 0) == 8);
	ck(BOS(&s.c, 1) == 8);
	ck(BOS(s.b, 0) == 20);
	ck(BOS(s.b, 1) == 8);
	ck(BOS(s.b + 2, 0) == 18);
	ck(BOS(s.b + 2, 1) == 6);
	/* nested members */
	ck(BOS(&n, 0) == 32);
	ck(BOS(&n.s, 0) == 32);
	ck(BOS(&n.s, 1) == 24);
	ck(BOS(&n.s.b, 0) == 28);
	ck(BOS(&n.s.b, 1) == 8);
	ck(BOS(&n.s.b[1], 0) == 27);
	ck(BOS(&n.s.b[1], 1) == 7);
	ck(BOS(&n.t, 0) == 8);
	ck(BOS(&n.t, 1) == 2);
	/* unions */
	ck(BOS(&u, 0) == 8);
	ck(BOS(&u.c, 0) == 8);
	ck(BOS(&u.c, 1) == 6);
	ck(BOS(&u.c[2], 0) == 6);
	ck(BOS(&u.c[2], 1) == 4);
	ck(BOS(&u.i, 1) == 4);
	/* two-dimensional and struct arrays */
	ck(BOS(&m[1][2], 0) == 24);
	ck(BOS(&m[1][2], 1) == 8);
	ck(BOS(&m[1], 0) == 32);
	ck(BOS(&m[1], 1) == 32);
	ck(BOS(m[1], 0) == 32);
	ck(BOS(m[1], 1) == 16);
	ck(BOS(&m[0][0], 1) == 16);
	ck(BOS(&sa[1], 0) == 24);
	ck(BOS(&sa[1].b[2], 0) == 18);
	ck(BOS(&sa[1].b[2], 1) == 6);
	ck(BOS(sa + 1, 0) == 24);
	ck(BOS(&sa[2], 0) == 0);
	/* casts, dereference, pointer arithmetic */
	ck(BOS((void *)&s.b, 0) == 20);
	ck(BOS((void *)&s.b, 1) == 8);
	ck(BOS((char *)&s, 0) == 24);
	ck(BOS(&*&x, 0) == 4);
	ck(BOS(*(&buf), 0) == 10);
	ck(BOS(&(*(&buf[2])), 1) == 8);
	ck(BOS((&a)[0] + 3, 0) == 28);
	ck(BOS((&a)[1], 0) == 0);
	ck(BOS(&a[3] + 1, 0) == 24);
	ck(BOS(&a[3] + 1, 1) == 24);
	ck(BOS(&a[3] - 1, 1) == 32);
	ck(BOS(&s.b[2] + 1, 0) == 17);
	ck(BOS(&s.b[2] + 1, 1) == 5);
	ck(BOS(&m[1][2] + 1, 1) == 4);
	ck(BOS(&m[1] + 1, 1) == 16);
	ck(BOS((char *)&s + 24, 0) == 0);
	/* file-scope objects */
	ck(BOS(&g, 0) == 4);
	ck(BOS(&ga, 0) == 40);
	ck(BOS(&ga[3], 0) == 28);
	ck(BOS(&gs.b, 0) == 20);
	ck(BOS(&gs.b, 1) == 8);
	ck(BOS(&gn.s.b[1], 0) == 27);
	ck(BOS(&gn.s.b[1], 1) == 7);
	/* unknown: run-time index, pointer variables, null, parameters */
	ck(BOS(a + i, 0) == UNK);
	ck(BOS(a + i, 1) == UNK);
	ck(BOS(a + i, 2) == 0);
	ck(BOS(a + i, 3) == 0);
	ck(BOS(&a[i], 0) == UNK);
	ck(BOS(&a[i], 2) == 0);
	ck(BOS(q, 0) == UNK);
	ck(BOS(q, 3) == 0);
	ck(BOS(cq, 0) == UNK);
	ck(BOS(cq, 1) == UNK);
	ck(BOS(cq, 2) == 0);
	ck(BOS(cq, 3) == 0);
	ck(BOS((void *)0, 0) == UNK);
	ck(BOS((void *)0, 2) == 0);
	ck(BOS(0, 1) == UNK);
	ck(BOS(0, 3) == 0);
	ck(param_unknown(&g) == 0);
	/* the kernel shapes: a parameter is unknown, so nothing is ever larger */
	ck(copy_shape(&a[0], buf, 1) == 0);
	ck(copy_shape(&a[0], buf, 1000) == 0);
	fails += ck(check_copy_shape(&g, 1) == -1);
	/* the operand is not evaluated */
	ck(BOS(&a[i++], 0) == UNK);
	ck(i == 3);
	/* the result is a size_t */
	ck(sizeof(BOS(&x, 0)) == sizeof(void *));
	ck(BOS(&x, 0 + 0) == 4);
	ck(BOS(&s.b, K1) == 8);
	/* constant contexts the body parser reaches */
	ck(ssz == 40);
	ck(smin == -1);
	ck(gsz == 40);
	ck(gsz2 == 6);
	switch (40) {
	case BOS(&ga, 0):
		break;
	default:
		ck(0);
	}
	switch (4) {
	case BOS(&x, 0):
		break;
	default:
		ck(0);
	}
	return fails;
}
"#;

fn manifest_in(p: &TempProject, profile: &str, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_in(tag: &str, profile: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest_in(&p, profile, false));
    (
        res.ok,
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {} {}", d.code, d.stage, d.message))
            .collect(),
    )
}

fn vm_run_in(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| {
            panic!(
                "{tag} must build:\n{}",
                e.diagnostics
                    .iter()
                    .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        });
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("{tag}: expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    }
}

/// Every shape has clang's value in the VM: a nonzero return counts the
/// wrong ones.
#[test]
fn object_sizes_run_in_the_vm() {
    assert_eq!(
        vm_run_in("w12b_vm", PROGRAM),
        0,
        "VM: a nonzero return counts wrong object sizes"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn object_sizes_run_natively() {
    let p = TempProject::new("w12b_native");
    p.write("main.c", PROGRAM);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w12b_native"),
        "w12b-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The program passes `check` without any diagnostic.
#[test]
fn object_sizes_pass_check() {
    let (ok, diags) = check_in("w12b_check", NATIVE, PROGRAM);
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
    assert!(
        diags.is_empty(),
        "check must be silent:\n{}",
        diags.join("\n")
    );
}

/// A file-scope initializer folds too (the initializer lowering parses with
/// the body channel).
#[test]
fn file_scope_initializer_passes_check_and_runs() {
    let src = format!(
        "{DECLS}\
         int garr[10];\n\
         struct S gstruct;\n\
         unsigned long gsz = __builtin_object_size(garr, 0);\n\
         static unsigned long gsz2 = __builtin_object_size(&garr[3], 0);\n\
         const unsigned long gsz3 = __builtin_object_size(&gstruct.b, 1);\n\
         int main(void)\n\
         {{\n\
         \treturn (int)(gsz + gsz2 + gsz3) - 76;\n\
         }}\n"
    );
    let (ok, diags) = check_in("w12b_file_init", NATIVE, &src);
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
    assert_eq!(vm_run_in("w12b_file_init_vm", &src), 0, "40 + 28 + 8");
}

/// The kernel's own line (ucopysize.h:47) is an implicit `size_t` → `int`
/// conversion, which utiny reports whatever the value (clang: only under
/// `-Wconversion`). The warning is the pre-existing narrowing rule's, not
/// the builtin's: it is the only diagnostic, and the value is -1.
#[test]
fn kernel_line_narrows_size_t_to_int() {
    let src = format!(
        "{DECLS}\
         static int check_copy_size(const void *addr, size_t bytes)\n\
         {{\n\
         \tint sz = __builtin_object_size(addr, 0);\n\
         \n\
         \tif (sz >= 0 && (size_t)sz < bytes)\n\
         \t\treturn -2;\n\
         \treturn sz;\n\
         }}\n\
         int main(void)\n\
         {{\n\
         \treturn check_copy_size(0, 1) + 1;\n\
         }}\n"
    );
    let (ok, diags) = check_in("w12b_kernel_line", NATIVE, &src);
    assert!(ok, "a warning must not fail check:\n{}", diags.join("\n"));
    assert_eq!(
        diags.len(),
        1,
        "exactly the narrowing warning:\n{}",
        diags.join("\n")
    );
    assert!(
        diags[0].starts_with("[W-C11-IMPLICIT-NARROWING]"),
        "expected the narrowing warning; got:\n{}",
        diags.join("\n")
    );
    assert_eq!(
        vm_run_in("w12b_kernel_line_vm", &src),
        0,
        "unknown is -1 in int"
    );
}

/// The `type` argument is a constant integer in `0..=3` (clang: "argument
/// to '__builtin_object_size' must be a constant integer", "argument value
/// 4 is outside the valid range [0, 3]").
#[test]
fn type_argument_must_be_a_constant_in_range() {
    let (ok, diags) = check_in(
        "w12b_runtime_type",
        NATIVE,
        format!(
            "{DECLS}\
             int main(void)\n\
             {{\n\
             \tint x = 0;\n\
             \tint n = 0;\n\
             \treturn (int)__builtin_object_size(&x, n);\n\
             }}\n"
        )
        .as_str(),
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.contains("must be a constant integer")),
        "expected the constant-integer diagnostic; got:\n{}",
        diags.join("\n")
    );
    let (ok, diags) = check_in(
        "w12b_bad_type",
        NATIVE,
        format!(
            "{DECLS}\
             int main(void)\n\
             {{\n\
             \tint x = 0;\n\
             \treturn (int)__builtin_object_size(&x, 4);\n\
             }}\n"
        )
        .as_str(),
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.contains("outside the valid range [0, 3]")),
        "expected the range diagnostic; got:\n{}",
        diags.join("\n")
    );
}

/// Through a pointer whose object is unknown, types 0/2 stay unknown and
/// types 1/3 give the member's size (clang: `sp->b` → -1 8 0 8; kernel
/// `__member_size(p)`).
#[test]
fn member_through_an_unknown_pointer_is_sized() {
    let src = format!(
        "{DECLS}\
         static int member_sizes(const struct S *sp, struct S *lp)\n\
         {{\n\
         \tint r = 0;\n\
         \tr += __builtin_object_size(&sp->b, 0) != (size_t)-1;\n\
         \tr += __builtin_object_size(&sp->b, 1) != 8;\n\
         \tr += __builtin_object_size(&sp->b, 2) != 0;\n\
         \tr += __builtin_object_size(&sp->b, 3) != 8;\n\
         \tr += __builtin_object_size(&sp[1].b[2], 0) != (size_t)-1;\n\
         \tr += __builtin_object_size(&sp[1].b[2], 1) != 6;\n\
         \tr += __builtin_object_size(&sp[1].b[2], 3) != 6;\n\
         \tr += __builtin_object_size(&lp[1].b, 0) != (size_t)-1;\n\
         \tr += __builtin_object_size(&lp[1].b, 1) != 8;\n\
         \tr += __builtin_object_size(&lp[1].b, 3) != 8;\n\
         \treturn r;\n\
         }}\n\
         int main(void)\n\
         {{\n\
         \treturn member_sizes(0, 0);\n\
         }}\n"
    );
    assert_eq!(
        vm_run_in("w12b_member_vm", &src),
        0,
        "VM: wrong member sizes"
    );
}

/// The operand is checked though it is never evaluated: an undeclared name
/// and a value that is not a pointer are errors.
#[test]
fn operand_must_be_declared_and_pointer_like() {
    let (ok, diags) = check_in(
        "w12b_undeclared",
        NATIVE,
        "int main(void)\n\
         {\n\
         \tint sz = (int)__builtin_object_size(&nosuch, 0);\n\
         \treturn sz;\n\
         }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.contains("unknown identifier nosuch")),
        "expected the undeclared-identifier diagnostic; got:\n{}",
        diags.join("\n")
    );
    let (ok, diags) = check_in(
        "w12b_int_operand",
        NATIVE,
        "int main(void)\n\
         {\n\
         \tint x = 4;\n\
         \tint sz = (int)__builtin_object_size(x, 0);\n\
         \treturn sz + x;\n\
         }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.contains("cannot convert int to const void *")),
        "expected the pointer-argument diagnostic; got:\n{}",
        diags.join("\n")
    );
}

/// The strict profile (`c11/0.3`) keeps the builtin undeclared.
#[test]
fn strict_profile_keeps_the_builtin_undeclared() {
    let (ok, diags) = check_in(
        "w12b_strict",
        STRICT,
        format!(
            "{DECLS}\
             int main(void)\n\
             {{\n\
             \tint x = 0;\n\
             \treturn (int)__builtin_object_size(&x, 0);\n\
             }}\n"
        )
        .as_str(),
    );
    assert!(!ok, "check must fail");
    assert!(
        diags.iter().any(|d| d.contains("not declared")),
        "expected the undeclared-function diagnostic; got:\n{}",
        diags.join("\n")
    );
}
