//! W9-C: `typeof(expr)` operand resolving through anonymous union/struct
//! members (C11 6.7.2.1p13-15 promotion). Root cause (fix card W9-C,
//! 2026-12-19): the `typeof` operand synthesizer's member lookup
//! (`parse_typeof_expr_fn` -> `typeof_helpers::member_field_type`) searched
//! only the direct field list, while ordinary member access, `offsetof` and
//! `_Generic` in normal expressions share the anonymous-aware
//! `collect_member_paths` recursion — so `typeof(p->q)` failed with
//! "E-C11-SYNTAX unknown member in typeof(...) expression" whenever `q` is
//! injected by an anonymous member (kernel wall: msr.h, percpu, READ_ONCE,
//! kernfs.h:391; 570+ kernel CUs blocked).
//!
//! Expected values measured with Ubuntu clang 21.1.8 `-std=gnu11 -O0`
//! x86_64 (probes 2026-12-19): typeof decl value 7, `__typeof_unqual__` 5,
//! null cast 3, l/h aliasing 5, offsetof q/l/h = 0/0/4; every value program
//! exits 0. Known model gap (out of scope, pinned below): utiny does not
//! preserve `const` on member types for `typeof` at all — the direct-member
//! form behaves identically (r8 probe 2026-12-19, q1 rc=0) while clang keeps
//! the qualifier (w9c_09 "read-only variable", rc=1).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

/// The kernel `struct msr` shape: `q`/`l`/`h` are promoted through an
/// anonymous union holding an anonymous struct.
const MSR: &str = "struct msr { union { struct { unsigned int l, h; }; unsigned long long q; }; };";

/// Three-level nesting: `d` sits in an anonymous struct inside an anonymous
/// struct inside an anonymous union.
const DEEP: &str =
    "struct t { union { struct { struct { int d; }; int pad; }; unsigned long long q; }; };";

/// const-qualified pointer member, promoted through an anonymous struct.
const CSPTR: &str = "struct cs { union { struct { void *const cp; }; }; };";

fn manifest(p: &TempProject, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

/// `check` must succeed with no error-level diagnostics.
fn check_ok(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest(&p, false));
    assert!(
        res.ok,
        "{tag} must pass check:\n{}",
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// `check` must fail; `absent_needle` must appear in no diagnostic (the
/// earlier errors survive, this one must not appear). Returns all messages.
fn check_fails_without(tag: &str, src: &str, absent_needle: &str) -> String {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest(&p, false));
    assert!(
        !res.ok,
        "{tag} must fail check; diagnostics: {:?}",
        res.diagnostics
            .iter()
            .map(|d| &d.message)
            .collect::<Vec<_>>()
    );
    for d in &res.diagnostics {
        assert!(
            !d.message.contains(absent_needle),
            "{tag}: unexpected diagnostic containing {absent_needle:?}: {}",
            d.message
        );
    }
    res.diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Builds for `utiny-vm64-v2` and runs in the VM: `(exit_code, stdout)`,
/// where the exit code is `main`'s return value (the VM oracle contract).
fn vm_run(tag: &str, src: &str) -> (i32, String) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&manifest(&p, true))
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
    let code = match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    };
    (
        code,
        String::from_utf8(exec.stdout).expect("stdout must be utf-8"),
    )
}

/// Builds through the `c11-emit` backend and runs the native binary.
fn native_run(tag: &str, src: &str) -> (i32, String) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let input = manifest(&p, true);
    Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("{tag} must build for the native channel: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, tag),
        &format!("{tag}-native"),
    );
    (
        run.exit_code,
        String::from_utf8_lossy(&run.stdout).into_owned(),
    )
}

// ---------------------------------------------------------------------------
// Accept face: the four kernel-blocked forms plus the adjacent shapes
// (w9c_01..w9c_07 probes, all clang rc=0 / r8 rc=1 before the fix).
// ---------------------------------------------------------------------------

/// w9m_01 (msr.h:278 shape): `typeof(p->q)` as a declaration type.
#[test]
fn accept_typeof_arrow_anon_union_member() {
    check_ok(
        "w9m-01",
        &format!("{MSR}\nint f(struct msr *p) {{ typeof(p->q) r = p->q; return (int)r; }}\n"),
    );
}

