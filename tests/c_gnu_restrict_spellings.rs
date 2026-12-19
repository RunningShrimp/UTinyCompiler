//! W9-J2: GNU `__restrict__` and `__restrict` are the `restrict` keyword
//! (2026-12-19). Root cause: `canonical_keyword` mapped the other GNU
//! double-underscore spellings (`__signed__`, `__const__`, `__volatile__`,
//! `__inline__`, `__alignof__`, `__typeof__`, `__auto_type`) to their
//! canonical keywords for every profile but not these two, so they tokenized
//! as identifiers: `char *__restrict__ d` parsed `__restrict__` as the
//! declarator name and reported `expected symbol ,` at `d`, while
//! `int __restrict__ = 1;` was accepted as a variable definition.
//!
//! Reference: clang 21.1.8 x86_64 (probe 2026-12-19): `-std=gnu11 -Wall
//! -Wextra` compiles and runs both programs without a diagnostic,
//! `-std=c11 -pedantic-errors` accepts the spellings as well, and
//! `int __restrict__ = 1;` is `error: expected identifier or '('` under
//! `-std=c11`. `utiny-r9` (4684ad43a6d06399) rejected both programs and
//! accepted the third.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";
const STRICT: &str = "c11/0.3";

const PARAMS: &str = r#"char *mycpy(char *__restrict__ d, const char *__restrict__ s)
{
    while ((*d++ = *s++) != 0) {}
    return d;
}
static char *mycpy2(char *__restrict d, const char *__restrict s) { return mycpy(d, s); }
static char *mycpy3(char * __restrict__ d, const char * __restrict s) { return mycpy2(d, s); }
int main(void) { char b[8]; char *q = mycpy3(b, "xy"); return (q == b + 3 && b[0] == 'x' && b[1] == 'y' && b[2] == 0) ? 0 : 1; }
"#;

const LOCALS: &str = r#"typedef char *__restrict__ rp;
static int f(int *__restrict__ a, int * __restrict b) { return *a + *b; }
int main(void) {
    int a[2] = { 1, 2 };
    int b[2] = { 3, 4 };
    int *__restrict__ p = a;
    rp q = (char *)b;
    return f(p, b) == 4 && *q == 3 ? 0 : 1;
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

/// Both spellings after a pointer star, in prototypes, definitions and
/// local/typedef declarators.
#[test]
fn restrict_spellings_in_prototypes_definitions_and_pointers() {
    assert_eq!(vm_run_in("j2_params", NATIVE, PARAMS), 0, "VM: parameters");
    assert_eq!(
        vm_run_in("j2_locals", NATIVE, LOCALS),
        0,
        "VM: locals and typedefs"
    );
}

/// ... through the `c11-emit` backend.
#[test]
fn restrict_spellings_run_natively() {
    let p = TempProject::new("j2_native");
    p.write("main.c", LOCALS);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "j2_native"),
        "j2-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// Like `__const__`, the spelling is the keyword in the strict profile too
/// (clang: accepted under `-std=c11 -pedantic-errors`).
#[test]
fn the_spellings_are_keywords_in_the_strict_profile_too() {
    assert_eq!(vm_run_in("j2_strict", STRICT, PARAMS), 0, "VM: strict");
}

/// ... so they are no longer available as identifiers.
#[test]
fn the_spellings_are_keywords_not_identifiers() {
    for (tag, src) in [
        (
            "j2_ident1",
            "int main(void) { int __restrict__ = 1; return __restrict__; }\n",
        ),
        (
            "j2_ident2",
            "int main(void) { int __restrict = 1; return __restrict; }\n",
        ),
    ] {
        let (ok, diags) = check_in(tag, NATIVE, src);
        assert!(
            !ok,
            "{tag}: a keyword used as an identifier must fail:\n{}",
            diags.join("\n")
        );
    }
}
