//! W9L-B1 (2026-12-19): a pointer or a function pointer used where a `_Bool` is expected converts
//! (C11 6.3.1.2p1: any scalar converts to `_Bool`, zero -> 0, anything else -> 1).
//!
//! Kernel shapes (RP13, r9): `return res->parent;` (include/linux/ioport.h:363, 543 translation
//! units contain the error) and `bool has_mmap = file->f_op->mmap;` (include/linux/fs.h:2046, 491
//! translation units). r10 (`dc3d914a3c0d2b37`) rejects both with
//! `E-TYPE-ASSIGN: cannot convert struct resource* to _Bool`; `if (p)` and `!p` were already fine.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` compiles the matrix and it exits 0 (probe
//! `fix/w9k/recon-orch/k07_ptr_to_bool.c`, `k13_fnptr_to_bool.c`, 2026-12-19).
//! Strict TDD (R2): the two conversion tests must FAIL before the fix; the narrowing guard must
//! stay green before and after.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";
const STRICT: &str = "c11/0.3";

/// One `!=` per line; the program exits 0 when every pointer -> `_Bool` conversion yields 1 or 0
/// as clang does.
const MATRIX: &str = "struct resource { struct resource *parent; };\n\
struct vm_area_struct;\n\
struct file;\n\
struct file_operations {\n\
\tint (*mmap)(struct file *, struct vm_area_struct *);\n\
\tint (*mmap_prepare)(struct file *, struct vm_area_struct *);\n\
};\n\
struct file { const struct file_operations *f_op; };\n\
typedef _Bool bool;\n\
static bool resource_assigned(const struct resource *res)\n\
{\n\
\treturn res->parent;\n\
}\n\
static int my_mmap(struct file *f, struct vm_area_struct *v) { (void)f; (void)v; return 0; }\n\
static bool can_mmap_file(struct file *file)\n\
{\n\
\tbool has_mmap = file->f_op->mmap;\n\
\tbool has_mmap_prepare = file->f_op->mmap_prepare;\n\
\treturn has_mmap || has_mmap_prepare;\n\
}\n\
int main(void)\n\
{\n\
\tstruct resource root = { 0 };\n\
\tstruct resource child = { &root };\n\
\tconst struct file_operations ops_with = { my_mmap, 0 };\n\
\tconst struct file_operations ops_without = { 0, 0 };\n\
\tstruct file with_hook = { &ops_with };\n\
\tstruct file without_hook = { &ops_without };\n\
\tint r = 0;\n\
\tr += resource_assigned(&child) != 1;\n\
\tr += resource_assigned(&root) != 0;\n\
\tr += can_mmap_file(&with_hook) != 1;\n\
\tr += can_mmap_file(&without_hook) != 0;\n\
\t{\n\
\t\tbool by_init = child.parent;\n\
\t\tbool fn_as_bool = my_mmap;\n\
\t\t_Bool from_null = (struct resource *)0;\n\
\t\t_Bool by_assign = 0;\n\
\t\tby_assign = child.parent;\n\
\t\tr += by_init != 1;\n\
\t\tr += fn_as_bool != 1;\n\
\t\tr += from_null != 0;\n\
\t\tr += by_assign != 1;\n\
\t}\n\
\treturn r;\n\
}\n";

fn manifest_in(p: &TempProject, profile: &str, src: &str) -> ProjectInput {
    p.write("main.c", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn vm_exit(p: &TempProject, profile: &str, src: &str) -> i32 {
    let outcome = Session::new()
        .build(&manifest_in(p, profile, src))
        .unwrap_or_else(|e| {
            panic!(
                "must build:\n{}",
                e.diagnostics
                    .iter()
                    .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        });
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    }
}

/// TEST-C-PTR-BOOL-01: pointer and function pointer -> `_Bool` in a `return`, in an initializer
/// and in an assignment, on the VM.
#[test]
fn pointers_convert_to_bool_on_the_vm() {
    let p = TempProject::new("ptr-bool-vm");
    assert_eq!(
        vm_exit(&p, NATIVE, MATRIX),
        0,
        "VM: a nonzero bit marks a wrong conversion"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn pointers_convert_to_bool_natively() {
    let p = TempProject::new("ptr-bool-native");
    Session::new()
        .build(&manifest_in(&p, NATIVE, MATRIX))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "ptr-bool-native"),
        "ptr-bool-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The conversion is ISO C (6.3.1.2p1), so the strict profile gets it too.
#[test]
fn pointer_to_bool_passes_check_in_the_strict_profile() {
    let p = TempProject::new("ptr-bool-strict");
    let res = Session::new().check(&manifest_in(
        &p,
        STRICT,
        "struct s { struct s *next; };\nint main(void) { struct s a = {0}, b = {&a}; _Bool x = b.next; _Bool y = 0; y = a.next; return (int)x + (int)y; }\n",
    ));
    assert!(res.ok, "strict profile: {:#?}", res.diagnostics);
}

/// Guard: only `_Bool` accepts a pointer implicitly. An `int` initialized from a pointer is
/// still a constraint violation (clang: `error: incompatible integer to pointer conversion`).
#[test]
fn pointer_to_int_stays_rejected() {
    let p = TempProject::new("ptr-bool-int");
    let res = Session::new().check(&manifest_in(
        &p,
        NATIVE,
        "struct s { struct s *next; };\nint main(void) { struct s b = {0}; int x = b.next; return x; }\n",
    ));
    assert!(!res.ok, "pointer -> int must stay rejected");
    assert!(
        res.diagnostics.iter().any(|d| d.code == "E-TYPE-ASSIGN"),
        "expected E-TYPE-ASSIGN, got {:#?}",
        res.diagnostics
    );
}
