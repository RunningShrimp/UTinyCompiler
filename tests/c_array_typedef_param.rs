//! W9L-C2: a parameter whose declared type is a typedef-name of an
//! array type adjusts to a pointer to the element (C11 6.7.6.3p7) —
//! kernel cpumask.h:1117 `void free_cpumask_var(cpumask_var_t mask)` with
//! `cpumask_var_t = struct cpumask[1]` (CONFIG_CPUMASK_OFFSTACK off),
//! 2026-12-19. Root cause: the parameter adjustment hung only on the
//! declarator suffix (`T name[N]` drops the `[...]` group) and on the
//! incomplete-array typedef-name (W5-B); a *sized* array type arriving
//! through a typedef-name reached neither when the declarator had no
//! suffix, so the parameter kept `struct cpumask[1]` and every call
//! reported `E-TYPE-ASSIGN: cannot convert struct cpumask* to struct
//! cpumask[1]` (69 TUs first error, 653 containing, rp13).
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19): the program below compiles (two
//! `-Wsizeof-array-argument` warnings, which state the adjustment) and
//! exits 0. `utiny` r10 (3a57d52) rejected both calls with
//! `cannot convert struct cpumask* to struct cpumask[1]`.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// The k09 shape (kernel cpumask.h:1117 and its DEFINE_FREE user), the
/// pointer semantics of the adjusted parameter, and the two array
/// parameter spellings whose behaviour must not change. A nonzero return
/// bit marks a wrong value.
const PROGRAM: &str = r#"struct cpumask { unsigned long bits[1]; };
typedef struct cpumask cpumask_var_t[1];
typedef int Row[3];
#define __always_inline inline

static __always_inline void free_cpumask_var(cpumask_var_t mask)
{
	(void)mask;
}
#define DEFINE_FREE(_name, _type, _free) \
	static __always_inline void __free_##_name(void *p) { _type _T = *(_type *)p; _free; }

DEFINE_FREE(free_cpumask_var, struct cpumask *, if (_T) free_cpumask_var(_T))

static inline void by_value(struct cpumask *m)
{
	free_cpumask_var(m);
}

/* The adjusted parameter is a pointer to the element. */
static unsigned long read_first(cpumask_var_t mask)
{
	return mask->bits[0];
}
static void write_first(cpumask_var_t mask, unsigned long v)
{
	mask[0].bits[0] = v;
}
static int sum_row(Row r)
{
	return r[0] + r[1] + r[2];
}
static unsigned long sizes(cpumask_var_t mask, Row r)
{
	return sizeof(mask) + sizeof(r);
}

/* `T name[N]` / `T name[]` keep their behaviour. */
static void g(int a[4]) { a[2] += 40; }
static void h(int a[]) { a[3] += 7; }

int main(void)
{
	int r = 0;
	struct cpumask cm;
	struct cpumask *handle = &cm;
	int a[4] = { 1, 2, 3, 4 };
	int row[3] = { 5, 6, 7 };
	cpumask_var_t own;

	cm.bits[0] = 0;
	by_value(&cm);
	__free_free_cpumask_var(&handle);
	write_first(&cm, 42);
	r += cm.bits[0] != 42;
	r += read_first(&cm) != 42;
	write_first(&cm, 7);
	r += cm.bits[0] != 7;
	r += sizes(&cm, row) != 16;
	r += sum_row(row) != 18;
	g(a);
	h(a);
	r += a[2] != 43;
	r += a[3] != 11;
	own[0].bits[0] = 5;
	r += own[0].bits[0] != 5;
	r += sizeof(own) != sizeof(struct cpumask);
	r += sizeof(cpumask_var_t) != sizeof(struct cpumask);
	return r;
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

/// The typedef-array parameter is a pointer: both k09 calls pass, the
/// parameter reads and writes through it, `sizeof` of the parameter is
/// the pointer size while the typedef-name still denotes the array type,
/// and the `[N]` / `[]` spellings behave as before.
#[test]
fn array_typedef_parameter_is_a_pointer_in_the_vm() {
    assert_eq!(
        vm_run_in("w9lc2_vm", PROGRAM),
        0,
        "VM: a nonzero bit marks a wrong value"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn array_typedef_parameter_is_a_pointer_natively() {
    let p = TempProject::new("w9lc2_native");
    p.write("main.c", PROGRAM);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w9lc2_native"),
        "w9lc2-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The program passes `check` without a diagnostic.
#[test]
fn array_typedef_parameters_pass_check() {
    let (ok, diags) = check_in("w9lc2_check", PROGRAM);
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
}

/// The type-only parameter list of a function-pointer declarator stays
/// accepted with the typedef-array parameter (it was accepted before the
/// fix too — the initializer compatibility check there is lenient — so
/// this is a regression guard, not a red/green discriminator).
#[test]
fn the_function_pointer_parameter_list_adjusts_too() {
    let (ok, diags) = check_in(
        "w9lc2_fp",
        "struct cpumask { unsigned long bits[1]; };\n\
         typedef struct cpumask cpumask_var_t[1];\n\
         static void free_cpumask_var(cpumask_var_t mask) { (void)mask; }\n\
         static void (*const free_fn)(cpumask_var_t) = free_cpumask_var;\n\
         int main(void) { return 0; }\n",
    );
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
}

/// The adjustment is to `struct cpumask *`, not to anything pointer-like:
/// a foreign pointer argument is still refused.
#[test]
fn a_foreign_pointer_argument_is_still_refused() {
    let (ok, diags) = check_in(
        "w9lc2_bad",
        "struct cpumask { unsigned long bits[1]; };\n\
         typedef struct cpumask cpumask_var_t[1];\n\
         static void f(cpumask_var_t mask) { (void)mask; }\n\
         int main(void) { int *ip = 0; f(ip); return 0; }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-TYPE-ASSIGN]") && d.contains("struct cpumask*")),
        "expected E-TYPE-ASSIGN against struct cpumask*; got:\n{}",
        diags.join("\n")
    );
}
