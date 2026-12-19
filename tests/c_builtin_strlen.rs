//! W12-C1 (RP15: 356 kernel TUs contain `E-C11-DECLARATION function
//! __builtin_strlen is not declared at this point`; first error at
//! include/linux/seq_file.h:129 `seq_write(m, s, __builtin_strlen(s));`,
//! 2026-12-19): `__builtin_strlen` with a non-literal argument in a function
//! body. Root cause: the body channel only folded a string-literal argument
//! (`parse_strlen_body`); any other operand reached the ordinary call path,
//! where the builtin name is not a declared function. The same fold typed
//! its result `int`, not `size_t`.
//!
//! Lowering: clang 21.1.8 `-std=gnu11 -O0` emits a call of the C library
//! function `strlen` for a non-constant argument, so the call lowers like
//! `__builtin_memset` (body/lower_mem_call_fn.rs): a TU declaration or
//! definition of `strlen` wins, otherwise the builtin prototype
//! `unsigned long strlen(const char *)` types the call and it joins the
//! external-import path. A string-literal argument folds to a `size_t`
//! constant. The VM has no library `strlen`, so the VM program defines it
//! (as tests/c_freestanding_libcalls.rs does for `memset`); the native lane
//! links the real one.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19, fix/w12c/probe/s*.c): the programs compile without a
//! diagnostic and exit 0. `utiny-r11` (f313d88e6e34f030) reported the
//! `E-C11-DECLARATION` above (fix/w12c/red-1.txt).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, Diagnostic, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};
use std::process::Command;

const NATIVE: &str = "c11-native/0.5";
const STRICT: &str = "c11/0.3";

/// The library `strlen` for the VM program: the VM has no C library, the
/// builtin call has to bind to a TU definition.
const VM_STRLEN: &str = "unsigned long strlen(const char *s)\n\
{\n\
    const char *p = s;\n\
    while (*p)\n\
        p++;\n\
    return (unsigned long)(p - s);\n\
}\n";

/// Bit `n` of the exit status marks a wrong check `n`.
const PROGRAM: &str = r#"static const char gname[] = "abcde";
static unsigned long len_of(const char *s) { return __builtin_strlen(s); }

int main(void)
{
    char buf[8];
    int r = 0;
    buf[0] = 'x'; buf[1] = 0;
    r |= (len_of(gname) != 5) << 0;
    r |= (len_of("") != 0) << 1;
    r |= (len_of(buf) != 1) << 2;
    r |= (__builtin_strlen("xyz") != 3) << 3;
    /* the result is size_t */
    r |= (sizeof(__builtin_strlen("xyz")) != 8) << 4;
    r |= (sizeof(len_of(gname)) != 8) << 5;
    /* the kernel shape: the call is the argument of another call */
    unsigned long n = __builtin_strlen(gname) + 1;
    r |= (n != 6) << 6;
    return r;
}
"#;

/// include/linux/seq_file.h:126-130 (seq_puts), the RP15 first-error shape
/// (`memcpy` declared as <linux/string.h> declares it). `seq_puts` is not
/// `static` (as in fs/seq_file.c): a static-only module emits an empty
/// object through c11-emit, and the exported function is what carries the
/// `strlen` reference into it.
const KERNEL_SEQ_FILE: &str = r#"void *memcpy(void *d, const void *s, unsigned long n);
struct seq_file { char *buf; unsigned int size; unsigned int count; };
static int seq_write(struct seq_file *m, const char *s, unsigned long len)
{
    if (m->count + len < m->size) {
        memcpy(m->buf + m->count, s, len);
        m->count += len;
        return 0;
    }
    return -1;
}
void seq_puts(struct seq_file *m, const char *s)
{
    if (s[0] && !s[1])
        m->count++;
    else
        seq_write(m, s, __builtin_strlen(s));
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

/// Non-literal arguments, the literal fold and its `size_t` type, in the VM.
#[test]
fn strlen_runtime_call_runs_in_the_vm() {
    let p = TempProject::new("w12c1_vm");
    p.write("main.c", &format!("{VM_STRLEN}{PROGRAM}"));
    let outcome = Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("VM must build:\n{}", diag_lines(&e.diagnostics).join("\n")));
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    let r = match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    };
    assert_eq!(r, 0, "VM: bit n set means check n is wrong");
}

