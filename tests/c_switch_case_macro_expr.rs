//! r18 card 35: case labels whose constant expression contains the kernel
//! `_IOC_TYPECHECK` shape `sizeof(t) == sizeof(t[1]) ...`, where `t` is a
//! struct with a flexible array member (`block/ioctl.c` BLKREPORTZONE,
//! `fs/ioctl.c` FS_IOC_FIEMAP). The array-of-FAM-struct `sizeof(t[1])` used
//! to fail parsing with E-TYPE-FLEX-ARRAY, which aborted the switch parse and
//! cascaded `E-C11-SYNTAX: expected expression` over every following `case`.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

const NATIVE: &str = "c11-native/0.5";

const MACROS: &str = r#"
struct blk_zone { unsigned long long start; unsigned long long len; unsigned char type; };
struct blk_zone_report {
	unsigned long long sector;
	unsigned int nr_zones;
	unsigned int flags;
	struct blk_zone zones[];
};
struct blk_zone_range { unsigned long long sector; unsigned long long nr_sectors; };
struct fiemap_extent { unsigned long long fe_logical; };
struct fiemap {
	unsigned long long fm_start;
	unsigned long long fm_length;
	unsigned int fm_flags;
	unsigned int fm_mapped_extents;
	unsigned int fm_extent_count;
	unsigned int fm_reserved;
	struct fiemap_extent fm_extents[];
};

#define _IOC_NRBITS 8
#define _IOC_TYPEBITS 8
#define _IOC_SIZEBITS 14
#define _IOC_DIRBITS 2
#define _IOC_NRSHIFT 0
#define _IOC_TYPESHIFT (_IOC_NRSHIFT + _IOC_NRBITS)
#define _IOC_SIZESHIFT (_IOC_TYPESHIFT + _IOC_TYPEBITS)
#define _IOC_DIRSHIFT (_IOC_SIZESHIFT + _IOC_SIZEBITS)
#define _IOC_NONE 0U
#define _IOC_WRITE 1U
#define _IOC_READ 2U
#define _IOC(dir, type, nr, size) \
	(((dir) << _IOC_DIRSHIFT) | \
	 ((type) << _IOC_TYPESHIFT) | \
	 ((nr) << _IOC_NRSHIFT) | \
	 ((size) << _IOC_SIZESHIFT))
extern unsigned int __invalid_size_argument_for_IOC;
#define _IOC_TYPECHECK(t) \
	((sizeof(t) == sizeof(t[1]) && \
	  sizeof(t) < (1 << _IOC_SIZEBITS)) ? \
	  sizeof(t) : __invalid_size_argument_for_IOC)
#define _IO(type, nr) _IOC(_IOC_NONE, (type), (nr), 0)
#define _IOR(type, nr, argtype) _IOC(_IOC_READ, (type), (nr), (_IOC_TYPECHECK(argtype)))
#define _IOW(type, nr, argtype) _IOC(_IOC_WRITE, (type), (nr), (_IOC_TYPECHECK(argtype)))
#define _IOWR(type, nr, argtype) _IOC(_IOC_READ | _IOC_WRITE, (type), (nr), (_IOC_TYPECHECK(argtype)))

#define BLKREPORTZONE _IOWR(0x12, 130, struct blk_zone_report)
#define BLKREPORTZONEV2 _IOWR(0x12, 142, struct blk_zone_report)
#define BLKRESETZONE _IOW(0x12, 131, struct blk_zone_range)
#define FS_IOC_FIEMAP _IOWR('f', 11, struct fiemap)
#define FIGETBSZ _IO(0x00, 2)
#define BLKGETDISKSEQ _IOR(0x12, 126, unsigned long long)
"#;

const SWITCH_SRC: &str = r#"
static int report(unsigned int cmd)
{
	return cmd == BLKREPORTZONEV2 ? 12 : 11;
}
static int zone(unsigned int cmd)
{
	return cmd == BLKRESETZONE ? 13 : -1;
}
static int fiemap(unsigned int cmd)
{
	return cmd == FS_IOC_FIEMAP ? 14 : -1;
}
static int bsz(unsigned int cmd)
{
	return cmd == FIGETBSZ ? 15 : -1;
}
static int seq(unsigned int cmd)
{
	return cmd == BLKGETDISKSEQ ? 16 : -1;
}
static int dispatch(unsigned int cmd)
{
	switch (cmd) {
	case BLKREPORTZONE:
	case BLKREPORTZONEV2:
		return report(cmd);
	case BLKRESETZONE:
		return zone(cmd);
	case FS_IOC_FIEMAP:
		return fiemap(cmd);
	case FIGETBSZ:
		return bsz(cmd);
	case BLKGETDISKSEQ:
		return seq(cmd);
	case 7:
		return 7;
	default:
		return 99;
	}
}
"#;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-r18c35-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn project(&self, profile: &str, src: &str) -> ProjectInput {
        self.write("main.c", src);
        self.write(
            "project.json",
            &format!(
                "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
            ),
        );
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("load manifest")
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

