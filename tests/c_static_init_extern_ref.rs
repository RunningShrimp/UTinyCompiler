//! W9M-3 K2: a file-scope initializer that references an extern interface
//! object (declared in this TU, defined in another). Kernel shape
//! (include/linux/static_call.h `__ADDRESSABLE`):
//! `static void * __addressable_x = &(__SCT__apic_call_read);`.
//!
//! Root cause: `build_global_init_function` binds each global's cell only
//! when its own initializer is lowered and keeps extern interfaces out
//! (N-01d), so `&ext_key` inside another global's initializer found no
//! local: `E-C11-DECLARATION: unknown local ext_key` on r11 for
//! `static struct key *p = &ext;`, `static const void *cp = &ext;` and
//! `{ &ext, 0 }`; `static int *r = ext_arr;` reported `unknown identifier`.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` (probe 2026-12-19):
//! REF_TU compiles, its object references `ext_key`/`ext_arr` and defines
//! neither, and linked with a driver that defines both the program returns
//! 0 (every static initializer holds the other object's address).
//!
//! The interface objects have no definition in this TU, so the evidence is
//! `check`, the entry-less c11-emit object (symbols, C text) and a link with
//! a clang-compiled driver. The VM lane runs the address identity of a
//! program whose interface object stays undefined there.

mod common;

use std::path::Path;
use std::process::Command;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{run_binary, run_cli};

const NATIVE: &str = "c11-native/0.5";

/// Six static initializers over two interface objects: a typed pointer, a
/// `const void *`, a `void *`, an array decay, an element address and an
/// aggregate initializer.
const REF_TU: &str = "struct key { void *func; };\n\
                      extern struct key ext_key;\n\
                      extern int ext_arr[4];\n\
                      static struct key *typed = &ext_key;\n\
                      static const void *cvp = &ext_key;\n\
                      static void *vp = &ext_key;\n\
                      static int *head = ext_arr;\n\
                      static int *third = &ext_arr[2];\n\
                      static struct key *tab[2] = { &ext_key, 0 };\n\
                      \n\
                      int same(const struct key *a, const struct key *b) { return a == b; }\n\
                      int use(void)\n\
                      {\n\
                          return same(typed, &ext_key) && cvp == &ext_key && vp == &ext_key\n\
                              && head == ext_arr && third == &ext_arr[2]\n\
                              && tab[0] == &ext_key && tab[1] == 0;\n\
                      }\n";

/// Defines both interface objects and checks every initializer (clang
/// reference: exit 0).
const DRIVER: &str = "struct key { void *func; };\n\
                      struct key ext_key = { 0 };\n\
                      int ext_arr[4];\n\
                      int use(void);\n\
                      int main(void) { return use() ? 0 : 1; }\n";

/// `void *` in data: a member of a defined object and an interface pointer
/// referenced by a function (r11: `E-LIR-UNSUPPORTED-INST ... a file-scope
/// global of an unsupported type (Discriminant(0))`).
const VOID_TU: &str = "struct s { void *p; long v; };\n\
                       struct s g;\n\
                       extern void *evp;\n\
                       void *get(void) { return evp; }\n";

/// VM address identity: the interface object stays undefined, the cell the
/// initializer bound is the cell `main` addresses.
const VM_TU: &str = "struct key { void *func; };\n\
                     extern struct key ext_key;\n\
                     static const struct key *typed = &ext_key;\n\
                     static struct key *tab[2] = { &ext_key, 0 };\n\
                     int main(void) { return typed == &ext_key && tab[0] == &ext_key && tab[1] == 0 ? 0 : 1; }\n";

/// Control: with the definition in this TU the object is an ordinary
/// global — the initializer path must keep working for it.
const CONTROL: &str = "struct key { void *func; };\n\
                       struct key ext_key;\n\
                       static const struct key *typed = &ext_key;\n\
                       int main(void) { return typed == &ext_key ? 0 : 1; }\n";

