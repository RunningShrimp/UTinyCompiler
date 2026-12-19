//! W9M-3 K1: the address of an extern object whose record type stays
//! incomplete in this TU (kernel mnt_idmapping.h:11 `extern struct mnt_idmap
//! nop_mnt_idmap;`, the record body never seen). Root cause: the declaration
//! registered the name only in `env.global_var_types` — "no globals slot at
//! all" — so no function bound the cell and `&nop_mnt_idmap` reported
//! `E-C11-DECLARATION: unknown local nop_mnt_idmap` (RP14: fs.h:2485 in 490
//! TUs, sched.h:2490/2505 `runqueues` in 473/452, mnt_idmapping.h:30 in
//! 442). C11 6.3.2.1/6.5.3.4 allow taking the address of such an object,
//! comparing and passing the pointer; only member access, `sizeof` and a
//! whole-object assignment need the body.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` (probe 2026-12-19):
//! OPAQUE_TU compiles and its object references `nop_mnt_idmap` and
//! `other_map` without defining either; the three negative programs are
//! errors (`invalid application of 'sizeof' to an incomplete type`,
//! `incomplete definition of type`, `incomplete type ... is not assignable`).
//!
//! An interface object has no definition in the TU, so the VM cannot run it
//! (a definition would make it an ordinary global): the evidence is `check`
//! plus the entry-less c11-emit object and C text. The VM and native lanes
//! run a CONTROL with the definition in the same TU, which only shows the
//! address binding itself is sound.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for, run_cli};

const NATIVE: &str = "c11-native/0.5";

/// `struct mnt_idmap` is never completed: the two objects can only be
/// addressed, compared and passed.
const OPAQUE_TU: &str = "struct mnt_idmap;\n\
                         extern struct mnt_idmap nop_mnt_idmap;\n\
                         extern struct mnt_idmap other_map;\n\
                         struct owner { struct mnt_idmap *map; int v; };\n\
                         struct owner o;\n\
                         \n\
                         int same(const struct mnt_idmap *a, const struct mnt_idmap *b) { return a == b; }\n\
                         int cmp(void) { return &nop_mnt_idmap == &other_map; }\n\
                         int pass(void) { return same(&nop_mnt_idmap, (const struct mnt_idmap *)0); }\n\
                         void store(void) { o.map = &nop_mnt_idmap; }\n";

/// The control: the record is completed and the object defined in the same
/// TU, so it is an ordinary global — only the address binding is exercised.
/// `const` because a mutable file-scope aggregate is beyond the linked LIR
/// lanes (`E-LIR-UNSUPPORTED-INST: mutable file-scope global cell`), which
/// is not this test's subject.
const CONTROL: &str = "struct mnt_idmap;\n\
                       extern struct mnt_idmap nop_mnt_idmap;\n\
                       struct mnt_idmap { int v; };\n\
                       const struct mnt_idmap nop_mnt_idmap = { 7 };\n\
                       struct owner { const struct mnt_idmap *map; };\n\
                       int main(void) {\n\
                           struct mnt_idmap local = { 9 };\n\
                           struct owner o;\n\
                           int r = 0;\n\
                           o.map = &nop_mnt_idmap;\n\
                           r += (o.map == &nop_mnt_idmap) != 1;\n\
                           r += (o.map == &local) != 0;\n\
                           r += o.map->v != 7;\n\
                           return r;\n\
                       }\n";

const OPAQUE_DECL: &str = "struct mnt_idmap;\nextern struct mnt_idmap nop_obj;\n";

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

fn build_args(out: &str, obj: bool) -> Vec<String> {
    let mut args: Vec<String> = [
        "build",
        "--manifest",
        "project.json",
        "--target",
        "native",
        "--target-triple",
        "x86_64-unknown-linux-gnu",
        "--backend",
        "c11-emit",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    if obj {
        args.extend(
            [
                "--emit",
                "obj",
                "--cc-arg",
                "-O0",
                "--safety-checks",
                "off",
                "--out",
                out,
            ]
            .iter()
            .map(|s| (*s).to_owned()),
        );
    } else {
        // `--emit c11` takes no cc argument; the C text is not compiled.
        args.extend(
            ["--emit", "c11", "--out", out]
                .iter()
                .map(|s| (*s).to_owned()),
        );
    }
    args
}

/// `utiny build` of `src` through c11-emit in `p`: the CLI output and the
/// artifact path (`obj`: `--emit obj`, otherwise the C text).
fn build_cli(p: &TempProject, src: &str, out: &str, obj: bool) -> (String, PathBuf) {
    manifest_in(p, src, false);
    let owned = build_args(out, obj);
    let args: Vec<&str> = owned.iter().map(String::as_str).collect();
    let output = run_cli(p.path(), &args);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "the build must succeed:\n{text}");
    (text, p.path().join(out))
}

/// The symbol names `nm --defined-only` lists for `obj`.
fn nm_defined(obj: &Path) -> Vec<String> {
    let out = Command::new("nm")
        .arg("--defined-only")
        .arg(obj)
        .output()
        .expect("run nm");
    assert!(out.status.success(), "nm must succeed on {obj:?}");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_whitespace().next_back().map(str::to_owned))
        .collect()
}

/// The symbol names `nm -u` lists for `obj`.
fn nm_undefined(obj: &Path) -> Vec<String> {
    let out = Command::new("nm")
        .arg("-u")
        .arg(obj)
        .output()
        .expect("run nm");
    assert!(out.status.success(), "nm must succeed on {obj:?}");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_whitespace().next_back().map(str::to_owned))
        .collect()
}