fn check(p: &TempProject, profile: &str, src: &str) -> (bool, Vec<(String, String)>) {
    let input = p.project(profile, src);
    let res = Session::new().check(&input);
    let diags = res
        .diagnostics
        .iter()
        .map(|d| (d.code.clone(), d.message.clone()))
        .collect();
    (res.ok, diags)
}

fn assert_clean(p: &TempProject, profile: &str, src: &str) {
    let (ok, diags) = check(p, profile, src);
    assert!(ok, "check must accept the TU, got: {diags:?}");
}

#[test]
fn switch_case_ioctl_macro_exprs_check_clean() {
    let p = TempProject::new("check");
    assert_clean(&p, NATIVE, &format!("{MACROS}{SWITCH_SRC}"));
}

#[test]
fn switch_case_ioctl_macro_exprs_dispatch_in_vm() {
    let p = TempProject::new("vm");
    let main = r#"
static int check_all(void)
{
	if (dispatch(BLKREPORTZONE) != 11)
		return 1;
	if (dispatch(BLKREPORTZONEV2) != 12)
		return 2;
	if (dispatch(BLKRESETZONE) != 13)
		return 3;
	if (dispatch(FS_IOC_FIEMAP) != 14)
		return 4;
	if (dispatch(FIGETBSZ) != 15)
		return 5;
	if (dispatch(BLKGETDISKSEQ) != 16)
		return 6;
	if (dispatch(7) != 7)
		return 7;
	if (dispatch(0xdeadbeefU) != 99)
		return 8;
	return 0;
}
int main(void) { return check_all(); }
"#;
    let input = p.project(NATIVE, &format!("{MACROS}{SWITCH_SRC}{main}"));
    let outcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("build must succeed: {e:?}"));
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    let ret = match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => -1,
    };
    assert_eq!(ret, 0, "ioctl macro switch dispatch mismatch");
}

#[test]
fn malformed_case_expression_still_reports_syntax_error() {
    let p = TempProject::new("syntax");
    let src = "int f(int x) { switch (x) { case +: return 1; default: return 0; } }\n";
    let (ok, diags) = check(&p, NATIVE, src);
    assert!(!ok, "malformed case label must be rejected");
    assert!(
        diags
            .iter()
            .any(|(code, msg)| code == "E-C11-SYNTAX" && msg == "expected expression"),
        "expected E-C11-SYNTAX expected expression, got: {diags:?}"
    );
}

#[test]
fn duplicate_case_after_macro_expansion_still_reports_dup_case() {
    let p = TempProject::new("dup");
    let src = format!(
        "{MACROS}
int f(unsigned int cmd) {{
	switch (cmd) {{
	case BLKREPORTZONE:
		return 1;
	case BLKREPORTZONEV2:
		return 2;
	case FS_IOC_FIEMAP:
		return 3;
	case FIGETBSZ:
		return 4;
	case FIGETBSZ:
		return 5;
	default:
		return 0;
	}}
}}
"
    );
    let (ok, diags) = check(&p, NATIVE, &src);
    assert!(!ok, "duplicate case must be rejected");
    assert!(
        diags.iter().any(|(code, _)| code == "E-C11-DUP-CASE"),
        "expected E-C11-DUP-CASE, got: {diags:?}"
    );
}

#[test]
fn strict_iso_profile_keeps_rejecting_array_of_flex_struct() {
    let p = TempProject::new("strict");
    let src = format!(
        "{MACROS}
int f(unsigned int cmd) {{
	switch (cmd) {{
	case FS_IOC_FIEMAP:
		return 1;
	default:
		return 0;
	}}
}}
"
    );
    let (ok, diags) = check(&p, "c11/0.3", &src);
    assert!(
        !ok,
        "strict ISO profile must keep rejecting the GNU extension"
    );
    assert!(
        diags.iter().any(|(code, _)| code == "E-TYPE-FLEX-ARRAY"),
        "expected E-TYPE-FLEX-ARRAY, got: {diags:?}"
    );
}
