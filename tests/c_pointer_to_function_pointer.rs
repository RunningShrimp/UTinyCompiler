//! W9M-4b (R6, r11 wall `rcupdate.h:1197`): a pointer to a function pointer.
//!
//! `C11Type::FuncPtr` models both a function type and a pointer-to-function
//! object, and `parse_pointer_stars` collapsed every `Pointer { FuncPtr }`
//! into `FuncPtr`. So `typeof(h.func) *pp` (`h.func` is a function pointer
//! member) lost its indirection. The kernel's `__READ_ONCE(rhp->func)`
//! expands `*(const volatile __unqual_scalar_typeof(x) *)&(x)` and was
//! rejected with `cannot convert void (*)(struct callback_head*)* to
//! void (*)(struct callback_head*)` — 643 of the 810 RP15 TUs carry the
//! error. The collapse is needed only for a real function-type base: a
//! function-type typedef (`typedef int (callback_fn)(int); callback_fn *fn`)
//! or `typeof(<function designator>)` / `typeof(*fp)`, never for an object
//! of function-pointer type (member, variable, array element, `&fp`).
//!
//! clang 21.1.8 `-std=gnu11` adjudication (probe 2026-12-19): every shape
//! below builds and runs; `*` over a function-type base is the function
//! pointer, `*` over a function-pointer object is a pointer to that object.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// The kernel types and macro shapes (include/linux/types.h, rcupdate.h,
/// compiler_types.h, asm-generic/rwonce.h), reduced to their essentials.
const PRELUDE: &str = r#"struct callback_head { struct callback_head *next; void (*func)(struct callback_head *head); };
typedef void (*rcu_callback_t)(struct callback_head *head);
typedef void fn_type(struct callback_head *head);
typedef fn_type fn_alias;
rcu_callback_t g_fp = 0;
int was_called;
void designator(struct callback_head *head) { was_called++; }
void designator2(struct callback_head *head) { was_called += 2; }
#define __scalar_type_to_expr_cases(type) unsigned type: (unsigned type)0, signed type: (signed type)0
#define __unqual_scalar_typeof(x) typeof(_Generic((x), char: (char)0, __scalar_type_to_expr_cases(char), __scalar_type_to_expr_cases(short), __scalar_type_to_expr_cases(int), __scalar_type_to_expr_cases(long), __scalar_type_to_expr_cases(long long), default: (x)))
#define __READ_ONCE(x) (*(const volatile __unqual_scalar_typeof(x) *)&(x))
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

const SHAPES: &[(&str, &str)] = &[
    (
        "w9m4b_member",
        "int f(void) { struct callback_head h = { 0, designator }; typeof(h.func) *pp = &h.func; *pp = designator2; return *pp == h.func; }",
    ),
    (
        "w9m4b_read_once",
        "int f(void) { struct callback_head h = { 0, designator }; rcu_callback_t func = __READ_ONCE(h.func); return func == designator; }",
    ),
    (
        "w9m4b_typedef_ptr",
        "int f(void) { rcu_callback_t *pf = &g_fp; *pf = designator; return g_fp == designator; }",
    ),
    (
        "w9m4b_addr_of_object",
        "int f(void) { typeof(&g_fp) p = &g_fp; *p = designator; return g_fp == designator; }",
    ),
    (
        "w9m4b_array_element",
        "rcu_callback_t tab[2] = { 0, 0 }; int f(void) { typeof(tab[0]) *p = &tab[1]; *p = designator; return tab[1] == designator; }",
    ),
    (
        "w9m4b_arrow_member",
        "void take(typeof(((struct callback_head *)0)->func) *p) { *p = designator; } int f(void) { take(&g_fp); return g_fp == designator; }",
    ),
    (
        "w9m4b_fn_type_typedef",
        "int f(void) { fn_type *pf = designator; fn_alias *pa = designator; return pf == pa; }",
    ),
    (
        "w9m4b_typeof_designator",
        "int f(void) { typeof(designator) *pf = designator; return pf == designator; }",
    ),
    (
        "w9m4b_typeof_deref",
        "int f(void) { rcu_callback_t fp = designator; typeof(*fp) *pf = fp; return pf == fp; }",
    ),
];