/// w9m_03: cast type-name `(typeof((&p->q) + 0))0`.
#[test]
fn accept_cast_typeof_addr_plus_zero() {
    check_ok(
        "w9m-03",
        &format!(
            "{MSR}\nint f(struct msr *p) {{ const void *v = (typeof((&p->q) + 0)) 0; return v != 0; }}\n"
        ),
    );
}

/// w9m_05: `__typeof_unqual__(p->q)`.
#[test]
fn accept_typeof_unqual_spelling() {
    check_ok(
        "w9m-05",
        &format!(
            "{MSR}\nint f(struct msr *p) {{ __typeof_unqual__(p->q) r = p->q; return (int)r; }}\n"
        ),
    );
}

/// w9m_07: `__typeof__(p->l)` / `__typeof__(p->h)` — anonymous struct inside
/// the anonymous union (kernel msr.h:283 shape).
#[test]
fn accept_anon_struct_inside_anon_union() {
    check_ok(
        "w9m-07",
        &format!(
            "{MSR}\nint f(struct msr *p) {{ __typeof__(p->l) a = p->l; __typeof__(p->h) b = p->h; return (int)(a + b); }}\n"
        ),
    );
}

/// w9c_01: `.` access over a non-pointer object.
#[test]
fn accept_dot_form() {
    check_ok(
        "w9c-01",
        &format!(
            "{MSR}\nint f(struct msr *p) {{ struct msr s; typeof(s.q) r = s.q; return (int)r; }}\n"
        ),
    );
}

/// w9c_02: three anonymous levels deep.
#[test]
fn accept_three_level_anon_nesting() {
    check_ok(
        "w9c-02",
        &format!("{DEEP}\nint f(struct t *p) {{ typeof(p->d) r = p->d; return r; }}\n"),
    );
}

/// w9c_03: `typeof((*p).q)` deref-paren form.
#[test]
fn accept_deref_paren_form() {
    check_ok(
        "w9c-03",
        &format!("{MSR}\nint f(struct msr *p) {{ typeof((*p).q) r = p->q; return (int)r; }}\n"),
    );
}

/// w9c_04: arithmetic operand `typeof(p->q + 0)`.
#[test]
fn accept_arith_operand_form() {
    check_ok(
        "w9c-04",
        &format!("{MSR}\nint f(struct msr *p) {{ typeof(p->q + 0) r = p->q; return (int)r; }}\n"),
    );
}

/// w9c_05: `sizeof(typeof(p->q))` / `sizeof(typeof(p->l))` in static asserts
/// (clang: 8 / 4), plus assignability to `unsigned long long`.
#[test]
fn sizeof_pins_member_types() {
    check_ok(
        "w9c-05",
        &format!(
            "{MSR}\nint f(struct msr *p) {{\n\
             _Static_assert(sizeof(typeof(p->q)) == 8, \"q8\");\n\
             _Static_assert(sizeof(typeof(p->l)) == 4, \"l4\");\n\
             unsigned long long t = 0;\n\
             typeof(p->q) r = p->q;\n\
             t = r;\n\
             return t == r;\n}}\n"
        ),
    );
}

/// w9c_06: `(typeof(p->q) *)0` pointer cast.
#[test]
fn accept_pointer_cast_form() {
    check_ok(
        "w9c-06",
        &format!("{MSR}\nint f(struct msr *p) {{ void *v = (typeof(p->q) *)0; return v != 0; }}\n"),
    );
}

/// w9c_07: file-scope declaration `typeof(gp->q) g_r;`.
#[test]
fn accept_file_scope_decl() {
    check_ok(
        "w9c-07",
        &format!(
            "{MSR}\nstruct msr *gp;\ntypeof(gp->q) g_r;\nint f(void) {{ g_r = gp->q; return (int)g_r; }}\n"
        ),
    );
}

/// w9_21 shape: `_Generic(p->q, ...)` as a `typeof(...)` operand (the
/// controlling expression resolves through the same member path).
#[test]
fn accept_generic_control_over_anon_member() {
    check_ok(
        "w9-21",
        &format!(
            "{MSR}\nint f(struct msr *p) {{ typeof(_Generic(p->q, unsigned long long: 1ULL, default: 0ULL)) r = p->q; return (int)r; }}\n"
        ),
    );
}

