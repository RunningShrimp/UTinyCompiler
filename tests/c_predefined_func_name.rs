//! W12-C2 (RP15: 66 kernel TUs contain `E-C11-DECLARATION unknown identifier
//! __func__`, 7 first-blocked by it, e.g. drivers/tty/serial/8250/8250_port.c
//! :2341 `dev_info_ratelimited(port->dev, "...")`; include/linux/printk.h
//! :187 `__printk_ratelimit(__func__)` and :445 `.func = __func__`,
//! 2026-12-19): the predefined identifier `__func__` (C11 6.4.2.2) and its
//! GNU synonym `__FUNCTION__`. Root cause: nothing in the front end knew the
//! name, so the body reported it as an undeclared identifier, in `sizeof`
//! and in value position alike.
//!
//! The body parser now rewrites the name to the string literal of the
//! enclosing function's name, which gives every literal context its C
//! meaning: `sizeof(__func__)` is the name length plus the NUL, the value
//! decays to `const char *`, an element has an address. The address of the
//! whole array (`&__func__`) stays unsupported like `&"literal"`.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19, fix/w12c/probe/f*.c): the programs compile without a
//! diagnostic and exit 0. clang rejects `"x" __func__` (a predefined
//! identifier is not a string literal, nothing concatenates) and a
//! parameter named `__func__` (it is a keyword there); utiny keeps the
//! first as an error and lets a parameter shadow the name. `utiny-r11`
//! (f313d88e6e34f030) reported the `E-C11-DECLARATION` above
//! (fix/w12c/red-2.txt).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, Diagnostic, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";
const STRICT: &str = "c11/0.3";

/// Bit `n` of the exit status marks a wrong check `n`.
const PROGRAM: &str = r#"static int ident(void) { return (int)sizeof(__func__); }
static const char *name_of(void) { return __func__; }

int main(void)
{
    int r = 0;
    const char *n = __func__;
    /* "main" plus the NUL */
    r |= (sizeof(__func__) != 5) << 0;
    r |= (n[0] != 'm' || n[4] != 0) << 1;
    r |= (__func__[1] != 'a') << 2;
    r |= ((__func__ + 2)[0] != 'i') << 3;
    r |= (ident() != 6) << 4;
    r |= (name_of()[0] != 'n') << 5;
    r |= (sizeof(__FUNCTION__) != 5) << 6;
    /* the address of an element (drivers/crypto/caam/desc_constr.h:55) */
    const char *e = &__func__[1];
    r |= (*e != 'a') << 7;
    _Static_assert(sizeof(__func__) == 5, "name plus NUL");
    return r;
}
"#;

/// include/linux/printk.h:442-448 (`.func = __func__` of a static `struct
/// pi_entry`) and :187 (`__printk_ratelimit(__func__)`).
const KERNEL_PRINTK_INDEX: &str = r#"struct pi_entry {
    const char *fmt;
    const char *func;
    const char *file;
    unsigned int line;
};
#define __used __attribute__((__used__))
static int starts_with(const char *s, char c) { return s[0] == c; }

int printk_index_wrap(void)
{
    static const struct pi_entry _entry
        __used = {
            .fmt = "x %d",
            .func = __func__,
            .file = "f.c",
            .line = 7,
        };
    if (starts_with(_entry.func, 'p') && starts_with(__func__, 'p'))
        return 0;
    return 1;
}
int main(void) { return printk_index_wrap(); }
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

fn check_in(tag: &str, profile: &str, stdlib: bool, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest_in(&p, profile, stdlib));
    (res.ok, diag_lines(&res.diagnostics))
}

fn vm_run_in(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&manifest_in(&p, NATIVE, true))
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

/// Value, `sizeof`, subscript, `&`, `__FUNCTION__` and the `_Static_assert`,
/// in the VM.
#[test]
fn func_name_contexts_run_in_the_vm() {
    let r = vm_run_in("w12c2_vm", PROGRAM);
    assert_eq!(r, 0, "VM: bit n set means check n is wrong");
}

/// ... and through the `c11-emit` backend.
#[test]
fn func_name_contexts_run_natively() {
    let p = TempProject::new("w12c2_native");
    p.write("main.c", PROGRAM);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| {
            panic!(
                "native channel must build:\n{}",
                diag_lines(&e.diagnostics).join("\n")
            )
        });
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w12c2_native"),
        "w12c2-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The kernel shapes (a static designated initializer and a call argument)
/// pass `check` freestanding, and the VM runs the same source: the static
/// entry holds the real name.
#[test]
fn kernel_printk_index_shapes_pass_check() {
    let (ok, diags) = check_in("w12c2_kernel", NATIVE, false, KERNEL_PRINTK_INDEX);
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
    assert_eq!(
        vm_run_in("w12c2_kernel_vm", KERNEL_PRINTK_INDEX),
        0,
        "VM: the static entry does not hold the function name"
    );
}

/// `__func__` is C11, so the strict profile has it; `__FUNCTION__` is GNU
/// and stays an unknown identifier there, like the other native-only
/// spellings.
#[test]
fn strict_profile_has_func_name_but_not_the_gnu_synonym() {
    let (ok, diags) = check_in(
        "w12c2_strict",
        STRICT,
        false,
        "int main(void) { return sizeof(__func__) - 5; }\n",
    );
    assert!(
        ok,
        "`__func__` must pass check in {STRICT}:\n{}",
        diags.join("\n")
    );
    let (ok, diags) = check_in(
        "w12c2_strict_gnu",
        STRICT,
        false,
        "int main(void) { return sizeof(__FUNCTION__) - 5; }\n",
    );
    assert!(!ok, "`__FUNCTION__` must stay rejected in {STRICT}");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-C11-DECLARATION]") && d.contains("__FUNCTION__")),
        "{diags:?}"
    );
}

/// A predefined identifier is not a string literal: `"x" __func__` does not
/// concatenate (clang: `expected ';' at end of declaration`).
#[test]
fn func_name_does_not_concatenate_with_a_string_literal() {
    let (ok, diags) = check_in(
        "w12c2_concat",
        NATIVE,
        false,
        "int main(void) { const char *p = \"x\" __func__; return p[0] != 'x'; }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags.iter().any(|d| d.starts_with("[E-C11-SYNTAX]")),
        "{diags:?}"
    );
}

/// A file-scope initializer is lowered by the synthetic module initializer,
/// which has no enclosing function: `__func__` there stays the unknown
/// identifier it was (clang only warns, `-Wpredefined-identifier-outside-
/// function`).
#[test]
fn file_scope_initializer_keeps_rejecting_the_name() {
    for (tag, src) in [
        (
            "w12c2_file_ptr",
            "const char *g = __func__;\nint main(void) { return g[0] != 0; }\n",
        ),
        (
            "w12c2_file_array",
            "static const char g[] = __func__;\nint main(void) { return g[0]; }\n",
        ),
    ] {
        let (ok, diags) = check_in(tag, NATIVE, false, src);
        assert!(!ok, "{tag}: check must fail, got {diags:?}");
        assert!(
            diags
                .iter()
                .any(|d| d.starts_with("[E-C11-DECLARATION]") && d.contains("__func__")),
            "{tag}: {diags:?}"
        );
    }
}