fn manifest_in(p: &TempProject, src: &str, stdlib: bool) -> ProjectInput {
    p.write("main.c", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_src(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    let res = Session::new().check(&manifest_in(&p, src, false));
    (
        res.ok,
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect(),
    )
}

fn vm_run(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    let outcome = Session::new()
        .build(&manifest_in(&p, src, true))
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

/// `utiny build` of `src` through c11-emit in `p`: the artifact path
/// (`obj`: `--emit obj`, otherwise the C text); panics with the CLI output
/// when the build fails.
fn build_cli(p: &TempProject, src: &str, out: &str, obj: bool) -> std::path::PathBuf {
    manifest_in(p, src, false);
    let mut args: Vec<&str> = vec![
        "build",
        "--manifest",
        "project.json",
        "--target",
        "native",
        "--target-triple",
        "x86_64-unknown-linux-gnu",
        "--backend",
        "c11-emit",
        "--emit",
        if obj { "obj" } else { "c11" },
    ];
    if obj {
        args.extend(["--cc-arg", "-O0", "--safety-checks", "off"]);
    }
    args.extend(["--out", out]);
    let output = run_cli(p.path(), &args);
    assert!(
        output.status.success(),
        "the build must succeed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    p.path().join(out)
}

/// The symbol names `nm` lists for `obj` (`--defined-only` or `-u`).
fn nm_names(obj: &Path, defined_only: bool) -> Vec<String> {
    let out = if defined_only {
        Command::new("nm")
            .arg("--defined-only")
            .arg(obj)
            .output()
            .expect("run nm")
    } else {
        Command::new("nm")
            .arg("-u")
            .arg(obj)
            .output()
            .expect("run nm")
    };
    assert!(out.status.success(), "nm must succeed on {obj:?}");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_whitespace().next_back().map(str::to_owned))
        .collect()
}

/// Links `obj` with a clang-compiled `driver` and returns the program's
/// exit code.
fn clang_link_and_run(p: &TempProject, driver: &str, obj: &Path) -> Option<i32> {
    p.write("driver.c", driver);
    let link = Command::new("clang")
        .arg("-std=gnu11")
        .arg("driver.c")
        .arg(obj)
        .arg("-o")
        .arg("prog")
        .current_dir(p.path())
        .output()
        .expect("run clang");
    assert!(
        link.status.success(),
        "the link must succeed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    Some(run_binary(&p.path().join("prog")).exit_code)
}

/// `check` accepts every static initializer over an interface object.
#[test]
fn check_accepts_static_initializers_over_interface_objects() {
    let (ok, diags) = check_src("w9m3_k2_check", REF_TU);
    assert!(
        ok,
        "static initializers may reference interface objects:\n{}",
        diags.join("\n")
    );
}

/// The entry-less object references the interface objects, defines neither,
/// and keeps its own static objects.
#[test]
fn object_references_the_interface_objects_without_defining_them() {
    let p = TempProject::new("w9m3_k2_obj");
    let obj = build_cli(&p, REF_TU, "tu.o", true);
    let undefined = nm_names(&obj, false);
    let defined = nm_names(&obj, true);
    for name in ["ext_key", "ext_arr"] {
        assert!(
            undefined.iter().any(|n| n == name),
            "{name} must be an undefined reference: {undefined:?}"
        );
        assert!(
            !defined.iter().any(|n| n == name),
            "{name} belongs to another TU and must not be defined here: {defined:?}"
        );
    }
    for name in ["typed", "cvp", "vp", "head", "third", "tab", "same", "use"] {
        assert!(
            defined.iter().any(|n| n == name),
            "this TU owns {name}: {defined:?}"
        );
    }
}

/// The emitted C declares both objects `extern` with their types.
#[test]
fn c_text_declares_the_interface_objects() {
    let p = TempProject::new("w9m3_k2_c11");
    build_cli(&p, REF_TU, "tu.c11", false);
    let text = std::fs::read_to_string(p.path().join("tu.c11")).expect("read the C text");
    assert!(
        text.contains("extern struct key ext_key;"),
        "ext_key needs its extern declaration:\n{text}"
    );
    assert!(
        text.contains("extern int32_t ext_arr[4];"),
        "ext_arr needs its extern declaration:\n{text}"
    );
}

/// Linked with a driver that defines both objects, every static
/// initializer holds the other object's address (clang reference: 0).
#[test]
fn linked_initializers_hold_the_other_objects_addresses() {
    let p = TempProject::new("w9m3_k2_link");
    let obj = build_cli(&p, REF_TU, "tu.o", true);
    assert_eq!(
        clang_link_and_run(&p, DRIVER, &obj),
        Some(0),
        "use() found an initializer that does not hold the interface object's address"
    );
}

/// VM: the cell an initializer binds is the cell the function addresses.
#[test]
fn vm_initializers_bind_the_same_cell_the_function_addresses() {
    assert_eq!(
        vm_run("w9m3_k2_vm", VM_TU),
        0,
        "VM: a nonzero bit marks a wrong address"
    );
}

/// Control: a definition in this TU keeps the ordinary global path.
#[test]
fn control_with_a_definition_still_initializes() {
    assert_eq!(vm_run("w9m3_k2_ctl", CONTROL), 0, "VM control");
}

/// `void *` in a data definition and in an interface declaration renders
/// as `void *`.
#[test]
fn void_pointers_render_in_data_and_extern_declarations() {
    let (ok, diags) = check_src("w9m3_k2_void_check", VOID_TU);
    assert!(ok, "check must accept `void *` data:\n{}", diags.join("\n"));
    let p = TempProject::new("w9m3_k2_void");
    let obj = build_cli(&p, VOID_TU, "tu.o", true);
    let undefined = nm_names(&obj, false);
    assert!(
        undefined.iter().any(|n| n == "evp"),
        "evp must be an undefined reference: {undefined:?}"
    );
    let text_obj = TempProject::new("w9m3_k2_void_c11");
    build_cli(&text_obj, VOID_TU, "tu.c11", false);
    let text = std::fs::read_to_string(text_obj.path().join("tu.c11")).expect("read the C text");
    assert!(
        text.contains("extern void * evp;"),
        "the interface pointer needs its extern declaration:\n{text}"
    );
    assert!(
        text.contains("void *p;"),
        "the member renders as `void *`:\n{text}"
    );
}
