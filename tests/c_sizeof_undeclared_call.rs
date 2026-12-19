//! W9-J7 (ruling W9-H6, user decision 2026-12-19): `sizeof` of a call to an
//! UNDECLARED function is an error. Root cause: the static typer behind
//! `sizeof(expr)` fell back to `int` for every callee it could not type
//! (W9-H3 had kept the pre-fix value), so `sizeof(undeclared(1))` was
//! silently 4 while the evaluated call reports `E-C11-DECLARATION`. In the
//! strict profile (`c11/0.3`) the same fallback made `sizeof(typeof(x))`
//! look accepted: bare `typeof` is not a keyword there, it was an
//! undeclared call.
//!
//! The signature-less builtins of the native profile now carry their real
//! return types instead of the fallback, and a call through a function
//! pointer keeps the pointed-to return type.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19): the matrix program exits 0, and `sizeof(undeclared(1))` is
//! `error: call to undeclared function 'undeclared'` under `-std=gnu11` and
//! `-std=c11` alike (there `sizeof(typeof(1))` is the same error for
//! `typeof`; `__typeof__` is accepted). `utiny-r9` (4684ad43a6d06399)
//! accepted all three with rc=0.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";
const STRICT: &str = "c11/0.3";

/// One `!=` per line; the program exits 0 when every `sizeof` equals the
/// clang-measured value.
const MATRIX: &str = "static long f(void) { return 1; }\n\
int main(void) {\n\
\tint r = 0;\n\
\tint a = 1, b = 2, c = 0;\n\
\tunsigned short h = 1; unsigned u = 1; unsigned long long q = 1;\n\
\tlong (*fp)(void) = f;\n\
\tr += sizeof(__builtin_expect(1L, 1L)) != 8;\n\
\tr += sizeof(__builtin_expect(a, 1)) != 8;\n\
\tr += sizeof(__builtin_bswap16(h)) != 2;\n\
\tr += sizeof(__builtin_bswap32(u)) != 4;\n\
\tr += sizeof(__builtin_bswap64(q)) != 8;\n\
\tr += sizeof(__builtin_clz(u)) != 4;\n\
\tr += sizeof(__builtin_popcountll(q)) != 4;\n\
\tr += sizeof(__builtin_abs(-1)) != 4;\n\
\tr += sizeof(__builtin_add_overflow(a, b, &c)) != 1;\n\
\tr += sizeof((*fp)()) != 8;\n\
\tr += sizeof(fp()) != 8;\n\
\treturn r;\n\
}\n";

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

/// Every `sizeof` of the matrix equals the clang-measured value: builtins by
/// their return types, calls through function pointers by the return type.
#[test]
fn signature_less_builtins_and_pointer_calls_have_their_return_types() {
    assert_eq!(
        vm_run_in("j7_vm", NATIVE, MATRIX),
        0,
        "VM: a nonzero bit marks a wrong sizeof"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn signature_less_builtins_run_natively() {
    let p = TempProject::new("j7_native");
    p.write("main.c", MATRIX);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "j7_native"),
        "j7-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// A call to an undeclared function has no type: the diagnostic the
/// evaluated call reports, in both profiles. A call through an undeclared
/// pointer names the missing pointer (both used to be the silent 4).
#[test]
fn sizeof_of_a_call_to_an_undeclared_function_is_an_error() {
    // (tag, profile, source, acceptable "[CODE]" prefixes, message needle)
    for (tag, profile, src, codes, needle) in [
        (
            "j7_und_native",
            NATIVE,
            "int main(void) { return (int)sizeof(undeclared(1)); }\n",
            &["[E-C11-DECLARATION]"][..],
            "function undeclared is not declared at this point",
        ),
        (
            "j7_und_strict",
            STRICT,
            "int main(void) { int v = 0; return (int)sizeof(typeof(v)); }\n",
            &["[E-C11-DECLARATION]"][..],
            "function typeof is not declared at this point",
        ),
        (
            "j7_und_fp",
            NATIVE,
            "int main(void) { return (int)sizeof((*fp)()); }\n",
            &["[E-C11-DECLARATION]"][..],
            "unknown identifier fp in sizeof",
        ),
    ] {
        let (ok, diags) = check_in(tag, profile, src);
        assert!(!ok, "{tag}: an undeclared callee in sizeof must fail check");
        assert!(
            diags
                .iter()
                .any(|d| { codes.iter().any(|c| d.starts_with(c)) && d.contains(needle) }),
            "{tag}: expected a diagnostic with one of {codes:?} mentioning {needle:?}; got:\n{}",
            diags.join("\n")
        );
    }
}

/// The GNU spelling `__typeof__` is a keyword in the strict profile too, so
/// it is unaffected.
#[test]
fn typeof_spelling_still_works_in_the_strict_profile() {
    let (ok, diags) = check_in(
        "j7_typeof_strict",
        STRICT,
        "int main(void) { int v = 0; return (int)sizeof(__typeof__(v)); }\n",
    );
    assert!(
        ok,
        "`__typeof__` must keep passing check in c11/0.3:\n{}",
        diags.join("\n")
    );
}