/// Every pointer-to-function-pointer shape is valid C and passes `check`.
#[test]
fn pointer_to_function_pointer_shapes_pass_check() {
    let mut failed = Vec::new();
    for (tag, body) in SHAPES {
        let src = format!("{PRELUDE}{body}\n");
        let (ok, diags) = check_in(tag, &src);
        if !ok {
            failed.push(format!("{tag}:\n  {}", diags.join("\n  ")));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The same shapes type-check as part of a whole program the VM runs: a
/// store through `typeof(h.func) *` reaches the member, `__READ_ONCE` of
/// the member yields the callable function pointer, and the pointer
/// typedef / `typeof(&fp)` indirections all land on the same function.
#[test]
fn pointer_to_function_pointer_runs_in_the_vm() {
    let src = format!(
        r#"{PRELUDE}int main(void)
{{
	struct callback_head h = {{ 0, designator }};
	typeof(h.func) *pp = &h.func;
	*pp = designator;
	if (h.func != designator) return 1;
	rcu_callback_t func = __READ_ONCE(h.func);
	if (func != designator) return 2;
	func(&h);
	if (was_called != 1) return 3;
	rcu_callback_t *pf = &g_fp;
	*pf = designator;
	typeof(&g_fp) q = &g_fp;
	if (q != &g_fp) return 4;
	*pf = designator2;
	(*q)(&h);
	if (was_called != 3) return 5;
	fn_type *ft = designator;
	if (ft != designator) return 6;
	typeof(designator) *td = designator;
	if (td != designator) return 7;
	return 0;
}}
"#
    );
    assert_eq!(
        vm_run_in("w9m4b_vm", &src),
        0,
        "VM: a nonzero bit marks a failed shape"
    );
}

/// The native `c11-emit` channel runs the member / `__READ_ONCE` / typedef
/// and `typeof` shapes as well (no mutable file-scope object and no
/// indirect call: those are separate native-lane limits).
#[test]
fn pointer_to_function_pointer_runs_natively() {
    let p = TempProject::new("w9m4b_native");
    manifest_in(&p, NATIVE, true);
    p.write(
        "main.c",
        r#"struct callback_head { struct callback_head *next; void (*func)(struct callback_head *head); };
typedef void (*rcu_callback_t)(struct callback_head *head);
typedef void fn_type(struct callback_head *head);
void designator(struct callback_head *head) { }
void designator2(struct callback_head *head) { }
#define __scalar_type_to_expr_cases(type) unsigned type: (unsigned type)0, signed type: (signed type)0
#define __unqual_scalar_typeof(x) typeof(_Generic((x), char: (char)0, __scalar_type_to_expr_cases(char), __scalar_type_to_expr_cases(short), __scalar_type_to_expr_cases(int), __scalar_type_to_expr_cases(long), __scalar_type_to_expr_cases(long long), default: (x)))
#define __READ_ONCE(x) (*(const volatile __unqual_scalar_typeof(x) *)&(x))
int main(void)
{
	struct callback_head h = { 0, designator };
	typeof(h.func) *pp = &h.func;
	*pp = designator2;
	if (h.func != designator2) return 1;
	rcu_callback_t func = __READ_ONCE(h.func);
	if (func != designator2) return 2;
	rcu_callback_t local_fp = 0;
	rcu_callback_t *pf = &local_fp;
	*pf = designator;
	if (local_fp != designator) return 3;
	fn_type *ft = designator;
	if (ft != designator) return 4;
	typeof(designator) *td = designator;
	if (td != designator) return 5;
	return 0;
}
"#,
    );
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w9m4b_native"),
        "w9m4b-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}
