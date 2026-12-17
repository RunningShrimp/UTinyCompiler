//! TEST-C-SYNTAX-01 … TEST-C-SYNTAX-04 — function-pointer/prototype
//! parameters with a sized array declarator (`u8 id[16]`).
//!
//! linux-7.3.8 `include/linux/blkdev.h:1594` (struct gendisk member
//! `int (*get_unique_id)(struct gendisk *disk, u8 id[16], enum
//! blk_unique_id id_type);`) is the first diagnostic of 13 probed kernel
//! TUs. ISO C11 §6.7.6.3p7 adjusts a parameter declared `T name[N]` to
//! `T *name` (clang/gcc accept it under `-std=c11 -pedantic`), so the
//! fix is NOT gated on CStandardMode — strict profiles accept it too.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "utiny-syntax-arrparam-{tag}-{}",
            std::process::id()
        ));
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

fn manifest(profile: &str) -> String {
    format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    )
}

/// Builds with the given profile; on failure returns the diagnostics.
fn try_build(p: &TempProject, profile: &str, src: &str) -> Result<(), Vec<Diagnostic>> {
    p.write("main.c", src);
    p.write("project.json", &manifest(profile));
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .map(|_| ())
        .map_err(|r| r.diagnostics)
}

/// Builds and asserts acceptance (the build already runs the verify gate,
/// so a successful build proves the source parses, lowers and verifies).
fn assert_build_ok(p: &TempProject, profile: &str, src: &str) {
    if let Err(diags) = try_build(p, profile, src) {
        panic!("must build under {profile}: {diags:?}");
    }
}

/// TEST-C-SYNTAX-01 — the blkdev.h:1593-1596 shape itself: a struct member
/// that is a pointer to a function whose parameters include a sized array
/// (`u8 id[16]`), with a comment between the members (the reported span
/// sits at the comment line, but the comment is irrelevant).
#[test]
fn gendisk_get_unique_id_member_with_sized_array_param() {
    let p = TempProject::new("blkdev-get-unique-id");
    assert_build_ok(
        &p,
        "c11-native/0.5",
        r#"typedef unsigned int umode_t;
typedef unsigned char u8;
enum blk_unique_id { BLK_UID_NONE };
struct gendisk_ops {
	char *(*devnode)(struct gendisk_ops *disk, umode_t *mode);
	/* returns the length of the identifier or a negative errno: */
	int (*get_unique_id)(struct gendisk_ops *disk, u8 id[16],
			enum blk_unique_id id_type);
};
int main(void) {
	return (int)(sizeof(struct gendisk_ops) > 0) - 1;
}
"#,
    );
}

/// TEST-C-SYNTAX-02 — generalized forms: sized array parameters on a
/// direct function declarator, on a typedef'd function pointer, with
/// `static` (C11 §6.7.6.3p7) and a type qualifier inside `[]`.
#[test]
fn sized_array_params_on_direct_and_typedef_declarators() {
    let p = TempProject::new("array-param-forms");
    assert_build_ok(
        &p,
        "c11-native/0.5",
        r#"int sum(int vals[8]);
int fill(int a[static 16], const int b[4]);
typedef int (*op_t)(char buf[32], unsigned n);
struct host {
	op_t run;
	int (*digest)(const unsigned char data[20]);
};
int main(void) {
	return (int)(sizeof(struct host) > 0) - 1;
}
"#,
    );
}

/// TEST-C-SYNTAX-03 — guard: the sized-array parameter is ISO C11, so the
/// strict profile c11/0.3 must accept it too (no C11Native gating).
#[test]
fn sized_array_param_accepted_under_strict_iso_profile() {
    let p = TempProject::new("strict-iso-arrparam");
    try_build(
        &p,
        "c11/0.3",
        r#"typedef unsigned char u8;
struct gendisk_ops {
	int (*get_unique_id)(struct gendisk_ops *disk, u8 id[16]);
};
int main(void) { return 0; }
"#,
    )
    .unwrap_or_else(|d| panic!("ISO sized-array param must build under c11/0.3: {d:?}"));
}

