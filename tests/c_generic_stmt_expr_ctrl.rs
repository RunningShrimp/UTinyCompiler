//! W9L-E1: a GNU statement expression has the type of its last expression
//! statement, so a `_Generic` whose controlling expression is a statement
//! expression selects by that type (C11 6.5.1.1p2; GCC: "the value of the
//! statement expression is the value of the last expression statement").
//! Root cause: `infer_generic_ctrl_type` typed every statement expression
//! `int`, so the kernel's `__local_lock_acquire` (local_lock_internal.h:109,
//! `_Generic((lock), local_trylock_t *: ..., local_lock_t *: (void)0)` where
//! `lock` is `this_cpu_ptr(...)`, a statement expression) reported
//! `E-C11-GENERIC-NO-MATCH: controlling expression type int has no matching
//! _Generic association` — an error in 603 of the 810 probed TUs (RP13,
//! local_lock.h:84:57) — and a selection with a `default` arm silently took
//! the `default`.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19): the program below exits 0.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

const PROGRAM: &str = r#"typedef struct { int acquired; int owner; } local_lock_t;
typedef struct { int acquired; } local_trylock_t;
extern int externally_defined(void);
typedef int (*fn_t)(void);

/* arch/x86/include/asm/percpu.h:62 arch_raw_cpu_ptr in its own spelling (the
 * two sparse attributes emptied, the per-cpu offset a constant), through
 * percpu-defs.h raw_cpu_ptr / this_cpu_ptr and local_lock_internal.h:338
 * __this_cpu_local_lock: the value is a cast to `TYPEOF_UNQUAL(*ptr) *`, so
 * the pointer type survives. */
#define TYPEOF_UNQUAL(x) __typeof_unqual__(x)
#define __force
#define __kernel
#define raw_cpu_read_long(p) (0UL)
#define arch_raw_cpu_ptr(_ptr) \
	({ \
		unsigned long tcp_ptr__ = raw_cpu_read_long(this_cpu_off); \
		tcp_ptr__ += (__force unsigned long)(_ptr); \
		(TYPEOF_UNQUAL(*(_ptr)) __force __kernel *)tcp_ptr__; \
	})
#define __verify_pcpu_ptr(ptr) do { (void)(ptr); } while (0)
#define raw_cpu_ptr(ptr) \
	({ \
		__verify_pcpu_ptr(ptr); \
		arch_raw_cpu_ptr(ptr); \
	})
#define this_cpu_ptr(ptr) raw_cpu_ptr(ptr)
#define __this_cpu_local_lock(base) this_cpu_ptr(base)

#define lockdep_assert(x) ((void)(x))
#define WRITE_ONCE(x, val) (*(volatile typeof(x) *)&(x) = (val))
#define __local_lock_acquire(lock) \
	do { \
		local_trylock_t *__tl; \
		local_lock_t *__l; \
		__l = (local_lock_t *)(lock); \
		__tl = (local_trylock_t *)__l; \
		_Generic((lock), \
			local_trylock_t *: ({ \
				lockdep_assert(__tl->acquired == 0); \
				WRITE_ONCE(__tl->acquired, 1); \
			}), \
			local_lock_t *: (void)0); \
	} while (0)

int select_stmt(local_lock_t *lock) { return _Generic(({ lock; }), local_trylock_t *: 1, local_lock_t *: 2, default: 3); }
int select_double(void) { return _Generic(({ 1.0; }), int: 1, double: 2, default: 3); }
int select_int(void) { return _Generic(({ int x = 1; x; }), double: 1, int: 2, default: 3); }
int select_percpu(local_lock_t *lock) { return _Generic(this_cpu_ptr(lock), local_trylock_t *: 1, local_lock_t *: 2, default: 3); }
int select_decl_last(local_lock_t *lock) { return _Generic(({ local_lock_t *q = lock; int z; }), void: 1, default: 3); }
int select_trailing_semi(void) { int r = 0; return _Generic(({ r = 1; }), void: 1, int: 2, default: 3); }
int select_fn(void) { return _Generic(externally_defined, fn_t: 1, default: 2); }
int select_array(void) { int a[4] = { 1, 2, 3, 4 }; return _Generic(a, int *: 1, default: 2); }
struct guarded { int pad; local_lock_t lock; };
void acquire(local_lock_t *lock) { __local_lock_acquire(__this_cpu_local_lock(lock)); }
void acquire_member(struct guarded *g) { __local_lock_acquire(__this_cpu_local_lock(&g->lock)); }
void acquire_try(local_trylock_t *tl) { __local_lock_acquire(tl); }
int externally_defined(void) { return 7; }

int main(void)
{
	local_lock_t lk = { 0, 0 };
	local_trylock_t tl = { 0 };
	int r = 0;
	r += select_stmt(&lk) != 2;
	r += select_double() != 2;
	r += select_int() != 2;
	r += select_percpu(&lk) != 2;
	r += select_decl_last(&lk) != 1;
	r += select_trailing_semi() != 2;
	r += select_fn() != 1;
	r += select_array() != 1;
	struct guarded gd = { 1, { 0, 0 } };
	acquire(&lk);
	r += lk.acquired != 0;
	acquire_member(&gd);
	r += gd.lock.acquired != 0 || gd.pad != 1;
	acquire_try(&tl);
	r += tl.acquired != 1;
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

fn check_in(tag: &str, profile: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest_in(&p, profile, false));
    (
        res.ok,
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect(),
    )
}

fn vm_run_in(tag: &str, profile: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&manifest_in(&p, profile, true))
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

/// A statement expression selects by the type of its last expression
/// statement (a struct pointer, `double`, `int`, the `typeof`-typed per-cpu
/// pointer); a last statement that is a declaration has no value, so `void`
/// matches. One bit per wrong selection or effect.
#[test]
fn statement_expression_selects_by_its_last_expression_type() {
    assert_eq!(
        vm_run_in("w9le1_vm", NATIVE, PROGRAM),
        0,
        "VM: a nonzero bit marks a wrong _Generic selection"
    );
}

/// The kernel's `__local_lock_acquire` with a `this_cpu_ptr(...)` lock
/// passes check: no `E-C11-GENERIC-NO-MATCH` on the statement expression.
#[test]
fn local_lock_acquire_with_a_statement_expression_passes_check() {
    let (ok, diags) = check_in("w9le1_check", NATIVE, PROGRAM);
    assert!(
        ok,
        "`_Generic` with a statement-expression controlling expression must pass check:\n{}",
        diags.join("\n")
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn selection_runs_natively() {
    let p = TempProject::new("w9le1_native");
    p.write("main.c", PROGRAM);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w9le1_native"),
        "w9le1-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// A controlling expression whose type is not known is an error naming the
/// missing name — never a silent match of `int` (the W9-H3 rule for
/// `sizeof`): before, `_Generic(undeclared, int: 1)` evaluated to 1.
#[test]
fn an_untyped_controlling_expression_is_an_error() {
    let (ok, diags) = check_in(
        "w9le1_unknown",
        NATIVE,
        "int main(void) { return _Generic(undeclared_name, int: 1, default: 2); }\n",
    );
    assert!(
        !ok,
        "an undeclared name in the controlling expression must fail check"
    );
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-C11-DECLARATION]") && d.contains("undeclared_name")),
        "expected E-C11-DECLARATION naming undeclared_name; got:\n{}",
        diags.join("\n")
    );
}
