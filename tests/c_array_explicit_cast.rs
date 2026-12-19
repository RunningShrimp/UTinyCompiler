//! W9M-2 (RP14: about 405 kernel TUs contain `E-TYPE-ASSIGN: cannot convert
//! char[1] to unsigned long`; kernel asm-generic/sections.h:159
//! `addr >= (unsigned long)_sdata`, 2026-12-19): an explicit cast whose
//! operand is an array. Root cause: the `Expr::Cast` lowering lowered the
//! operand with `lower_expr`, which for an array lvalue loads the aggregate
//! and returns the array type, and `emit_explicit_cast` only knows
//! pointer→pointer and pointer↔integer, so every other target fell through
//! to the implicit-conversion error. C11 6.5.4p5 with 6.3.2.1p3: an array
//! operand decays to a pointer to its first element first, so the cast is
//! pointer→integer (6.3.2.3p6) or pointer→pointer (6.3.2.3).
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19, fix/w9m2/probe/p1_full.c, b1_extern_vm.c and n*.c): the
//! programs compile (warnings only: `-Wpointer-to-int-cast` for the
//! narrowing `(unsigned int)`/`(int)`) and exit 0; a cast of an array to a
//! floating type, to a struct type or to an array type is an error. `utiny`
//! at a1f4ab8 reported the `E-TYPE-ASSIGN` above (fix/w9m2/red-1.txt).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, Diagnostic, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// File-scope objects are `const`: the native lane rejects mutable ones.
const DECLS: &str = r#"const char table[4] = "abc";
struct rec { int buf[3]; int n; };
const struct rec grec = { { 3, 4, 5 }, 6 };
"#;

/// Bit `n` of the exit status marks a wrong check `n`.
const PROGRAM: &str = r#"int main(void)
{
    int r = 0;
    int a[2] = { 1, 2 };
    struct rec s = { { 7, 8, 9 }, 10 };
    struct rec *sp = &s;

    /* to unsigned integers: the address of the first element */
    r |= ((unsigned long)table != (unsigned long)&table[0]) << 0;
    r |= ((unsigned long)a != (unsigned long)&a[0]) << 1;
    r |= ((unsigned long)s.buf != (unsigned long)&s.buf[0]) << 2;
    r |= ((unsigned long)sp->buf != (unsigned long)&sp->buf[0]) << 3;
    r |= ((unsigned long)grec.buf != (unsigned long)&grec.buf[0]) << 4;
    r |= ((unsigned int)table != (unsigned int)(unsigned long)&table[0]) << 5;

    /* to signed integers */
    r |= ((long)a != (long)&a[0]) << 6;
    r |= ((int)a != (int)&a[0]) << 7;

    /* to _Bool: a non-null pointer is true */
    r |= !(_Bool)a << 8;

    /* the kernel comparison shape */
    r |= ((unsigned long)&a[1] < (unsigned long)a) << 9;

    /* to pointers */
    void *vp = (void *)a;
    char *cp = (char *)table;
    unsigned int *up = (unsigned int *)a;
    r |= (vp != (void *)&a[0]) << 10;
    r |= (cp != &table[0]) << 11;
    r |= (up != (unsigned int *)&a[0]) << 12;
    r |= (*(int *)vp != 1) << 13;

    /* an operand that is already a pointer value keeps working */
    unsigned long sl = (unsigned long)"x";
    r |= (sl == 0) << 14;
    return r;
}
"#;

/// The kernel shape (asm-generic/sections.h:159): an unsized `extern` array
/// in a comparison and as a function result. VM only: the array has no
/// definition in the TU, which the native link would not resolve.
const EXTERN_PROGRAM: &str = r#"extern char _sdata[];
int ge(unsigned long addr) { return addr >= (unsigned long)_sdata; }
unsigned long base(void) { return (unsigned long)_sdata; }
int main(void)
{
    int r = 0;
    r |= (ge((unsigned long)&_sdata[0]) != 1) << 0;
    r |= ((unsigned long)base() != (unsigned long)&_sdata[0]) << 1;
    return r;
}
"#;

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

/// Every array shape casts to its first element's address, in the VM.
#[test]
fn array_casts_equal_the_first_element_address_in_the_vm() {
    let r = vm_run_in("m2_vm", &format!("{DECLS}{PROGRAM}"));
    assert_eq!(r, 0, "VM: bit n set means check n is wrong");
}

/// The kernel shape: an unsized `extern` array in a comparison and as a
/// function result, in the VM.
#[test]
fn extern_unsized_array_casts_in_the_vm() {
    let r = vm_run_in("m2_extern_vm", EXTERN_PROGRAM);
    assert_eq!(r, 0, "VM: bit n set means check n is wrong");
}

/// ... and through the `c11-emit` backend.
#[test]
fn array_casts_run_natively() {
    let p = TempProject::new("m2_native");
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
        native_for(&p, C11_BACKEND, 0, true, "m2_native"),
        "m2-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// `(_Bool)` of a pointer-shaped operand is `operand != 0` (C11 6.3.1.2p1):
/// a pointer, an array and a function designator.
#[test]
fn pointer_shaped_operands_cast_to_bool_in_the_vm() {
    let r = vm_run_in(
        "m2_bool_vm",
        "static int ge2(int x) { return x; }\n\
         int main(void) {\n\
         \x20   int a[2] = { 1, 2 };\n\
         \x20   int *p = 0;\n\
         \x20   return !(_Bool)a + (_Bool)p + !(_Bool)ge2;\n\
         }\n",
    );
    assert_eq!(r, 0, "VM: a nonzero sum marks a wrong (_Bool) cast");
}

/// An array still cannot be cast to a non-scalar type, a floating type or
/// an array type (clang: `used type ... where arithmetic or pointer type is
/// required`, `pointer cannot be cast to type`).
#[test]
fn array_casts_to_non_scalar_and_floating_types_are_still_errors() {
    for (tag, src) in [
        (
            "m2_neg_double",
            "const char table[4] = \"abc\";\n\
             int main(void) { double d = (double)table; return d != 0; }\n",
        ),
        (
            "m2_neg_float",
            "int main(void) { int a[2] = { 1, 2 }; return (float)a != 0; }\n",
        ),
        (
            "m2_neg_struct",
            "struct rec { int buf[3]; };\n\
             char table[4];\n\
             int main(void) { struct rec s = (struct rec)table; return s.buf[0]; }\n",
        ),
        (
            "m2_neg_array",
            "char table[4];\n\
             int main(void) { char *p = (char[4])table; return p != 0; }\n",
        ),
    ] {
        let (ok, diags) = check_in(tag, src);
        assert!(!ok, "{tag}: check must fail");
        assert!(
            diags
                .iter()
                .any(|d| d.starts_with("[E-TYPE-") || d.starts_with("[E-C11-SYNTAX]")),
            "{tag}: expected a type diagnostic; got:\n{}",
            diags.join("\n")
        );
    }
}