/// TEST-C-SYNTAX-04 — negative control: a genuinely malformed parameter
/// list (dangling comma) must still fail with E-C11-SYNTAX, proving the
/// parser did not turn into "accept everything".
#[test]
fn dangling_comma_in_param_list_still_rejected() {
    let p = TempProject::new("neg-dangling-comma");
    let diags = try_build(
        &p,
        "c11-native/0.5",
        r#"int f(int a[16],);
int main(void) { return 0; }
"#,
    )
    .expect_err("dangling comma must fail");
    assert!(
        diags.iter().any(|d| d.code == "E-C11-SYNTAX"),
        "expected E-C11-SYNTAX, got: {diags:?}"
    );
}

/// Builds, runs in the VM and asserts the captured stdout.
fn run_vm_expect_stdout(p: &TempProject, profile: &str, src: &str, expected: &str) {
    p.write("main.c", src);
    p.write("project.json", &manifest(profile));
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let outcome = Session::new()
        .build(&input)
        .unwrap_or_else(|r| panic!("must build under {profile}: {:?}", r.diagnostics));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// TEST-C-SYNTAX-09 — 2-D parameter `int a[][4]` adjusts to `int (*a)[4]`
/// (C11 §6.7.6.3p7: only the outermost dimension decays), so `sizeof(*a)`
/// is one row (16 bytes) and the 3x4 array `g` is accepted as `f(g)`.
#[test]
fn two_dim_array_param_is_pointer_to_row() {
    let p = TempProject::new("mdim-2d");
    run_vm_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
int g[3][4];
int f(int a[][4]) { return (int)sizeof(*a); }
int main(void) {
	printf("%d\n", f(g));
	printf("%d\n", (int)sizeof(g));
	return 0;
}
"#,
        "16\n48\n",
    );
}

/// TEST-C-SYNTAX-10 — 3-D parameter `int b[][2][3]` adjusts to
/// `int (*b)[2][3]`: `sizeof(*b)` is the inner 2x3 block (24 bytes).
#[test]
fn three_dim_array_param_is_pointer_to_inner_array() {
    let p = TempProject::new("mdim-3d");
    run_vm_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
int hs[4][2][3];
int h(int b[][2][3]) { return (int)sizeof(*b); }
int main(void) {
	printf("%d\n", h(hs));
	return 0;
}
"#,
        "24\n",
    );
}

/// TEST-C-SYNTAX-11 — decay guards: a 1-D parameter still decays to a
/// pointer (`sizeof(a) == 8`), and so does a 2-D parameter with either an
/// explicit (`int a[3][4]`) or an empty (`int a[][4]`) outer dimension.
#[test]
fn decay_guards_1d_and_2d_param_pointer_size() {
    let p = TempProject::new("mdim-guards");
    run_vm_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
int oned[16];
int twod[3][4];
int q(int a[16]) { return (int)sizeof(a); }
int r(int a[3][4]) { return (int)sizeof(a); }
int s(int a[][4]) { return (int)sizeof(a); }
int main(void) {
	printf("%d\n", q(oned));
	printf("%d\n", r(twod));
	printf("%d\n", s(twod));
	return 0;
}
"#,
        "8\n8\n8\n",
    );
}

/// TEST-C-SYNTAX-12 — ISO strictness: multidimensional array parameters
/// are plain C11, so the strict c11/0.3 profile accepts them (no GNU
/// gating), and the adjusted sizes are the C-correct ones.
#[test]
fn multidim_array_params_accepted_under_strict_iso_profile() {
    let p = TempProject::new("mdim-strict-iso");
    try_build(
        &p,
        "c11/0.3",
        r#"int g[3][4];
int hs[4][2][3];
int f(int a[][4]) { return (int)sizeof(*a); }
int h(int b[][2][3]) { return (int)sizeof(*b); }
int main(void) { return f(g) == 16 && h(hs) == 24 ? 0 : 1; }
"#,
    )
    .unwrap_or_else(|d| panic!("ISO multidim array params must build under c11/0.3: {d:?}"));
}
