//! W9L-A1 (W9K recon k06/k05; RP13 cluster "bpf.h:2505:40 expected ',' or ')'
//! in typeof(...) call arguments": about 100 kernel TUs first-blocked, 517
//! containing it, 2026-12-19): `typeof(<call>)` whose argument is a compound
//! literal. Root cause: `typeof_expr_paren` returned as soon as it had parsed
//! `( type-name )` as a cast and never consumed the `{ ... }` of a compound
//! literal, so `typeof_expr_call`'s argument loop met `{` and reported
//! `expected ',' or ')' in typeof(...) call arguments`. The kernel's
//! `kzalloc()` expands to `typeof(_kzalloc_noprof(size, flags,
//! ((kmalloc_token_t){}))) _res;` (include/linux/slab.h, alloc_hooks).
//!
//! The type of the operand is the call's return type, never the compound
//! literal's: `k1c` pins `typeof(take((struct pair){1, 2}))` to `int` for an
//! `int`-returning `take`.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19, fix/w9la/probe/p6_k1_check.c and p7_k1_run.c): no error,
//! only `-Wunneeded-internal-declaration` / `-Wunused-function` warnings
//! for the declarations no evaluated code calls; the run program exits 0.
//! `utiny-r10` (debug build of 3a57d52, sha16 dc3d914a3c0d2b37) reported
//! the K1 error at the first `typeof` of the file.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, Diagnostic, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// `f` returns an aggregate and `al` a `void *`: both are declared only and
/// referenced from unevaluated operands, because the native lane rejects a
/// defined function that returns an aggregate (`E-LIR-UNSUPPORTED-TYPE`),
/// unrelated to K1.
const DECLS: &str = "struct pair { int a, b; };\n\
typedef struct { int x; } token_t;\n\
static struct pair f(struct pair p);\n\
static int take(struct pair p) { return p.a + p.b; }\n\
static long two(struct pair a, struct pair b) { return a.a + b.b; }\n\
static void *al(unsigned long n, unsigned int flags, token_t t);\n\
static void *al4(unsigned long n, unsigned int flags, int node, token_t t);\n\
static int dummy;\n";

/// The static shapes: the type is the call's return type, for one and two
/// arguments, the parenthesized `((token_t){})` spelling of the kernel, a
/// designated initializer and the compound literal's call itself as an
/// argument.
const STATIC_PURE: &str = "_Static_assert(sizeof(typeof(f((struct pair){1, 2}))) == sizeof(struct pair), \"k1\");\n\
typedef typeof(f((struct pair){1, 2})) pair_by_call;\n\
_Static_assert(sizeof(pair_by_call) == 8, \"k1b\");\n\
_Static_assert(sizeof(typeof(take((struct pair){1, 2}))) == sizeof(int), \"k1c\");\n\
_Static_assert(sizeof(typeof(two((struct pair){1, 2}, (struct pair){3, 4}))) == sizeof(long), \"k1d\");\n\
_Static_assert(sizeof(typeof(al(1, 2, ((token_t){})))) == sizeof(void *), \"k1f\");\n\
_Static_assert(sizeof(typeof(take(f((struct pair){1, 2})))) == sizeof(int), \"k1h\");\n\
_Static_assert(sizeof(typeof(al(1, 2, (token_t){ .x = 7 }))) == sizeof(void *), \"k1i\");\n\
_Static_assert(sizeof(typeof(al4(1, 2, ((void)(dummy), 0), ((token_t){})))) == sizeof(void *), \"k1j\");\n";

/// The evaluated shapes; bit `n` of the exit status marks a wrong check `n`.
const PROGRAM: &str = "int main(void) {\n\
    int r = 0;\n\
    typeof(take((struct pair){1, 2})) i = take((struct pair){ .a = 3, .b = 4 });\n\
    r |= (i != 7) << 0;\n\
    typeof(f((struct pair){1, 2})) v = { 5, 6 };\n\
    r |= (v.a != 5) << 1;\n\
    r |= (v.b != 6) << 2;\n\
    r |= (sizeof(typeof(f((struct pair){1, 2}))) != sizeof(struct pair)) << 3;\n\
    r |= (sizeof(typeof(take((struct pair){1, 2}))) != sizeof(int)) << 4;\n\
    r |= (take((struct pair){1, 2}) != 3) << 5;\n\
    r |= (two((struct pair){1, 2}, (struct pair){3, 4}) != 5) << 6;\n\
    return r;\n\
}\n";

fn manifest_in(p: &TempProject, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

/// `[CODE] line:column message`, one entry per diagnostic.
fn diag_lines(diags: &[Diagnostic]) -> Vec<String> {
    diags
        .iter()
        .map(|d| {
            let at = d
                .location
                .as_ref()
                .map(|l| format!("{}:{}", l.line, l.column))
                .unwrap_or_default();
            format!("[{}] {at} {}", d.code, d.message)
        })
        .collect()
}

fn check_in(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest_in(&p, false));
    (res.ok, diag_lines(&res.diagnostics))
}

fn vm_run_in(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&manifest_in(&p, true))
        .unwrap_or_else(|e| {
            panic!(
                "{tag} must build:\n{}",
                diag_lines(&e.diagnostics).join("\n")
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

/// The minimal kernel shape (k06) and the static matrix pass `check`.
#[test]
fn compound_literal_arguments_pass_check() {
    let (ok, diags) = check_in(
        "l1_check",
        &format!(
            "{DECLS}\
             static inline int g(void) {{\n\
             \x20   typeof(take((struct pair){{ .a = 1, .b = 2 }})) v = take((struct pair){{ .a = 1, .b = 2 }});\n\
             \x20   return v;\n\
             }}\n\
             int main(void) {{ return 0; }}\n\
             {STATIC_PURE}"
        ),
    );
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
}

/// A compound literal still has to be followed by `,` or `)`: the fix
/// consumes one balanced initializer, it does not skip the argument list.
/// What follows the initializer is a call on the literal, which is not a
/// function.
#[test]
fn a_missing_comma_after_a_compound_literal_is_still_an_error() {
    let (ok, diags) = check_in(
        "l1_nocomma",
        &format!(
            "{DECLS}\
             int main(void) {{ return (int)sizeof(typeof(two((struct pair){{1, 2}} (struct pair){{3, 4}}))); }}\n"
        ),
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-C11-SYNTAX]") && d.contains("typeof")),
        "{diags:?}"
    );
}

/// The evaluated shapes: declared objects and call values, in the VM.
#[test]
fn compound_literal_arguments_run_in_the_vm() {
    let r = vm_run_in("l1_vm", &format!("{DECLS}{PROGRAM}"));
    assert_eq!(r, 0, "VM: bit n set means check n is wrong");
}

/// ... and through the `c11-emit` backend.
#[test]
fn compound_literal_arguments_run_natively() {
    let p = TempProject::new("l1_native");
    p.write("main.c", &format!("{DECLS}{PROGRAM}"));
    Session::new()
        .build(&manifest_in(&p, true))
        .unwrap_or_else(|e| {
            panic!(
                "native channel must build:\n{}",
                diag_lines(&e.diagnostics).join("\n")
            )
        });
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "l1_native"),
        "l1-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}