/// w9c_08 (no-regression): `_Generic` controlling expression in a normal
/// expression already resolves anonymous members (r8 probe rc=0).
#[test]
fn no_regression_generic_in_normal_expression() {
    check_ok(
        "w9c-08",
        "struct lockref { union { struct { int lock, count; }; }; };\n\
         int f(struct lockref *l) { return _Generic(l->count, int: 1, default: 0); }\n",
    );
}

// ---------------------------------------------------------------------------
// Diagnostic contract: unknown members must stay unknown.
// ---------------------------------------------------------------------------

/// A truly absent member keeps the exact W5-C diagnostic.
#[test]
fn neg_unknown_member_still_reported() {
    let p = TempProject::new("neg-nomem");
    p.write(
        "main.c",
        &format!("{MSR}\nint f(struct msr *p) {{ typeof(p->nope) r = 0; return (int)r; }}\n"),
    );
    let res = Session::new().check(&manifest(&p, false));
    assert!(!res.ok, "unknown member must fail check");
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.message.contains("unknown member in typeof")),
        "expected the unknown-member diagnostic, got: {:?}",
        res.diagnostics
            .iter()
            .map(|d| &d.message)
            .collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------
// No-regression: direct members, offsetof promotion, plain access.
// ---------------------------------------------------------------------------

/// w9m_02/04/06/08/09 forms over a flat struct (all passed before the fix).
#[test]
fn no_regression_flat_member_forms() {
    check_ok(
        "w9m-flat",
        "struct flat { unsigned int l, h; unsigned long long q; };\n\
         int f(struct flat *p) {\n\
             typeof(p->q) r = p->q;\n\
             const void *v = (typeof((&p->q) + 0)) 0;\n\
             __typeof_unqual__(p->q) u = p->q;\n\
             typeof(*p) c = *p;\n\
             unsigned long long ce = __builtin_choose_expr(1, p->q, 0ULL);\n\
             return (int)(r + u + c.q + ce) + (v != 0);\n\
         }\n",
    );
}

/// offsetof through the anonymous member (K-62 behaviour) and a plain
/// `p->q` read are unchanged: offsets 0/0/4 (clang probe 2026-12-19).
#[test]
fn no_regression_offsetof_promotion_and_plain_access() {
    check_ok(
        "k62",
        &format!(
            "{MSR}\nint f(struct msr *p) {{\n\
             _Static_assert(__builtin_offsetof(struct msr, q) == 0, \"q0\");\n\
             _Static_assert(__builtin_offsetof(struct msr, l) == 0, \"l0\");\n\
             _Static_assert(__builtin_offsetof(struct msr, h) == 4, \"h4\");\n\
             return (int)(p->q & 0xffffffffULL);\n}}\n"
        ),
    );
}

// ---------------------------------------------------------------------------
// Qualifiers (model gap pinned; see module docs).
// ---------------------------------------------------------------------------

/// clang rejects `typeof(p->cp) r = p->cp; r = 0;` (const preserved,
/// w9c_09 rc=1); utiny's type model does not carry member-level const for
/// `typeof` at all — the direct-member form behaves the same (r8 q1 rc=0,
/// 2026-12-19). Pinned here so the promoted path stays *consistent* with the
/// direct path and with `__typeof_unqual__` (w9c_10, clang rc=0).
#[test]
fn qualifier_parity_between_direct_promoted_and_unqual() {
    check_ok(
        "w9c-09-model",
        &format!(
            "{CSPTR}\nint f(struct cs *p) {{ typeof(p->cp) r = p->cp; r = 0; return r != 0; }}\n"
        ),
    );
    check_ok(
        "w9c-10",
        &format!(
            "{CSPTR}\nint f(struct cs *p) {{ __typeof_unqual__(p->cp) r = p->cp; r = 0; return r != 0; }}\n"
        ),
    );
    check_ok(
        "flat-const-parity",
        "struct csf { void *const cp; };\n\
         int f(struct csf *p) { typeof(p->cp) r = p->cp; r = 0; return r != 0; }\n",
    );
}

// ---------------------------------------------------------------------------
// Value parity: VM and native channel against clang -std=gnu11 -O0
// (clang probes 2026-12-19: v1=7, v2=5, v3=3, v6=5; rc=0 for all).
// ---------------------------------------------------------------------------

