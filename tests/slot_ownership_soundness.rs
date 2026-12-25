//! r18-c76: slot-ownership soundness for block-scope `extern` aliases.
//!
//! r18-c75 recycled dead scope-local slots by type, but a block-scope `extern`
//! declaration that aliases a file-scope object cloned the prologue global
//! cell binding into the block scope; popping the block then recycled the
//! global's persistent slot for a later local and overwrote the global cell
//! pointer. These tests pin sound ownership: only slots newly allocated by a
//! scope are recycled when that scope exits; persistent bindings (global
//! cells, parameter cells, root-scope locals, static locals) are never freed.
//!
//! Every source below is also accepted by clang 21.1.8 `-std=gnu11` with exit
//! status 0.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{LLVM_IR_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_clean(tag: &str, src: &str) -> TempProject {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
    p
}

fn vm_exit(p: &TempProject, tag: &str) -> i32 {
    let outcome = Session::new().build(&manifest_in(p)).unwrap_or_else(|e| {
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

fn assert_exit_zero(tag: &str, src: &str, check_native: bool) {
    let p = check_clean(tag, src);
    assert_eq!(vm_exit(&p, tag), 0, "{tag}: VM result must be 0");
    if check_native {
        let run = expect_run(native_for(&p, LLVM_IR_BACKEND, 0, true, tag), tag);
        assert_eq!(
            run.exit_code, 0,
            "{tag}: native result must be 0; stderr={}",
            run.stderr
        );
    }
}

// Verbatim `probes-custom/extern_alias_release/main.c`.
const EXTERN_ALIAS_RELEASE: &str = "int g = 5;\n\nint main(void)\n{\n\tint x = 1;\n\t{ extern int g; (void)g; }\n\tint *p = &x;\n\treturn (g == 5 && *p == 1) ? 0 : 1;\n}\n";

#[test]
fn extern_alias_release_keeps_global_binding() {
    assert_exit_zero("c76-extern-alias-release", EXTERN_ALIAS_RELEASE, true);
}

// Verbatim `slot_adversarial/block_extern_alias_bug/main.c`.
const BLOCK_EXTERN_ALIAS_BUG: &str = "\nint g = 5;\nint main(void) {\n\tint x = 1;\n\t{ extern int g; (void)g; }\n\tint *p = &x;\n\treturn (g == 5 && *p == 1) ? 0 : 1;\n}\n";

#[test]
fn block_extern_alias_bug_keeps_global_binding() {
    assert_exit_zero("c76-block-extern-alias-bug", BLOCK_EXTERN_ALIAS_BUG, true);
}

// Verbatim `slot_adversarial2/top_level_shadow_extern_bug/main.c`.
const TOP_LEVEL_SHADOW_EXTERN_BUG: &str = "\nint g = 5;\nint main(void) {\n\tint g = 10;\n\t{ extern int g; (void)g; }\n\tint y = 3;\n\treturn (g == 10 && y == 3) ? 0 : 1;\n}\n";

#[test]
fn top_level_shadow_extern_keeps_outer_local() {
    assert_exit_zero(
        "c76-top-level-shadow-extern",
        TOP_LEVEL_SHADOW_EXTERN_BUG,
        true,
    );
}

// Verbatim `slot_adversarial/block_extern_switch_same_scope/main.c`:
// a nested block inside a `case` bypasses the switch's own case guard.
const BLOCK_EXTERN_SWITCH_SAME_SCOPE: &str = "\nint g = 5;\nint main(void) {\n\tint x = 1;\n\tswitch (1) {\n\tcase 1: {\n\t\textern int g;\n\t\t(void)g;\n\t}\n\t\tbreak;\n\t}\n\tint *p = &x;\n\treturn (g == 5 && *p == 1) ? 0 : 1;\n}\n";

#[test]
fn switch_nested_block_extern_keeps_global_binding() {
    assert_exit_zero(
        "c76-switch-nested-block-extern",
        BLOCK_EXTERN_SWITCH_SAME_SCOPE,
        true,
    );
}

// Regression guard: the switch scope itself already has `case` protection.
const BLOCK_EXTERN_CASE_SAME_SCOPE: &str = "\nint g = 5;\nint main(void) {\n\tint x = 1;\n\tswitch (1) {\n\tcase 1:\n\t\textern int g;\n\t\t(void)g;\n\t\tbreak;\n\t}\n\tint *p = &x;\n\treturn (g == 5 && *p == 1) ? 0 : 1;\n}\n";

#[test]
fn switch_case_extern_same_scope_keeps_global_binding() {
    assert_exit_zero(
        "c76-switch-case-extern",
        BLOCK_EXTERN_CASE_SAME_SCOPE,
        false,
    );
}

// Multiple extern aliases of different types in nested blocks must not free
// either global cell binding; later pointer locals of the same types must not
// overwrite them.
const MULTIPLE_EXTERN_TYPES: &str = "int gi = 11;\nlong gl = 22;\nint main(void) {\n\tint x = 3;\n\tlong y = 5;\n\t{\n\t\textern int gi;\n\t\textern long gl;\n\t\tif (gi != 11 || gl != 22L) return 1;\n\t\t{ extern int gi; (void)gi; }\n\t}\n\tint *p = &x;\n\tlong *q = &y;\n\treturn (gi == 11 && gl == 22 && *p == 3 && *q == 5) ? 0 : 1;\n}\n";

#[test]
fn nested_block_extern_multiple_types_keep_global_bindings() {
    assert_exit_zero("c76-multiple-extern-types", MULTIPLE_EXTERN_TYPES, true);
}

// An addressed parameter spills into a persistent cell slot; a block extern
// alias of the same name (the outer root scope holds the parameter binding)
// must not release that cell slot for the later pointer local.
const PARAM_CELL_EXTERN: &str = "int g = 7;\nint probe(int g) {\n\tint *pg = &g;\n\tint x = 4;\n\t{\n\t\textern int g;\n\t\t(void)g;\n\t}\n\tint *px = &x;\n\treturn (g == 9 && *pg == 9 && *px == 4) ? 0 : 1;\n}\nint main(void) { return probe(9); }\n";

#[test]
fn addressed_param_cell_survives_extern_alias_release() {
    assert_exit_zero("c76-param-cell-extern", PARAM_CELL_EXTERN, true);
}

// Outer local addresses stay valid across a nested extern scope whose globals
// are later reused by pointer locals of the same type.
const OUTER_ADDRESS_SURVIVES: &str = "int g = 5;\nint main(void) {\n\tint x = 1;\n\tint *px = &x;\n\t{\n\t\tint y = 2;\n\t\tint *py = &y;\n\t\t{\n\t\t\textern int g;\n\t\t\t(void)g;\n\t\t}\n\t\tint *pz = px;\n\t\tif (*py != 2 || *pz != 1) return 1;\n\t}\n\treturn (*px == 1 && g == 5) ? 0 : 1;\n}\n";

#[test]
fn outer_local_address_survives_extern_scope_reuse() {
    assert_exit_zero("c76-outer-address", OUTER_ADDRESS_SURVIVES, false);
}

// Static local storage (GlobalCell) mixed with a block extern alias and a
// later pointer local must keep both the static value and the global value.
const STATIC_LOCAL_EXTERN_MIX: &str = "int g = 5;\nstatic int next(void) {\n\tstatic int k = 40;\n\tint x = 2;\n\t{ extern int g; (void)g; }\n\tint *p = &x;\n\tk += 2;\n\treturn (g == 5 && *p == 2) ? k : -1;\n}\nint main(void) {\n\tint a = next();\n\tint b = next();\n\treturn (a == 42 && b == 44) ? 0 : 1;\n}\n";

#[test]
fn static_local_mixed_with_extern_alias() {
    assert_exit_zero("c76-static-local-extern", STATIC_LOCAL_EXTERN_MIX, true);
}

// A GNU statement expression pushes its own block scope; its extern alias must
// not release the global binding for the following pointer local.
const STMT_EXPR_EXTERN: &str = "int g = 5;\nint main(void) {\n\tint x = 1;\n\tint r = ({ extern int g; g; });\n\tint *p = &x;\n\treturn (r == 5 && g == 5 && *p == 1) ? 0 : 1;\n}\n";

#[test]
fn statement_expression_extern_alias_keeps_global_binding() {
    assert_exit_zero("c76-stmt-expr-extern", STMT_EXPR_EXTERN, false);
}

// A `for` header scope contains no case/label; popping it must not release a
// global binding aliased by a nested block, nor release its own locals early.
const FOR_SCOPE_EXTERN: &str = "int g = 5;\nint main(void) {\n\tint x = 1;\n\tfor (int i = 0; i < 1; i++) {\n\t\t{ extern int g; (void)g; }\n\t}\n\tint *p = &x;\n\treturn (g == 5 && *p == 1) ? 0 : 1;\n}\n";

#[test]
fn for_scope_extern_alias_keeps_global_binding() {
    assert_exit_zero("c76-for-scope-extern", FOR_SCOPE_EXTERN, false);
}

// An inner block shadowing a local `g` still aliases the file-scope global for
// its `extern int g`; releasing that alias must not disturb either the middle
// block's local `g` or the file-scope `g`.
const INNER_SHADOW_EXTERN: &str = "int g = 5;\nint main(void) {\n\tint x = 1;\n\t{\n\t\tint g = 9;\n\t\t{\n\t\t\textern int g;\n\t\t\t(void)g;\n\t\t}\n\t\tif (g != 9) return 1;\n\t}\n\tint *p = &x;\n\treturn (g == 5 && *p == 1) ? 0 : 1;\n}\n";

#[test]
fn inner_shadow_extern_alias_keeps_outer_bindings() {
    assert_exit_zero("c76-inner-shadow-extern", INNER_SHADOW_EXTERN, false);
}
