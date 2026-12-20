//! W5-K1 declarator forms red/green suite (AC-STD-NATIVE-18):
//! (A) function-pointer declarators whose own parameter list contains
//! function-pointer parameters (struct member, file-scope variable, typedef,
//! named/unnamed/abstract inner declarators), and (B) GNU attributes
//! appearing between the declarator `(` and the `*` of a function-pointer
//! declarator (parameter, file-scope variable, typedef, struct-member
//! positions). Judge: clang -std=gnu11 (21.1.8); expected stdout measured
//! 2026-12-18 (evidence: /home/admi/utiny-work/fix/w5k1/clang-positions.txt
//! and probes/b2-host,b3-host,b4-host). Functions bind to pointers through
//! the bare function designator (`fp = impl;`), the form the c11 body layer
//! resolves (tests/c11_fn_type_typedef.rs N-10); attribute tokens carry no
//! lowering semantics (W4-A convention: plain skip at declarator positions).
//! RED STATE (baseline e15325b): all W5K1-A/B build tests failed with
//! E-C11-SYNTAX "expected symbol ," / "expected declarator identifier" /
//! "expected identifier" / "expected struct member name" (fix/w5k1/red.txt).

mod common;

use std::fs;
use std::path::PathBuf;

use common::native_testkit::run_cli;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-w5k1-fnptr-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build(p: &TempProject, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}".to_owned();
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn run_expect_stdout(p: &TempProject, src: &str, expected: &str) {
    let outcome = build(p, src).unwrap_or_else(|e| panic!("W5K1 declarator form must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("W5K1: expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// clang rejects these forms (clang-positions.txt N1/N3/N8); utiny must
/// refuse them too instead of silently widening the grammar.
fn build_must_reject(p: &TempProject, src: &str) {
    let err = build(p, src).expect_err("W5K1: clang rejects this form, utiny must too");
    assert!(
        err.contains("E-"),
        "W5K1: rejection must carry a diagnostic: {err}"
    );
}

// W5K1-A-01 (clang rc=0, host stdout "10 10 14 14 35"): struct member with a
// nested function-pointer parameter (drivers/virtio/virtio_pci_common.h:104
// shape); calls through the member pointer, a local pointer of the same
// declarator form, and the inner callback parameter.
#[test]
fn nested_fnptr_param_struct_member_calls() {
    let p = TempProject::new("a01");
    let src = r#"#include <stdio.h>
static int cb_sum = 0;
static void cb(int v) { cb_sum += v; }
static int setup_impl(unsigned int idx, void (*callback)(int vq), unsigned short vec) {
    callback((int)idx);
    callback((int)vec);
    return (int)idx + (int)vec;
}
struct vp { int (*setup_vq)(unsigned int idx, void (*callback)(int vq), unsigned short vec); };
int main(void) {
    struct vp v;
    v.setup_vq = setup_impl;
    int r1 = v.setup_vq(3u, cb, 7);
    printf("%d\n", r1);
    printf("%d\n", cb_sum);
    int (*const tp)(unsigned int idx, void (*callback)(int vq), unsigned short vec) = setup_impl;
    cb_sum = 0;
    int r2 = tp(5u, cb, 9);
    printf("%d\n", r2);
    printf("%d\n", cb_sum);
    void (*inner)(int) = cb;
    inner(21);
    printf("%d\n", cb_sum);
    return 0;
}
"#;
    run_expect_stdout(&p, src, "10\n10\n14\n14\n35\n");
}

// W5K1-A-02 (clang rc=0, host stdout "9" (const pointer declared locally)): the orchestrator snippet v5.c
// declarator shape — __DECL__ — bound to an implementation and called, the
// inner callback invoked through the nested parameter.
#[test]
fn nested_fnptr_param_file_scope_const_ptr() {
    let p = TempProject::new("a02");
    let src = r#"#include <stdio.h>
static void cb(int vq) { (void)vq; }
static int implb(void (*callback)(int vq), int x) { callback(x); return 4 + x; }
int main(void) {
    int (*const tp)(void (*callback)(int vq), int x) = implb;
    printf("%d\n", tp(cb, 5));
    return 0;
}
"#;
    run_expect_stdout(&p, src, "9\n");
}

// W5K1-A-02b (v5.c compile lock): the exact file-scope `int (*const tp)(...)
// = 0;` snippet shape must compile; a null function pointer stays usable as
// an object (no call through it, mirroring v5.c's `tp == 0` intent without
// the pointer-equality operator the VM layer does not model).
#[test]
fn nested_fnptr_param_file_scope_const_null_compiles() {
    let p = TempProject::new("a02b");
    let src = r#"#include <stdio.h>
int (*const tp)(void (*callback)(int vq), int x) = 0;
int main(void) { printf("%d\n", 7); return 0; }
"#;
    run_expect_stdout(&p, src, "7\n");
}

// W5K1-A-03 (clang rc=0, host stdout "10"): unnamed inner declarators — a
// named callback parameter without inner parameter names (v7.c) and a fully
// abstract `int (*)(void)` parameter (v8.c) — assigned and called.
#[test]
fn nested_fnptr_param_unnamed_and_abstract() {
    let p = TempProject::new("a03");
    let src = r#"#include <stdio.h>
static void cbx(int v) { (void)v; }
static int implx(void (*callback)(int)) { callback(1); return 7; }
static int nothingv(void) { return 0; }
static int implz(int (*f)(void)) { (void)f; return 3; }
int (*tp)(void (*callback)(int));
int (*tp2)(int (*)(void));
int main(void) {
    tp = implx;
    tp2 = implz;
    printf("%d\n", tp(cbx) + tp2(nothingv));
    return 0;
}
"#;
    run_expect_stdout(&p, src, "10\n");
}

// W5K1-A-04 (clang rc=0, host stdout "9 4"): nested form on a typedef,
// called through the typedef'd pointer, plus a doubly-nested abstract form.
#[test]
fn nested_fnptr_param_typedef_call() {
    let p = TempProject::new("a04");
    let src = r#"#include <stdio.h>
static int g2 = 0;
static void cb2(int v) { g2 += v; }
static int impl2(void (*cb)(int)) { cb(4); return 9; }
typedef int (*fp_t)(void (*cb)(int));
typedef int (*deep_t)(int (*cb)(int (*)(void)));
int main(void) {
    fp_t f = impl2;
    int r = f(cb2);
    deep_t d = 0;
    (void)d;
    printf("%d\n", r);
    printf("%d\n", g2);
    return 0;
}
"#;
    run_expect_stdout(&p, src, "9\n4\n");
}

// W5K1-A-05 (clang rc=0, host stdout "10 6"): the nested form itself sits in
// a function parameter, and the callee invokes through it.
#[test]
fn nested_fnptr_param_in_function_param_call() {
    let p = TempProject::new("a05");
    let src = r#"#include <stdio.h>
static int g3 = 0;
static void cb3(int v) { g3 += v; }
static int impl3(void (*cb)(int)) { cb(6); return 8; }
static int run(int (*tp)(void (*cb)(int)), int x) { int r = tp(cb3); return r + x; }
int main(void) { printf("%d\n", run(impl3, 2)); printf("%d\n", g3); return 0; }
"#;
    run_expect_stdout(&p, src, "10\n6\n");
}

// W5K1-B-01 (clang rc=0, host stdout "8"): GNU attribute between the
// declarator `(` and `*` in a function parameter (orchestrator snippet e4.c,
// include/linux/efi.h:1210 shape), invoked through the pointer.
#[test]
fn attr_before_star_fnptr_param_e4() {
    let p = TempProject::new("b01");
    let src = r#"#include <stdio.h>
typedef unsigned long efi_status_t;
static efi_status_t impl5(int a, void *ctx) { (void)ctx; return (efi_status_t)(a + 5); }
static efi_status_t f(efi_status_t (__attribute__((unused)) *handler_addr)(int, void *)) {
    return handler_addr(3, 0);
}
int main(void) { printf("%d\n", (int)f(impl5)); return 0; }
"#;
    run_expect_stdout(&p, src, "8\n");
}

// W5K1-B-02 (clang rc=0, host stdout "5 1"): file-scope variables with the
// attribute before `*`, including the e7.c `__efiapi` macro spelling.
#[test]
fn attr_before_star_file_scope_vars_e7() {
    let p = TempProject::new("b02");
    let src = r#"#include <stdio.h>
#define __efiapi __attribute__((ms_abi__))
typedef unsigned long efi_status_t;
static int impl6(int v) { return v + 1; }
static efi_status_t implh(int a, void *ctx) { (void)ctx; return (efi_status_t)(a + 1); }
int (__attribute__((unused)) *gp)(int) = 0;
efi_status_t (__efiapi *handler_addr)(int, void *) = 0;
int main(void) {
    gp = impl6;
    printf("%d\n", gp(4));
    handler_addr = implh;
    printf("%d\n", (int)handler_addr(0, 0));
    return 0;
}
"#;
    run_expect_stdout(&p, src, "5\n1\n");
}

// W5K1-B-03 (clang rc=0, host stdout "5 2"): the e8.c typedef form
// `typedef efi_status_t (__efiapi *handler_fn)(int, void *)`, called through
// the typedef.
#[test]
fn attr_before_star_typedef_e8() {
    let p = TempProject::new("b03");
    let src = r#"#include <stdio.h>
#define __efiapi __attribute__((ms_abi__))
typedef unsigned long efi_status_t;
typedef efi_status_t (__efiapi *handler_fn)(int, void *);
static int g7 = 0;
static void cb7(int v) { g7 += v; }
static efi_status_t impl7(int a, void *ctx) { (void)ctx; cb7(a); return 5; }
int main(void) {
    handler_fn h = impl7;
    int r = (int)h(2, 0);
    printf("%d\n", r);
    printf("%d\n", g7);
    return 0;
}
"#;
    run_expect_stdout(&p, src, "5\n2\n");
}

// W5K1-B-04 (clang rc=0, host stdout "11"): pre-existing attribute positions
// stay green — after `*` (parameter and typedef) and at declaration-specifier
// position.
#[test]
fn attr_positions_after_star_and_specifier_unchanged() {
    let p = TempProject::new("b04");
    let src = r#"#include <stdio.h>
static int g8 = 0;
static void impl8(int v) { g8 += v + 1; }
static void nothing8(void) { }
void reg1(void (*__attribute__((ms_abi)) p)(void)) { (void)p; }
__attribute__((ms_abi)) static void reg2(void) { g8 += 10; }
typedef void (*__attribute__((unused)) reg_t)(int);
int main(void) {
    reg1(nothing8);
    reg2();
    reg_t rp = impl8;
    rp(0);
    printf("%d\n", g8);
    return 0;
}
"#;
    run_expect_stdout(&p, src, "11\n");
}

// W5K1-TYPE-01 (clang: too few arguments to function call): arity is checked
// against the declared parameter list of the nested form.
#[test]
fn call_through_nested_form_too_few_args_rejected() {
    let p = TempProject::new("t01");
    let src = r#"#include <stdio.h>
static int impl10(void (*cb)(int), int x) { (void)cb; return x; }
int main(void) { int (*u)(void (*cb)(int), int x) = impl10; printf("%d\n", u(0)); return 0; }
"#;
    build_must_reject(&p, src);
}

// W5K1-TYPE-02 (clang: too many arguments).
#[test]
fn call_through_nested_form_too_many_args_rejected() {
    let p = TempProject::new("t02");
    let src = r#"#include <stdio.h>
static int impl10(void (*cb)(int), int x) { (void)cb; return x; }
int main(void) { int (*u)(void (*cb)(int), int x) = impl10; printf("%d\n", u(0, 1, 2)); return 0; }
"#;
    build_must_reject(&p, src);
}

// W5K1-TYPE-03 (clang: too many arguments): the nested parameter counts once
// — a mis-parse that flattens `void (*cb)(int)` into the outer list would
// accept this two-argument call.
#[test]
fn nested_param_counted_once_too_many_rejected() {
    let p = TempProject::new("t03");
    let src = r#"#include <stdio.h>
static int impl11(void (*cb)(int)) { (void)cb; return 3; }
int main(void) { int (*u2)(void (*cb)(int)) = impl11; printf("%d\n", u2(0, 5)); return 0; }
"#;
    build_must_reject(&p, src);
}

// W5K1-TYPE-04 (clang: incompatible argument type): int is not a function
// pointer.
#[test]
fn int_argument_for_fnptr_param_rejected() {
    let p = TempProject::new("t04");
    let src = r#"#include <stdio.h>
int main(void) { int (*u3)(void (*cb)(int)) = 0; printf("%d\n", u3(5)); return 0; }
"#;
    build_must_reject(&p, src);
}

// W5K1-NEG-01 (clang N1 rc=1 "expected ')'"): attribute between the
// declarator name and `*` inside the parens is not a declarator.
#[test]
fn attr_after_name_before_star_rejected() {
    let p = TempProject::new("n01");
    let src = r#"#include <stdio.h>
int (p __attribute__((unused)) *)(int);
int main(void) { return 0; }
"#;
    build_must_reject(&p, src);
}

// W5K1-NEG-02 (clang N3 rc=1): attribute after the inner name, before the
// closing paren of the function-pointer group.
#[test]
fn attr_after_inner_name_rejected() {
    let p = TempProject::new("n03");
    let src = r#"#include <stdio.h>
int (*p __attribute__((unused)))(int);
int main(void) { return 0; }
"#;
    build_must_reject(&p, src);
}

// W5K1-NEG-03 (clang N8 rc=1 "expected identifier or '('"): a qualifier may
// not sit between the attribute group and `*` inside the declarator parens.
#[test]
fn qualifier_between_attr_and_star_rejected() {
    let p = TempProject::new("n08");
    let src = r#"#include <stdio.h>
int (__attribute__((unused)) const *p)(int);
int main(void) { return 0; }
"#;
    build_must_reject(&p, src);
}

// r16 card 8: a parameter declared with a function type (`int f(int)`) adjusts
// to a function pointer (C11 6.7.6.3p8). include/net/ipv6.h prototypes
// (`int getfrag(void *from, ...)`) failed with "expected symbol ," because
// parse_declarator_impl skipped the `(params)` suffix in parameter mode.
#[test]
fn function_type_parameter_adjusts_to_function_pointer() {
    let p = TempProject::new("r16-fnparam");
    let src = r#"#include <stdio.h>
static int add_impl(int x) { return x + 1; }
static int call_fn(int f(int), int x) { return f(x); }
int main(void) { printf("%d\n", call_fn(add_impl, 5)); return 0; }
"#;
    run_expect_stdout(&p, src, "6\n");
}

// r16 card 11: a cast to an abstract function-pointer type
// `(void (*)(struct rq *))p` — kernel do_balance_callbacks — must parse the
// target type through the abstract declarator, not stop after `void`.
#[test]
fn cast_to_function_pointer_type() {
    let p = TempProject::new("r16-fnptr-cast");
    let src = r#"#include <stdio.h>
struct rq { int x; };
struct balance_callback { void (*func)(struct rq *rq); struct balance_callback *next; };
static void push(struct rq *rq) { rq->x += 3; }
int main(void) {
    struct rq r = { 0 };
    struct balance_callback h = { push, 0 };
    void (*func)(struct rq *) = (void (*)(struct rq *))h.func;
    func(&r);
    printf("%d\n", r.x);
    return 0;
}
"#;
    run_expect_stdout(&p, src, "3\n");
}

// Keep the native-track CLI surface exercised for one W5-K1 shape so the
// object backend path also sees the new declarator form.
#[test]
fn native_obj_nested_fnptr_form_builds() {
    let p = TempProject::new("nat");
    p.write(
        "main.c",
        r#"struct vp { int (*setup_vq)(unsigned int idx, void (*callback)(int vq), unsigned short vec); };
static int setup_impl(unsigned int idx, void (*callback)(int vq), unsigned short vec) {
    (void)callback;
    return (int)idx;
}
static void cb(int v) { (void)v; }
static int cmp_impl(void (*key)(const void *), const void *a) { (void)key; (void)a; return 1; }
typedef int (*cmp_t)(void (*key)(const void *), const void *a);
int user(void) { struct vp v; cmp_t c = 0; return (int)sizeof(v) + (int)sizeof(c); }
int main(void) { return user() == 16 ? 0 : 1; }
"#,
    );
    p.write(
        "project.json",
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--out",
            "app.o",
        ],
    );
    assert!(
        out.status.success(),
        "W5K1: native c11-emit object build must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