const VM_V1: &str = "#include <stdio.h>\nstruct msr { union { struct { unsigned int l, h; }; unsigned long long q; }; };\nint main(void) { struct msr s; struct msr *p = &s; s.q = 0x1122334455667788ULL;\n typeof(p->q) r = p->q; printf(\"%d\\n\", (r == 0x1122334455667788ULL) ? 7 : 1); return 0; }\n";
const VM_V2: &str = "#include <stdio.h>\nstruct msr { union { struct { unsigned int l, h; }; unsigned long long q; }; };\nint main(void) { struct msr s; struct msr *p = &s; s.q = 42ULL;\n __typeof_unqual__(p->q) r = p->q; printf(\"%d\\n\", (r == 42ULL) ? 5 : 1); return 0; }\n";
const VM_V3: &str = "#include <stdio.h>\nstruct msr { union { struct { unsigned int l, h; }; unsigned long long q; }; };\nint main(void) { struct msr *p = 0; const void *v = (typeof((&p->q) + 0)) 0;\n printf(\"%d\\n\", v == (const void *)0 ? 3 : 1); return 0; }\n";
const VM_V6: &str = "#include <stdio.h>\nstruct msr { union { struct { unsigned int l, h; }; unsigned long long q; }; };\nint main(void) { struct msr s; struct msr *p = &s; p->l = 1; p->h = 2;\n typeof(p->q) r = p->q; s.q = 0; s.l = 3; s.h = 4;\n printf(\"%d\\n\", (int)(s.q >> 32) + (int)(r & 0xffffffffULL)); return 0; }\n";

/// VM exit code and stdout must equal clang (`7\n`, `5\n`, `3\n`, `5\n`).
#[test]
fn vm_value_parity_matches_clang() {
    for (tag, src, expected) in [
        ("vm-v1", VM_V1, "7\n"),
        ("vm-v2", VM_V2, "5\n"),
        ("vm-v3", VM_V3, "3\n"),
        ("vm-v6", VM_V6, "5\n"),
    ] {
        let (code, out) = vm_run(tag, src);
        assert_eq!(code, 0, "{tag}: exit code must equal clang rc=0");
        assert_eq!(out, expected, "{tag}: stdout must equal clang");
    }
}

/// Native channel exit code and stdout must equal clang as well.
#[test]
fn native_value_parity_matches_clang() {
    for (tag, src, expected) in [
        ("nat-v1", VM_V1, "7\n"),
        ("nat-v2", VM_V2, "5\n"),
        ("nat-v3", VM_V3, "3\n"),
        ("nat-v6", VM_V6, "5\n"),
    ] {
        let (code, out) = native_run(tag, src);
        assert_eq!(code, 0, "{tag}: native exit code must equal clang rc=0");
        assert_eq!(out, expected, "{tag}: native stdout must equal clang");
    }
}

// ---------------------------------------------------------------------------
// Error-recovery lessons (W9 card rules 6a/6b).
// ---------------------------------------------------------------------------

/// Lesson (a): an earlier real error in the same TU must keep its diagnostic;
/// the later `typeof(p->q)` must neither panic nor add a false unknown-member
/// report (function bodies fall into no-IR mode once errors exist).
#[test]
fn earlier_error_then_typeof_no_extra_diag() {
    let src = &format!(
        "{MSR}\nint g(void) {{ return undeclared_x; }}\n\
         int f(struct msr *p) {{ typeof(p->q) r = p->q; return (int)r; }}\n"
    );
    let report = check_fails_without("lesson-a", src, "unknown member in typeof");
    assert!(
        report.contains("undeclared_x"),
        "the earlier E-C11-DECLARATION must survive: {report}"
    );
}

/// Lesson (b): the same construct in unreachable code (after `return` and
/// inside `if (0)`) must not panic and must not report.
#[test]
fn unreachable_typeof_construct_is_silent() {
    check_ok(
        "lesson-b1",
        &format!(
            "{MSR}\nint f(struct msr *p) {{ return 0; typeof(p->q) r = p->q; return (int)r; }}\n"
        ),
    );
    check_ok(
        "lesson-b2",
        &format!(
            "{MSR}\nint f(struct msr *p) {{ if (0) {{ typeof(p->q) r = p->q; return (int)r; }} return 0; }}\n"
        ),
    );
}
