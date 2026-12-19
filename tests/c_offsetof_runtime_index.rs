//! W9L-C3: `__builtin_offsetof(T, member[idx])` with a run-time index in
//! a function body (GNU extension; kernel rbtree_latch.h:72
//! `container_of(node, struct latch_tree_node, node[idx])`), 2026-12-19.
//! Root cause: the function-body hook handed the whole member designator
//! to the constant-context walker, whose subscript step evaluates the
//! index with `parse_const_i128`; a run-time index therefore reported
//! `E-TYPE-ARRAY-LENGTH: expected integer constant, found idx` (398 TUs
//! containing it in rp13). The designator is now walked step by step:
//! `.name` segments and constant subscripts fold exactly as before, and a
//! subscript whose index is not a constant becomes a run-time term
//! `(unsigned long)idx * sizeof(element)` added to the folded offset.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19): in a function body `offsetof(struct latch_tree_node,
//! node[i])` is `i * 24` for `i` in -1, 0, 1 (printed -24, 0, 24), the
//! result has type `size_t`, the index is evaluated once (its side effect
//! happens), and `offsetof(struct holder, arr[i].y)` is `8 + 8 * i` (0 for
//! `i = -1`). The constant contexts reject it as before: `_Static_assert`
//! ("static assertion expression is not an integral constant
//! expression"), a `case` label, a static initializer, a struct member's
//! array size and an enum value. `utiny` r10 (3a57d52) rejected every
//! run-time subscript in a function body.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// The k19 shape, the run-time value for the subscripts 0 / 1 / -1, a
/// run-time subscript followed by a folded `.member`, and the constant
/// subscript that must not change. A nonzero return bit marks a wrong
/// value.
const PROGRAM: &str = r#"struct rb_node { unsigned long parent_color; struct rb_node *left, *right; };
struct latch_tree_node { struct rb_node node[2]; };
struct sub { int x; int y; };
struct holder { int pad; struct sub arr[3]; };
#define offsetof(TYPE, MEMBER) __builtin_offsetof(TYPE, MEMBER)
#define container_of(ptr, type, member) ({ (type *)((void *)(ptr) - offsetof(type, member)); })

/* The k19 shape (kernel rbtree_latch.h:72). */
static struct latch_tree_node *__lt_from_rb(struct rb_node *node, int idx)
{
	return container_of(node, struct latch_tree_node, node[idx]);
}
static unsigned long off_of(int idx)
{
	return (unsigned long)__builtin_offsetof(struct latch_tree_node, node[idx]);
}
/* A run-time subscript is followed by a folded `.member`. */
static unsigned long off_member(int idx)
{
	return (unsigned long)__builtin_offsetof(struct holder, arr[idx].y);
}
static unsigned long off_const(void)
{
	return (unsigned long)__builtin_offsetof(struct latch_tree_node, node[1]);
}
/* The index expression is evaluated exactly once. */
static unsigned long off_side(int *pj)
{
	return (unsigned long)__builtin_offsetof(struct latch_tree_node, node[(*pj)++]);
}

int main(void)
{
	int r = 0;
	int j = 0;
	struct latch_tree_node n;
	struct rb_node *rb1 = &n.node[1];
	r += off_of(0) != 0;
	r += off_of(1) != sizeof(struct rb_node);
	r += off_member(0) != 8;
	r += off_member(1) != 16;
	r += off_member(-1) != 0;
	r += off_const() != sizeof(struct rb_node);
	r += off_side(&j) != 0;
	r += j != 1;
	/* The result has type size_t. */
	r += sizeof(__builtin_offsetof(struct latch_tree_node, node[j])) != sizeof(void *);
	r += __lt_from_rb(rb1, 1) != &n;
	r += __lt_from_rb(rb1, 0) != (struct latch_tree_node *)rb1;
	return r;
}
"#;

const DECLS: &str = "struct rb_node { unsigned long parent_color; struct rb_node *left, *right; };\n\
                    struct latch_tree_node { struct rb_node node[2]; };\n";

fn manifest_in(p: &TempProject, profile: &str, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_in(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest_in(&p, NATIVE, false));
    (
        res.ok,
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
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

/// In a function body the offset is the folded constant plus
/// `idx * sizeof(element)`: index 0 gives 0, index 1 gives
/// `sizeof(struct rb_node)`, a `.member` after the subscript stays folded.
#[test]
fn run_time_subscript_offsets_run_in_the_vm() {
    assert_eq!(
        vm_run_in("w9lc3_vm", PROGRAM),
        0,
        "VM: a nonzero bit marks a wrong offset"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn run_time_subscript_offsets_run_natively() {
    let p = TempProject::new("w9lc3_native");
    p.write("main.c", PROGRAM);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w9lc3_native"),
        "w9lc3-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The program passes `check` without a diagnostic.
#[test]
fn run_time_subscript_offsets_pass_check() {
    let (ok, diags) = check_in("w9lc3_check", PROGRAM);
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
}

/// A constant context still refuses a run-time index, as clang does
/// (`_Static_assert` here; the constant-expression parser is unchanged).
#[test]
fn constant_contexts_still_refuse_a_run_time_index() {
    let (ok, diags) = check_in(
        "w9lc3_static_assert",
        format!(
            "{DECLS}\
             int main(void)\n\
             {{\n\
             \tint idx = 0;\n\
             \t_Static_assert(__builtin_offsetof(struct latch_tree_node, node[idx]) == 0, \"c\");\n\
             \treturn 0;\n\
             }}\n"
        )
        .as_str(),
    );
    assert!(!ok, "check must fail");
    assert!(
        diags.iter().any(|d| d.contains("constant")),
        "expected a 'not a constant' diagnostic; got:\n{}",
        diags.join("\n")
    );
}

/// The subscript still needs an array designator: a run-time index does
/// not make a pointer member subscribable.
#[test]
fn a_subscript_on_a_non_array_member_is_still_refused() {
    let (ok, diags) = check_in(
        "w9lc3_ptr_member",
        format!(
            "{DECLS}\
             static unsigned long bad(int idx)\n\
             {{\n\
             \treturn (unsigned long)__builtin_offsetof(struct rb_node, left[idx]);\n\
             }}\n\
             int main(void) {{ return (int)bad(0); }}\n"
        )
        .as_str(),
    );
    assert!(!ok, "check must fail");
    assert!(
        diags.iter().any(|d| {
            d.starts_with("[E-TYPE-STRUCT-FIELD]") && d.contains("requires an array type")
        }),
        "expected the non-array subscript diagnostic; got:\n{}",
        diags.join("\n")
    );
}
