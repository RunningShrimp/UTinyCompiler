//! r18 card 32: Linux `scoped_guard()` / `scoped_cond_guard()` expand to
//! constant-true `for` loops whose only `break` lives in a label block that
//! is unreachable unless the body falls through to the post `goto`.
//!
//! Positive shapes mirror `include/linux/cleanup.h` and the failures seen in
//! `fs/open.c` (`scoped_guard(super_write, ...)`) and `mm/vmalloc.c`
//! (`scoped_cond_guard(mmap_read_lock_try, return 0, ...)`); the negative
//! cases keep reporting real missing returns, including the guarded body
//! that can fall through.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn diags_of(out: &utiny_compiler::CheckOutcome) -> Vec<String> {
    out.diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect()
}

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(out.ok, "{tag}: check must accept the TU, got {diags:?}");
}

fn check_missing_return(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-MISSING-RETURN"),
        "{tag}: check must reject the TU with E-CHECK-MISSING-RETURN, got {diags:?}"
    );
}

const SCOPED_GUARD_MACRO: &str = r#"
#define DEFINE_CLASS_IS_CONDITIONAL(_name, _is_cond) \
    static const _Bool class_##_name##_is_conditional = _is_cond

static int g;
static void *class_demo_lock_ptr(void *p) { return p; }
DEFINE_CLASS_IS_CONDITIONAL(demo, 0);

#define __scoped_guard(_name, _label, args...) \
    for (void *scope = (args); \
         class_##_name##_lock_ptr(&scope) || !class_##_name##_is_conditional; \
         ({ goto _label; })) \
        if (0) { \
_label: \
            break; \
        } else
#define scoped_guard(_name, args...) __scoped_guard(_name, l_##_name, args)
"#;

const SCOPED_COND_GUARD_MACRO: &str = r#"
#define true 1
#define false 0
static void *class_try_lock_ptr(void *p) { return p; }
static const _Bool class_try_is_conditional = 1;

#define __scoped_cond_guard(_name, _fail, _label, args...) \
    for (void *scope = (args); true; ({ goto _label; })) \
        if (!class_##_name##_lock_ptr(&scope)) { \
            _fail; \
_label: \
            break; \
        } else
#define scoped_cond_guard(_name, _fail, args...) \
    __scoped_cond_guard(_name, _fail, c_##_name, args)
"#;

#[test]
fn scoped_guard_macro_expansion_check_is_clean() {
    let src = format!(
        "{SCOPED_GUARD_MACRO}\n\
static int guarded(void)\n\
{{\n\
    scoped_guard(demo, &g)\n\
        return 42;\n\
}}\n\
int main(void) {{ return guarded(); }}\n"
    );
    check_clean("scoped-guard-macro", &src);
}

#[test]
fn scoped_cond_guard_macro_expansion_check_is_clean() {
    let src = format!(
        "static int g;\n{SCOPED_COND_GUARD_MACRO}\n\
static int try_guarded(int x)\n\
{{\n\
    scoped_cond_guard(try, return 0, &g) {{\n\
        if (!x)\n\
            return 0;\n\
        return 7;\n\
    }}\n\
}}\n\
int main(void) {{ return try_guarded(1); }}\n"
    );
    check_clean("scoped-cond-guard-macro", &src);
}

#[test]
fn constant_true_or_loop_with_dead_label_break_terminates() {
    let src = "\
static int f(void)
{
    for (int scope = 0; scope || 1; ({ goto out; }))
        if (0) {
out:
            break;
        } else
            return 42;
}
int main(void) { return f(); }
";
    check_clean("or-true-loop", src);
}

#[test]
fn scoped_guard_macros_run_in_the_vm() {
    let src = format!(
        "{SCOPED_GUARD_MACRO}\n\
{SCOPED_COND_GUARD_MACRO}\n\
static int guarded(void)\n\
{{\n\
    scoped_guard(demo, &g)\n\
        return 42;\n\
}}\n\
static int try_guarded(int x)\n\
{{\n\
    scoped_cond_guard(try, return 0, &g) {{\n\
        if (!x)\n\
            return 0;\n\
        return 7;\n\
    }}\n\
}}\n\
int main(void) {{ return (guarded() == 42 && try_guarded(1) == 7) ? 0 : 1; }}\n"
    );
    let p = TempProject::new("scoped-guard-vm");
    p.write("main.c", &src);
    let outcome = Session::new().build(&manifest_in(&p)).expect("must build");
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    let ret = match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => -1,
    };
    assert_eq!(ret, 0, "guard functions must return their body values");
}

