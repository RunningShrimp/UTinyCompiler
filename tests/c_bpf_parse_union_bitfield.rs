//! TEST-C-BPF-01..04 — bit-field members as *direct* members of a union
//! body. L1 gap FIX-K-06: `__bpf_md_ptr` (include/uapi/linux/bpf.h:6419)
//! expands to `union { type name; __u64 :64; } __attribute__((aligned(8)))`
//! and the union member loop had no bit-field branch, derailing 61 kernel
//! TUs with a bogus `E-C11-SYNTAX @ bpf.h:6459` first diagnostic.
//!
//! Unnamed bit-fields are ISO C11 (§6.7.2.1 struct-declarator allows an
//! omitted declarator), so the strict profiles must accept them too; only
//! the *named* direct-member form stays rejected (no IR semantics yet).

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-bpf-ubf-{tag}-{}", std::process::id()));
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

fn project_input(p: &TempProject, profile: &str) -> ProjectInput {
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest")
}

fn build_outcome(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    Session::new()
        .build(&project_input(p, profile))
        .map_err(|e| format!("{e:?}"))
}

/// Builds and runs the VM program, asserting the captured stdout.
fn run_native_expect_stdout(p: &TempProject, profile: &str, src: &str, expected: &str) {
    let outcome = build_outcome(p, profile, src).unwrap_or_else(|e| panic!("must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

fn expect_diag(p: &TempProject, profile: &str, src: &str, code: &str) -> Diagnostic {
    p.write("main.c", src);
    let report = Session::new()
        .build(&project_input(p, profile))
        .expect_err("must fail");
    let diags = report.diagnostics;
    diags
        .iter()
        .find(|d| d.code == code)
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "expected {code}, got {:?}",
                diags.iter().map(|d| d.code.as_str()).collect::<Vec<_>>()
            )
        })
}

/// TEST-C-BPF-01 — the minimal `__bpf_md_ptr` repro: macro + anonymous
/// union member with `__u64 :64` + trailing `__attribute__((aligned(8)))`,
/// used twice inside a struct. Layout must match gcc/clang on x86_64
/// (`struct __sk_buff` sizes to 32).
#[test]
fn bpf_md_ptr_macro_minimal_repro() {
    let p = TempProject::new("bpf-md-ptr");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
typedef unsigned int __u32;
typedef unsigned long long __u64;
struct bpf_flow_keys;
#define __bpf_md_ptr(type, name)	\
union {					\
	type name;			\
	__u64 :64;			\
} __attribute__((aligned(8)))
struct __sk_buff {
	__u32 len;
	__u32 data;
	__u32 data_end;
	__bpf_md_ptr(struct bpf_flow_keys *, flow_keys);
	__u64 tstamp;
};
int main(void) {
	printf("%d\n", (int)sizeof(struct __sk_buff));
	return 0;
}
"#,
        "32\n",
    );
}

/// TEST-C-BPF-02 — generalized unnamed-bit-field union members. gcc/clang
/// reference (x86_64): `union { char c; long long :7; }` is 1/1 (an unnamed
/// bit-field is padding only and does not grow the union), `:0` is inert,
/// and a pointer still forces 8/8 through the named member alone.
#[test]
fn union_unnamed_bitfield_layout_matches_reference() {
    let p = TempProject::new("ubf-layout");
    run_native_expect_stdout(
        &p,
        "c11-native/0.5",
        r#"#include <stdio.h>
typedef unsigned long long __u64;
union UA { char c; long long :7; };
union UB { char c; int :0; };
union UC { char *p; __u64 :64; };
int main(void) {
	printf("%d ", (int)sizeof(union UA));
	printf("%d ", (int)_Alignof(union UA));
	printf("%d ", (int)sizeof(union UB));
	printf("%d ", (int)_Alignof(union UB));
	printf("%d ", (int)sizeof(union UC));
	printf("%d\n", (int)_Alignof(union UC));
	return 0;
}
"#,
        "1 1 1 1 8 8\n",
    );
}

/// TEST-C-BPF-03 — ISO guardrail: an unnamed bit-field in a union is plain
/// C11 (no GNU gating), so the strict `c11/0.3` profile must also accept it.
#[test]
fn strict_iso_profile_accepts_union_unnamed_bitfield() {
    let p = TempProject::new("ubf-iso");
    run_native_expect_stdout(
        &p,
        "c11/0.3",
        r#"#include <stdio.h>
union U { char c; long long :7; };
int main(void) {
	union U u;
	u.c = 3;
	printf("%d\n", (int)sizeof(union U) + u.c);
	return 0;
}
"#,
        "4\n",
    );
}

/// TEST-C-BPF-04 — a *named* bit-field as a direct union member parses
/// nowhere in the tinyconfig kernel set and has no union-IR semantics yet;
/// it must fail with the dedicated `E-TYPE-BITFIELD` diagnostic instead of
/// the derailing `E-C11-SYNTAX`.
#[test]
fn union_named_bitfield_direct_member_reports_bitfield_error() {
    let p = TempProject::new("ubf-named");
    let d = expect_diag(
        &p,
        "c11-native/0.5",
        r#"union U { char c; long long q :7; };
int main(void) { return 0; }
"#,
        "E-TYPE-BITFIELD",
    );
    assert!(
        d.message.to_lowercase().contains("union"),
        "message must name the union context: {}",
        d.message
    );
}