/// `check` accepts every use that needs only the address.
#[test]
fn check_accepts_the_address_of_an_opaque_extern_object() {
    let (ok, diags) = check_src("w9m3_k1_check", OPAQUE_TU);
    assert!(
        ok,
        "`&nop_mnt_idmap` on an incomplete record must pass check:\n{}",
        diags.join("\n")
    );
}

/// The entry-less object references the two objects and defines neither
/// (clang: `U nop_mnt_idmap`, `U other_map`), and keeps the definitions this
/// TU does own.
#[test]
fn object_references_the_objects_without_defining_them() {
    let p = TempProject::new("w9m3_k1_obj");
    let (_, obj) = build_cli(&p, OPAQUE_TU, "tu.o", true);
    let undefined = nm_undefined(&obj);
    let defined = nm_defined(&obj);
    for name in ["nop_mnt_idmap", "other_map"] {
        assert!(
            undefined.iter().any(|n| n == name),
            "{name} must be an undefined reference: {undefined:?}"
        );
        assert!(
            !defined.iter().any(|n| n == name),
            "{name} is an interface object and must not be defined here: {defined:?}"
        );
    }
    for name in ["o", "same", "cmp", "pass", "store"] {
        assert!(
            defined.iter().any(|n| n == name),
            "this TU owns {name}: {defined:?}"
        );
    }
}

/// A module that owns no storage at all: two interface objects and the
/// functions that address them (r11: `nm -u` lists only the runtime's
/// `memset`; the reference was lowered to a function-private object).
const REFERENCE_ONLY_TU: &str = "struct key { int a; };\n\
                                 extern struct key ext;\n\
                                 extern struct mnt_idmap opaque;\n\
                                 struct key *key_of(void) { return &ext; }\n\
                                 const struct mnt_idmap *map_of(void) { return &opaque; }\n";

/// The reference survives in a module without any owned cell: both objects
/// are undefined references and neither is defined.
#[test]
fn object_references_interface_objects_in_a_module_without_storage() {
    let p = TempProject::new("w9m3_k1_refonly");
    let (_, obj) = build_cli(&p, REFERENCE_ONLY_TU, "tu.o", true);
    let undefined = nm_undefined(&obj);
    let defined = nm_defined(&obj);
    for name in ["ext", "opaque"] {
        assert!(
            undefined.iter().any(|n| n == name),
            "{name} must be an undefined reference: {undefined:?}"
        );
        assert!(
            !defined.iter().any(|n| n == name),
            "{name} must not be defined here: {defined:?}"
        );
    }
}

/// The emitted C declares the objects `extern` with their record type and
/// never completes the opaque record.
#[test]
fn c_text_declares_the_objects_and_keeps_the_record_incomplete() {
    let p = TempProject::new("w9m3_k1_c11");
    build_cli(&p, OPAQUE_TU, "tu.c11", false);
    let text = std::fs::read_to_string(p.path().join("tu.c11")).expect("read the C text");
    assert!(
        text.contains("extern struct mnt_idmap nop_mnt_idmap;"),
        "the object needs its extern declaration:\n{text}"
    );
    assert!(
        text.contains("extern struct mnt_idmap other_map;"),
        "the second object needs its extern declaration:\n{text}"
    );
    assert!(
        !text.contains("struct mnt_idmap {"),
        "the record stays incomplete in this TU:\n{text}"
    );
}

/// Control (the object defined in this TU): the bound address is the
/// object's, on the VM ...
#[test]
fn control_with_a_definition_runs_on_the_vm() {
    assert_eq!(
        vm_run("w9m3_k1_vm", CONTROL),
        0,
        "VM: a nonzero bit marks a wrong address"
    );
}

/// ... and through the c11-emit backend.
#[test]
fn control_with_a_definition_runs_natively() {
    let p = TempProject::new("w9m3_k1_native");
    Session::new()
        .build(&manifest_in(&p, CONTROL, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w9m3_k1_native"),
        "w9m3-k1-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// What needs the record body is still an error, as in clang: `sizeof` ...
#[test]
fn sizeof_of_the_opaque_object_is_still_rejected() {
    let (ok, diags) = check_src(
        "w9m3_k1_sizeof",
        &format!("{OPAQUE_DECL}int f(void) {{ return (int)sizeof(nop_obj); }}\n"),
    );
    assert!(!ok, "sizeof of an incomplete record must fail check");
    assert!(
        diags.iter().any(|d| d.starts_with("[E-TYPE-INCOMPLETE]")),
        "expected E-TYPE-INCOMPLETE; got:\n{}",
        diags.join("\n")
    );
}

/// ... member access ...
#[test]
fn member_access_on_the_opaque_object_is_still_rejected() {
    let (ok, diags) = check_src(
        "w9m3_k1_member",
        &format!("{OPAQUE_DECL}int f(void) {{ return nop_obj.field; }}\n"),
    );
    assert!(
        !ok,
        "member access into an incomplete record must fail check"
    );
    assert!(!diags.is_empty(), "the rejection must carry a diagnostic");
}

/// ... and a whole-object assignment through a pointer to it.
#[test]
fn assigning_the_opaque_object_is_still_rejected() {
    let (ok, diags) = check_src(
        "w9m3_k1_assign",
        &format!(
            "{OPAQUE_DECL}int f(void) {{ struct mnt_idmap *p = &nop_obj; *p = *p; return 0; }}\n"
        ),
    );
    assert!(!ok, "assigning an incomplete record must fail check");
    assert!(
        diags.iter().any(|d| d.starts_with("[E-TYPE-INCOMPLETE]")),
        "expected E-TYPE-INCOMPLETE; got:\n{}",
        diags.join("\n")
    );
}