#[test]
fn scoped_guard_fallthrough_body_still_requires_return() {
    let src = format!(
        "{SCOPED_GUARD_MACRO}\n\
static int falls_through(void)\n\
{{\n\
    scoped_guard(demo, &g) {{\n\
        g = 1;\n\
    }}\n\
}}\n\
int main(void) {{ return falls_through(); }}\n"
    );
    check_missing_return("scoped-guard-fallthrough", &src);
}

#[test]
fn for_true_with_break_still_requires_return() {
    let src = "\
static int broken(void)
{
    for (int i = 0; 1; ) {
        break;
    }
}
int main(void) { return broken(); }
";
    check_missing_return("for-true-break", src);
}

#[test]
fn finite_for_loop_still_requires_return() {
    let src = "\
static int finite(void)
{
    for (int i = 0; i < 3; i++) {
    }
}
int main(void) { return finite(); }
";
    check_missing_return("finite-for", src);
}

#[test]
fn do_while_with_break_still_requires_return() {
    let src = "\
static int broken(void)
{
    do {
        break;
    } while (1);
}
int main(void) { return broken(); }
";
    check_missing_return("do-while-break", src);
}

#[test]
fn cast_truncated_global_truth_not_constant() {
    let char_src = "\
static const int Z = 256;
int f(void) { for (; (char)Z; ) { } }
int main(void) { return f(); }
";
    check_missing_return("cast-trunc-char", char_src);
    let uchar_src = "\
static const int Z = 256;
int f(void) { for (; (unsigned char)Z; ) { } }
int main(void) { return f(); }
";
    check_missing_return("cast-trunc-uchar", uchar_src);
}

#[test]
fn local_shadow_global_truth_not_constant() {
    let src = "\
static const _Bool C = 1;
int f(int x) { int C = x; for (; C; ) { } }
int main(void) { return f(0); }
";
    check_missing_return("local-shadow-global", src);
}

#[test]
fn param_shadow_global_truth_not_constant() {
    let src = "\
static const _Bool C = 1;
int f(int C) { for (; C; ) { } }
int main(void) { return f(0); }
";
    check_missing_return("param-shadow-global", src);
}

#[test]
fn volatile_const_global_truth_not_constant() {
    let bool_src = "\
static const volatile _Bool C = 1;
int f(void) { for (; C; ) { } }
int main(void) { return f(); }
";
    check_missing_return("volatile-const-bool", bool_src);
    let int_src = "\
static const volatile int V = 7;
int f(void) { for (; V; ) { } }
int main(void) { return f(); }
";
    check_missing_return("volatile-const-int", int_src);
}

#[test]
fn goto_out_no_return_diagnostic() {
    let src = "\
int f(void) { for (int i = 0; 1; ) { goto out; } out: ; }
int main(void) { return f(); }
";
    check_missing_return("goto-out-no-return", src);
}

#[test]
fn enum_shadow_param_compound_truth_not_constant() {
    let src = "\
enum { Z = 1 };
int f(int Z) { for (; Z + 0; ) { } }
int main(void) { return f(0); }
";
    check_missing_return("enum-shadow-param-add", src);
}

#[test]
fn enum_shadow_local_compound_truth_not_constant() {
    let src = "\
enum { Z = 1 };
int f(void) { int Z = 0; for (; Z + 0; ) { } }
int main(void) { return f(); }
";
    check_missing_return("enum-shadow-local-add", src);
}

#[test]
fn enum_shadow_param_equality_truth_not_constant() {
    let src = "\
enum { Z = 1 };
int f(int Z) { for (; Z == 1; ) { } }
int main(void) { return f(0); }
";
    check_missing_return("enum-shadow-param-eq", src);
}

#[test]
fn enum_shadow_local_inequality_truth_not_constant() {
    let src = "\
enum { Z = 1 };
int f(void) { int Z = 0; for (; Z != 0; ) { } }
int main(void) { return f(); }
";
    check_missing_return("enum-shadow-local-ne", src);
    let block_src = "\
enum { Z = 1 };
int f(void) { { int Z = 0; for (; Z != 0; ) { } } }
int main(void) { return f(); }
";
    check_missing_return("enum-shadow-block-ne", block_src);
}
