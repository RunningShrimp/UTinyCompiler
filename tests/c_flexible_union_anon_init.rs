//! r18 card 31: brace initializers for a union whose anonymous struct members
//! inject promoted fields (kernel `struct uid_gid_map`). Multiple designated
//! items targeting different fields of the SAME anonymous struct member must
//! merge into one union member; items targeting DIFFERENT union members must
//! still report `E-TYPE-UNION-INIT`.

mod common;

use common::lir_testkit::{TempProject, vm_exit_and_stdout};
use utiny_compiler::{BuildOutcome, ProjectInput, Session};

const NATIVE: &str = "c11-native/0.5";

fn write_manifest(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn diag_summary(out: &utiny_compiler::CheckOutcome) -> Vec<String> {
    out.diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect()
}

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&write_manifest(&p));
    assert!(
        out.ok,
        "{tag}: check must accept the TU, got: {:?}",
        diag_summary(&out)
    );
}

fn build_and_run(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let input = write_manifest(&p);
    let outcome: BuildOutcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("{tag}: build must succeed: {e:?}"));
    let (exit, stdout) = vm_exit_and_stdout(&outcome);
    assert_eq!(
        stdout,
        b"",
        "{tag}: program must not print, got {:?}",
        String::from_utf8_lossy(&stdout)
    );
    exit
}

fn check_union_init_error(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&write_manifest(&p));
    assert!(!out.ok, "{tag}: check must reject the TU");
    let msgs = diag_summary(&out);
    assert!(
        out.diagnostics.iter().any(|d| {
            d.code == "E-TYPE-UNION-INIT"
                && d.message == "union initializer may initialize only one member"
        }),
        "{tag}: expected E-TYPE-UNION-INIT, got: {msgs:?}"
    );
}

const UID_GID_MAP: &str = r#"
struct extent { unsigned int first, lower_first, count; };
struct uid_gid_map { union {
    struct { struct extent extent[5]; unsigned int nr_extents; };
    struct { struct extent *forward; struct extent *reverse; };
}; };
"#;

#[test]
fn anonymous_struct_fields_of_same_union_member_merge() {
    let src = format!(
        "{UID_GID_MAP}
struct uid_gid_map init_map = {{ {{ .extent[0] = {{ 0, 0, 4294967295U }}, .nr_extents = 1 }} }};
struct uid_gid_map second_map = {{ {{ .nr_extents = 2, .extent[0] = {{ 1, 2, 3 }}, .extent[1].count = 4 }} }};
struct uid_gid_map ptr_map = {{ {{ .forward = 0, .reverse = 0 }} }};
int main(void) {{
    struct uid_gid_map m = {{ {{ .extent[0] = {{ 0, 0, 4294967295U }}, .nr_extents = 1 }} }};
    struct uid_gid_map m2 = {{ {{ .nr_extents = 2, .extent[0] = {{ 1, 2, 3 }}, .extent[1].count = 4 }} }};
    if (m.extent[0].first != 0 || m.extent[0].lower_first != 0 || m.extent[0].count != 4294967295U) return 1;
    if (m.nr_extents != 1 || m.extent[1].first != 0 || m.extent[4].count != 0) return 2;
    if (init_map.extent[0].count != 4294967295U || init_map.nr_extents != 1) return 3;
    if (m2.nr_extents != 2 || m2.extent[0].first != 1 || m2.extent[0].lower_first != 2) return 4;
    if (m2.extent[0].count != 3 || m2.extent[1].count != 4) return 5;
    if (second_map.nr_extents != 2 || second_map.extent[1].count != 4) return 6;
    if (ptr_map.forward != 0 || ptr_map.reverse != 0) return 7;
    return 0;
}}
"
    );
    check_clean("anon-union-same-member-check", &src);
    assert_eq!(
        build_and_run("anon-union-same-member-run", &src),
        0,
        "same anonymous-struct union member must merge and preserve values"
    );
}

#[test]
fn distinct_union_members_are_still_rejected() {
    check_union_init_error(
        "union-named-members",
        "union U { int a; int b; };\nunion U bad = { .a = 1, .b = 2 };\nint main(void) { return 0; }\n",
    );
    let anon = format!(
        "{UID_GID_MAP}
struct uid_gid_map bad = {{ {{ .forward = 0, .nr_extents = 1 }} }};
int main(void) {{ return 0; }}
"
    );
    check_union_init_error("union-anon-different-members", &anon);
    check_union_init_error(
        "union-nested-designators",
        "struct S { union { int a; int b; } u; };\nstruct S bad = { .u.a = 1, .u.b = 2 };\nint main(void) { return 0; }\n",
    );
    check_union_init_error(
        "union-positional-two-items",
        "union U { int a; int b; };\nunion U bad = { 1, 2 };\nint main(void) { return 0; }\n",
    );
}

#[test]
fn positional_union_initialization_and_same_member_override_unchanged() {
    let src = r#"
union U { int a; int b; };
union U g = { 5 };
struct holder { union { int a; int b; }; int z; };
struct holder h = { { 7 }, 9 };
int main(void)
{
    union U l = { 6 };
    union U o = { .a = 1, .a = 2 };
    if (g.a != 5 || l.a != 6 || o.a != 2) return 1;
    if (h.a != 7 || h.z != 9) return 2;
    return 0;
}
"#;
    check_clean("union-positional-check", src);
    assert_eq!(build_and_run("union-positional-run", src), 0);
}