/// ... and through the `c11-emit` backend, against the real library
/// `strlen` the emitted C calls.
#[test]
fn strlen_runtime_call_runs_natively() {
    let p = TempProject::new("w12c1_native");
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
        native_for(&p, C11_BACKEND, 0, true, "w12c1_native"),
        "w12c1-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The kernel shape passes `check` in the freestanding native profile
/// without any declaration of `strlen` in the TU.
#[test]
fn kernel_seq_puts_shape_passes_check() {
    let (ok, diags) = check_in("w12c1_kernel", NATIVE, false, KERNEL_SEQ_FILE);
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
}

/// The strict profile (`c11/0.3`) keeps rejecting the GNU builtin, literal
/// argument or not, like every other `__builtin_` gated on the native
/// profile: neither the body fold nor the `lower_call` dispatch runs there.
#[test]
fn strict_profile_keeps_rejecting_the_builtin() {
    for (tag, src) in [
        (
            "w12c1_strict_lit",
            "int main(void) { return __builtin_strlen(\"abc\") != 3; }\n",
        ),
        (
            "w12c1_strict_var",
            "unsigned long f(const char *s) { return __builtin_strlen(s); }\n",
        ),
    ] {
        let (ok, diags) = check_in(tag, STRICT, false, src);
        assert!(!ok, "{tag}: check must fail in {STRICT}");
        assert!(
            diags
                .iter()
                .any(|d| d.starts_with("[E-C11-DECLARATION]") && d.contains("__builtin_strlen")),
            "{tag}: {diags:?}"
        );
    }
}

/// The argument count is checked like any call's.
#[test]
fn wrong_argument_count_is_still_an_error() {
    for (tag, src) in [
        (
            "w12c1_none",
            "int main(void) { return __builtin_strlen() != 0; }\n",
        ),
        (
            "w12c1_two",
            "int main(void) { char b[2]; return __builtin_strlen(b, b) != 0; }\n",
        ),
    ] {
        let (ok, diags) = check_in(tag, NATIVE, false, src);
        assert!(!ok, "{tag}: check must fail");
        assert!(
            diags
                .iter()
                .any(|d| d.starts_with("[E-C11-CALL-TYPE]") || d.starts_with("[E-C11-SYNTAX]")),
            "{tag}: {diags:?}"
        );
    }
}

/// The `utiny` binary under test (the workspace build provides it).
fn utiny_bin() -> std::path::PathBuf {
    option_env!("CARGO_BIN_EXE_utiny")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let exe = std::env::current_exe().expect("current_exe");
            let profile_dir = exe
                .parent()
                .and_then(std::path::Path::parent)
                .expect("profile dir");
            profile_dir.join("utiny")
        })
}

/// The kernel lane itself: the freestanding shape must come out as an
/// object through `c11-emit`. The emitted C always includes `<string.h>`,
/// so the backend must leave `strlen` to the header instead of writing a
/// prototype of its own (`uint64_t strlen(void *)` conflicted with it).
#[test]
fn kernel_seq_puts_shape_emits_an_object() {
    let p = TempProject::new("w12c1_obj");
    p.write("main.c", KERNEL_SEQ_FILE);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    let result = Command::new(utiny_bin())
        .current_dir(p.path())
        .args([
            "build",
            "--manifest",
            "project.json",
            "--out",
            "seq.o",
            "--cache-dir",
            "cache",
            "--target",
            "native",
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--safety-checks",
            "off",
        ])
        .output()
        .expect("spawn utiny");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        result.status.success(),
        "native --emit obj must succeed: {stderr}"
    );
    let object = p.path().join("seq.o");
    assert!(object.is_file(), "the object must exist");
    let nm = Command::new("nm")
        .args(["-u"])
        .arg(&object)
        .output()
        .expect("run nm");
    let undefined = String::from_utf8_lossy(&nm.stdout);
    assert!(
        undefined.contains("strlen"),
        "the object must reference strlen:\n{undefined}"
    );
}
