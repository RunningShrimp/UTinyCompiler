//! W5-D: member lookup through anonymous struct/union members (C11
//! 6.7.2.1p13-16) for `__builtin_offsetof`/`offsetof` in constant contexts
//! and function bodies, for member access expressions, and for flexible
//! array members reached through anonymous chains. Kernel sources:
//! include/linux/stddef.h:174 `__TRAILING_OVERLAP` applied to `struct
//! hv_tlb_flush_ex`, include/hyperv/hvgdk_mini.h:588
//! `_Static_assert(offsetof(struct hv_tlb_flush_ex, gva_list) == ...)`
//! (RP6 first-error in 7 TUs, e.g. arch/x86/kernel/nmi.o). Expected values
//! are clang 21.1.8 `-std=gnu11` x86_64 compile-and-run measurements
//! (2026-12-18, fix/w5d/snip/host.c). Ambiguous injected names are
//! rejected by clang at the definition ("member of anonymous struct
//! redeclares 'x'", rc=1, sibling/direct/nested forms all rc=1); utiny
//! rejects them at the lookup site with the same constraint reading.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, RunOutput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-offsetof-anon-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn manifest(p: &TempProject, profile: &str) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest")
}

/// Builds and executes `main`, returning the process exit value.
fn run_main(tag: &str, profile: &str, code: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", code);
    let session = Session::new();
    let input = manifest(&p, profile);
    let build = session.build(&input).unwrap_or_else(|e| {
        panic!(
            "build failed for {tag}:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let out = build
        .program
        .execute_entry(RunLimitsV2::default())
        .unwrap_or_else(|d| {
            panic!(
                "run failed for {tag}: [{}] {}: {}",
                d.code, d.stage, d.message
            )
        });
    let RunOutput::V2(v2) = out else {
        panic!("expected IR v2 output for {tag}");
    };
    let val: i32 = v2
        .values
        .first()
        .expect("i32 return value")
        .display_cli()
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("expected i32 return value for {tag}"));
    val
}

/// Builds and executes `main`, returning the VM stdout.
fn run_stdout(tag: &str, profile: &str, code: &str) -> String {
    let p = TempProject::new(tag);
    p.write("main.c", code);
    let session = Session::new();
    let input = manifest(&p, profile);
    let outcome = session.build(&input).unwrap_or_else(|e| {
        panic!(
            "build failed for {tag}:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program for {tag}");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    String::from_utf8(exec.stdout).expect("stdout must be utf-8")
}

/// Asserts the source fails to compile (clang rc=1 cases) and returns the
/// diagnostic codes.
fn build_err_codes(tag: &str, profile: &str, code: &str) -> Vec<String> {
    let p = TempProject::new(tag);
    p.write("main.c", code);
    let session = Session::new();
    let input = manifest(&p, profile);
    match session.build(&input) {
        Ok(_) => panic!("{tag} must fail to compile (clang rc=1 reference)"),
        Err(e) => e.diagnostics.iter().map(|d| d.code.to_string()).collect(),
    }
}

fn assert_has_code(codes: &[String], want: &str) {
    assert!(
        codes.iter().any(|c| c == want),
        "expected diagnostic {want}, got {codes:?}"
    );
}

const K62_SRC: &str = r#"
#include <stdio.h>
#include <stddef.h>
typedef unsigned long long u64;
struct hv_vpset { u64 format; u64 valid_parts; u64 bank_contents[]; };
#define __TRAILING_OVERLAP(TYPE, NAME, FAM, ATTRS, MEMBERS)  \
	union {                                              \
		TYPE NAME;                                   \
		struct {                                     \
			unsigned char __offset_to_FAM[__builtin_offsetof(TYPE, FAM)]; \
			MEMBERS                              \
		} ATTRS;                                     \
	}
struct hv_tlb_flush_ex {
	u64 address_space;
	u64 flags;
	__TRAILING_OVERLAP(struct hv_vpset, hv_vp_set, bank_contents, __attribute__((packed)),
		u64 gva_list[];
	);
} __attribute__((packed));
_Static_assert(__builtin_offsetof(struct hv_tlb_flush_ex, hv_vp_set.bank_contents) ==
	       __builtin_offsetof(struct hv_tlb_flush_ex, gva_list), "k62");
int main(void) {
	printf("%d\n", (int)offsetof(struct hv_tlb_flush_ex, hv_vp_set.bank_contents));
	printf("%d\n", (int)offsetof(struct hv_tlb_flush_ex, gva_list));
	printf("%d\n", (int)sizeof(struct hv_tlb_flush_ex));
	return 0;
}
"#;

/// Card item 1, k62 verbatim (clang 2026-12-18: bank == gva == 32,
/// sizeof == 32; the `_Static_assert` exercises the constant path, the
/// printf arguments the function-body path — both must fold identically).
#[test]
fn k62_trailing_overlap_both_offsetof_paths_match_clang() {
    assert_eq!(
        run_stdout("k62-anon", "c11-native/0.5", K62_SRC),
        "32\n32\n32\n"
    );
}

/// Card item 2, struct A matrix (clang 2026-12-18: u == 8, c == 8,
/// l == 16, sizeof == 24; `l`/`c` sit two anonymous levels deep).
#[test]
fn anon_matrix_struct_a_matches_clang() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct A { int x; union { int u; struct { char c; long l; }; }; };
int main(void) {
    printf("%d\n", (int)offsetof(struct A, u));
    printf("%d\n", (int)offsetof(struct A, c));
    printf("%d\n", (int)offsetof(struct A, l));
    printf("%d\n", (int)sizeof(struct A));
    return 0;
}
"#;
    assert_eq!(
        run_stdout("anon-matrix-a", "c11-native/0.5", src),
        "8\n8\n16\n24\n"
    );
}

/// Card item 2, struct B matrix (clang 2026-12-18: b == 2, s == 4, t == 4,
/// sizeof == 6; `t`/`s` live in a union nested in an anonymous struct).
#[test]
fn anon_matrix_struct_b_matches_clang() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct B { char a; struct { char b; union { short s; char t; }; }; };
int main(void) {
    printf("%d\n", (int)offsetof(struct B, b));
    printf("%d\n", (int)offsetof(struct B, s));
    printf("%d\n", (int)offsetof(struct B, t));
    printf("%d\n", (int)sizeof(struct B));
    return 0;
}
"#;
    assert_eq!(
        run_stdout("anon-matrix-b", "c11-native/0.5", src),
        "2\n4\n4\n6\n"
    );
}

/// Card item 2, packed anonymous struct member (k62 ATTRS shape; clang
/// 2026-12-18: u == 2, c == 2, d == 3, sizeof == 6 — the packed anonymous
/// struct must drop the padding after `c`).
#[test]
fn anon_packed_inner_struct_matches_clang() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct PK { char a; union { short u; struct { char c; short d; } __attribute__((packed)); }; };
int main(void) {
    printf("%d\n", (int)offsetof(struct PK, u));
    printf("%d\n", (int)offsetof(struct PK, c));
    printf("%d\n", (int)offsetof(struct PK, d));
    printf("%d\n", (int)sizeof(struct PK));
    return 0;
}
"#;
    assert_eq!(
        run_stdout("anon-packed-inner", "c11-native/0.5", src),
        "2\n2\n3\n6\n"
    );
}

/// Card item 2, whole-record packed outer with anonymous members inside
/// (clang 2026-12-18: PE b == 1, i == 5, sizeof == 9; unpacked control PD
/// b == 4, i == 8, sizeof == 12).
#[test]
fn anon_outer_packed_matches_clang() {
    let src = r#"
#include <stdio.h>
#include <stddef.h>
struct PD { char a; struct { char b; union { int i; char cc; }; }; };
struct __attribute__((packed)) PE { char a; struct { char b; union { int i; char cc; }; }; };
int main(void) {
    printf("%d\n", (int)offsetof(struct PE, b));
    printf("%d\n", (int)offsetof(struct PE, i));
    printf("%d\n", (int)sizeof(struct PE));
    printf("%d\n", (int)offsetof(struct PD, b));
    printf("%d\n", (int)offsetof(struct PD, i));
    printf("%d\n", (int)sizeof(struct PD));
    return 0;
}
"#;
    assert_eq!(
        run_stdout("anon-outer-packed", "c11-native/0.5", src),
        "1\n5\n9\n4\n8\n12\n"
    );
}

/// Card item 3, member access through anonymous members (clang 2026-12-18:
/// after a.l = 5 both a.l and a.c read 5; after a.u = 1, a.c reads 1 —
/// the writes and reads land on the same overlapping bytes as clang).
#[test]
fn anon_member_access_read_write_matches_clang() {
    let src = r#"
struct A { int x; union { int u; struct { char c; long l; }; }; };
int main(void) {
    struct A a;
    a.x = 0;
    a.l = 5;
    if (a.l != 5) return 1;
    a.u = 1;
    if (a.c != 1) return 2;
    if (a.u != 1) return 3;
    return 0;
}
"#;
    assert_eq!(run_main("anon-access", "c11-native/0.5", src), 0);
}

/// Card item 4, constant path feeding a file-scope static const array:
/// `t` must have 2 elements folding to the clang offsets (clang 2026-12-18:
/// t[0] == 16, t[1] == 8), plus a typedef array length from the same fold.
#[test]
fn const_context_static_array_matches_clang() {
    let src = r#"
#include <stddef.h>
struct A { int x; union { int u; struct { char c; long l; }; }; };
static const unsigned long t[] = { offsetof(struct A, l), offsetof(struct A, c) };
typedef char buf_t[offsetof(struct A, c)];
int main(void) {
    if (sizeof(t) / sizeof(t[0]) != 2UL) return 1;
    if (t[0] != 16UL) return 2;
    if (t[1] != 8UL) return 3;
    if (sizeof(buf_t) != 8UL) return 4;
    return 0;
}
"#;
    assert_eq!(run_main("anon-const-arr", "c11-native/0.5", src), 0);
}

/// Card item 4, entry-less `--emit obj` channel: the data bytes of the
/// offsetof-initialized const symbols must match clang byte for byte
/// (native_obj_global_defs.rs per-symbol comparison style).
#[test]
fn obj_channel_data_bytes_match_clang() {
    use std::path::Path;
    use std::process::{Command, Output};
    use std::sync::OnceLock;

    fn utiny_bin() -> &'static Path {
        static BIN: OnceLock<PathBuf> = OnceLock::new();
        BIN.get_or_init(|| {
            if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
                return PathBuf::from(p);
            }
            let exe = std::env::current_exe().expect("current_exe");
            let profile_dir = exe.parent().and_then(Path::parent).expect("profile dir");
            let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
            profile_dir.join(bin_name)
        })
    }

    fn run_cli(cwd: &Path, args: &[&str]) -> Output {
        Command::new(utiny_bin())
            .current_dir(cwd)
            .args(args)
            .output()
            .expect("spawn utiny")
    }

    fn err_of(output: &Output) -> String {
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    /// Defined data symbols as (name, binding letter, value, size) from
    /// `nm -S --defined-only`; letters D/d/R/r mark data classes.
    fn data_symbols(obj: &Path) -> Vec<(String, char, u64, u64)> {
        let out = Command::new("nm")
            .args(["-S", "--defined-only"])
            .arg(obj)
            .output()
            .expect("run nm");
        assert!(out.status.success(), "nm must succeed on {obj:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        let mut rows = Vec::new();
        for line in text.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() != 4 {
                continue;
            }
            let letter = parts[2].chars().next().unwrap_or('?');
            if !matches!(letter, 'D' | 'd' | 'R' | 'r') {
                continue;
            }
            let value = u64::from_str_radix(parts[0], 16).expect("nm value hex");
            let size = u64::from_str_radix(parts[1], 16).expect("nm size hex");
            rows.push((parts[3].to_owned(), letter, value, size));
        }
        rows
    }

    let dir = std::env::temp_dir().join(format!(
        "utiny-anon-obj-{}-{}",
        std::process::id(),
        NEXT_HINT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create obj temp dir");
    fs::write(dir.join("tu.c"), OBJ_TU).expect("write tu.c");
    fs::write(
        dir.join("project.json"),
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#,
    )
    .expect("write manifest");

    let args = [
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
        "obj",
        "--cc-arg",
        "-O0",
        "--safety-checks",
        "off",
        "--out",
        "utiny.o",
    ];
    let utiny_out = run_cli(&dir, &args);
    assert!(
        utiny_out.status.success(),
        "utiny --emit obj must succeed: {}",
        err_of(&utiny_out)
    );
    let clang = Command::new("clang")
        .current_dir(&dir)
        .args(["-std=gnu11", "-O0", "-c", "tu.c", "-o", "ref.o"])
        .output()
        .expect("spawn clang");
    assert!(
        clang.status.success(),
        "clang reference compile must succeed: {}",
        String::from_utf8_lossy(&clang.stderr)
    );

    let utiny_obj = dir.join("utiny.o");
    let ref_obj = dir.join("ref.o");
    let mut a = data_symbols(&utiny_obj);
    let mut b = data_symbols(&ref_obj);
    a.sort();
    b.sort();
    // Section-relative values differ between the compilers (they order the
    // symbols inside the section differently), so rows are compared on
    // (name, binding letter, size) only; bytes are compared per symbol.
    let rows_a: Vec<(String, char, u64)> = a.iter().map(|r| (r.0.clone(), r.1, r.3)).collect();
    let rows_b: Vec<(String, char, u64)> = b.iter().map(|r| (r.0.clone(), r.1, r.3)).collect();
    assert_eq!(
        rows_a, rows_b,
        "data symbol rows (name, letter, size) must match clang"
    );

    let sections = [".data", ".rodata", ".data.rel.ro", ".bss"];
    for section in sections {
        let dump_a = dir.join(format!("a{}.bin", section.trim_start_matches('.')));
        let dump_b = dir.join(format!("b{}.bin", section.trim_start_matches('.')));
        let sec = section.to_string();
        let run_objcopy = |obj: &Path, dump: &Path| {
            let _ = fs::remove_file(dump);
            let out = Command::new("objcopy")
                .args(["--dump-section", &format!("{sec}={}", dump.display())])
                .arg(obj)
                .output()
                .expect("run objcopy");
            out.status.success() && dump.exists()
        };
        let ok_a = run_objcopy(&utiny_obj, &dump_a);
        let ok_b = run_objcopy(&ref_obj, &dump_b);
        assert_eq!(ok_a, ok_b, "{section} presence must match clang");
        if !ok_a {
            continue;
        }
        let bytes_a = fs::read(&dump_a).expect("utiny section bytes");
        let bytes_b = fs::read(&dump_b).expect("clang section bytes");
        let slice_of = |bytes: &[u8], row: &(String, char, u64, u64)| -> Vec<u8> {
            let start = row.2 as usize;
            let end = start + row.3 as usize;
            assert!(
                end <= bytes.len(),
                "{section} too short for symbol {} ({end} > {})",
                row.0,
                bytes.len()
            );
            bytes[start..end].to_vec()
        };
        for (ra, rb) in a.iter().zip(b.iter()) {
            assert_eq!(ra.0, rb.0, "row pairing must match after the row check");
            if matches!(ra.1, 'D' | 'd' | 'R' | 'r') && section != ".bss" {
                assert_eq!(
                    slice_of(&bytes_a, ra),
                    slice_of(&bytes_b, rb),
                    "data symbol {} bytes must match clang byte for byte",
                    ra.0
                );
            }
        }
    }
}

/// Card item 6, unknown member keeps both existing contracts (clang rc=1
/// "no member named 'zz'").
#[test]
fn neg_unknown_member_keeps_contracts() {
    let const_src = r#"
#include <stddef.h>
struct A { int x; union { int u; struct { char c; long l; }; }; };
_Static_assert(offsetof(struct A, zz) == 0UL, "missing member");
"#;
    let codes = build_err_codes("neg-anon-zz-const", "c11-native/0.5", const_src);
    assert_has_code(&codes, "E-TYPE-STRUCT-FIELD");

    let body_src = r#"
#include <stddef.h>
struct A { int x; union { int u; struct { char c; long l; }; }; };
int f(void) { return (int)offsetof(struct A, zz); }
"#;
    let codes = build_err_codes("neg-anon-zz-body", "c11-native/0.5", body_src);
    assert_has_code(&codes, "E-TYPE-UNKNOWN-FIELD");
}

/// Card item 6, ambiguous injected names are a constraint violation (clang
/// 21.1.8 2026-12-18 rejects all three shapes at the definition with
/// "member of anonymous struct redeclares 'x'", rc=1): utiny must reject
/// them too — never pick the first match silently.
#[test]
fn neg_ambiguous_injected_names_rejected() {
    // Two sibling anonymous aggregates inject the same name.
    let sibling = r#"
#include <stddef.h>
struct C1 { union { int x; }; struct { int x; }; };
_Static_assert(offsetof(struct C1, x) == 0UL, "ambiguous sibling");
"#;
    let codes = build_err_codes("neg-anon-dup-sibling", "c11-native/0.5", sibling);
    assert_has_code(&codes, "E-TYPE-STRUCT-FIELD");

    // Direct member collides with an injected name.
    let direct = r#"
#include <stddef.h>
struct C2 { int y; union { int x; }; struct { double x; }; };
_Static_assert(offsetof(struct C2, x) == 0UL, "ambiguous direct");
"#;
    let codes = build_err_codes("neg-anon-dup-direct", "c11-native/0.5", direct);
    assert_has_code(&codes, "E-TYPE-STRUCT-FIELD");

    // The same name at two anonymous nesting levels.
    let nested = r#"
#include <stddef.h>
struct C3 { struct { int x; struct { int x; }; }; };
_Static_assert(offsetof(struct C3, x) == 0UL, "ambiguous nested");
"#;
    let codes = build_err_codes("neg-anon-dup-nested", "c11-native/0.5", nested);
    assert_has_code(&codes, "E-TYPE-STRUCT-FIELD");

    // Member access through the ambiguous name must also be rejected.
    let access = r#"
struct C1 { union { int x; }; struct { int x; }; };
int main(void) {
    struct C1 v;
    v.x = 1;
    return v.x;
}
"#;
    let codes = build_err_codes("neg-anon-dup-access", "c11-native/0.5", access);
    assert_has_code(&codes, "E-TYPE-UNKNOWN-FIELD");
}

/// Object TU for the `--emit obj` comparison (card item 4): plain const
/// globals initialized from anonymous-promoted offsetof values; clang
/// 2026-12-18 folds t = {16, 8} and q = 8.
const OBJ_TU: &str = r#"
struct A { int x; union { int u; struct { char c; long l; }; }; };
const unsigned long t[2] = { __builtin_offsetof(struct A, l), __builtin_offsetof(struct A, c) };
const unsigned short q = __builtin_offsetof(struct A, c);
"#;

static NEXT_HINT: AtomicU64 = AtomicU64::new(1);
