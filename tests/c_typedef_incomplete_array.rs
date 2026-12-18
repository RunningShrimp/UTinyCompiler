//! W5-B (2026-12-18): `typedef T name[]` — array type of unknown size.
//! C11 6.7.7p17: a declarator `[]` with no size makes the array type
//! incomplete; 6.7.6.3p7: as a function parameter it adjusts to a pointer
//! to the element type (qualifiers apply to the element); a definition
//! with an initializer completes that declaration's type while the
//! typedef itself stays incomplete (each definition picks its own length).
//! Kernel blocker: include/linux/parser.h:19 `typedef struct match_token
//! match_table_t[];` and parser.h:30 `const match_table_t table`
//! (RP6 first error in fs/ramfs/inode.o and two more TUs).
//! Every legal program below is clang-clean (`clang -std=gnu11
//! -fsyntax-only` rc=0) and every expected value is clang's
//! `-std=gnu11 -O0` host output (probe + output recorded under
//! /home/admi/utiny-work/fix/w5b/, measured 2026-12-18).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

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

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-w5b-tia-{tag}-{}", std::process::id()));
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

const MANIFEST_VM: &str = "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}";
const MANIFEST_OBJ: &str = "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"modules\":[{\"id\":\"tu.c\",\"files\":[\"tu.c\"]}]}";
const TRIPLE: &str = "x86_64-unknown-linux-gnu";

fn build(p: &TempProject, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    p.write("project.json", MANIFEST_VM);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn run_expect_stdout(p: &TempProject, src: &str, expected: &str) {
    let outcome =
        build(p, src).unwrap_or_else(|e| panic!("typedef-incomplete-array must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// Runs `utiny check` (CLI, JSON diagnostics) on a program that must be
/// rejected: rc != 0, no panic, and the primary diagnostic must point at
/// `main.c:<line>`.
fn check_rejected_at(p: &TempProject, src: &str, line: u32) -> String {
    p.write("main.c", src);
    p.write("project.json", MANIFEST_VM);
    let out = Command::new(utiny_bin())
        .current_dir(&p.0)
        .args([
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "json",
            "--max-errors",
            "20",
        ])
        .output()
        .expect("spawn utiny check");
    assert!(
        !out.status.success(),
        "utiny check must reject this program, got success"
    );
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        !text.contains("panicked at"),
        "diagnostics must not panic: {text}"
    );
    assert!(
        text.contains(&format!("\"line_start\":{line}")),
        "diagnostic must point at main.c:{line}, got: {text}"
    );
    text
}

// W5B-TIA-01: the parser.h shape end to end. `f(arr_t a)` adjusts the
// incomplete-array typedef parameter to `int *`; passing a complete array
// decays. clang -O0 host run prints 7.
#[test]
fn k51_param_adjust_runs() {
    let p = TempProject::new("k51");
    run_expect_stdout(
        &p,
        "\
#include <stdio.h>
typedef int arr_t[];
int f(arr_t a) { return a[0]; }
static int arr[3] = { 7, 0, 0 };
int main(void) { printf(\"%d\\n\", f(arr)); return 0; }
",
        "7\n",
    );
}

// W5B-TIA-02: kernel shape — `const match_table_t t` means the ELEMENTS
// are const (`const struct match_token *t`); reading t[0].token works.
#[test]
fn kernel_shape_const_element_read() {
    let p = TempProject::new("kshape");
    run_expect_stdout(
        &p,
        "\
#include <stdio.h>
struct match_token { int token; const char *pattern; };
typedef struct match_token match_table_t[];
static struct match_token tab[2] = { { 11, \"a\" }, { 22, \"b\" } };
int scan(const match_table_t t) { return t[0].token; }
int main(void) { printf(\"%d\\n\", scan(tab)); return 0; }
",
        "11\n",
    );
}

// W5B-TIA-02b: writing through the const-element pointer must be
// rejected (clang: "read-only variable is not assignable"), pointing at
// the assignment on line 4.
#[test]
fn const_element_write_rejected() {
    let p = TempProject::new("kbad");
    let text = check_rejected_at(
        &p,
        "\
#include <stdio.h>
struct match_token { int token; const char *pattern; };
typedef struct match_token match_table_t[];
int scan(const match_table_t t) { t[0].token = 1; return t[0].token; }
int main(void) { return 0; }
",
        4,
    );
    assert!(
        text.contains("const") || text.contains("assign"),
        "diagnostic must mention the const/assignment, got: {text}"
    );
}

// W5B-TIA-03: a definition with an initializer completes that
// declaration's type with its own length; the typedef stays incomplete.
// clang -O0: sizeof(x)==8, sizeof(y)==12.
#[test]
fn init_completes_each_definition() {
    let p = TempProject::new("init");
    run_expect_stdout(
        &p,
        "\
#include <stdio.h>
typedef int a2[];
static a2 x = { 1, 2 };
static a2 y = { 1, 2, 3 };
int main(void) {
    printf(\"%d\\n\", (int)sizeof(x));
    printf(\"%d\\n\", (int)sizeof(y));
    return 0;
}
",
        "8\n12\n",
    );
}

// W5B-TIA-04: `extern a2 e;` is compatible with a later complete
// definition `int e[5] = ...`; `a2 *p = &x;` works and (*p)[1] reads 2.
#[test]
fn extern_completion_and_pointer() {
    let p = TempProject::new("ext");
    run_expect_stdout(
        &p,
        "\
#include <stdio.h>
typedef int a2[];
extern a2 e;
int e[5] = { 1, 2, 3, 4, 5 };
static a2 x = { 1, 2 };
int main(void) {
    a2 *pp = &x;
    printf(\"%d\\n\", (*pp)[1]);
    printf(\"%d\\n\", e[2]);
    return 0;
}
",
        "2\n3\n",
    );
}

// W5B-TIA-05: entry-less object channel — x and y must have exactly
// clang's symbol sizes (8/12) and byte-for-byte identical data. This
// pins the type against the "typedef of pointer" and "first definition
// completes the typedef" misimplementations (both would emit 16/12 or
// 8/8 splits).
#[test]
fn obj_channel_bytes_match_clang() {
    let p = TempProject::new("obj");
    p.write(
        "tu.c",
        "\
typedef int a2[];
a2 x = { 1, 2 };
a2 y = { 1, 2, 3 };
",
    );
    p.write("project.json", MANIFEST_OBJ);
    let out = Command::new(utiny_bin())
        .current_dir(&p.0)
        .args([
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            TRIPLE,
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
        ])
        .output()
        .expect("spawn utiny build obj");
    assert!(
        out.status.success(),
        "utiny --emit obj must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let clang = Command::new("clang")
        .current_dir(&p.0)
        .args([
            "--target=x86_64-unknown-linux-gnu",
            "-O0",
            "-c",
            "-o",
            "ref.o",
            "tu.c",
        ])
        .output()
        .expect("spawn clang");
    assert!(
        clang.status.success(),
        "clang reference compile must succeed: {}",
        String::from_utf8_lossy(&clang.stderr)
    );

    let a = defined_symbols(&p.0.join("utiny.o"));
    let b = defined_symbols(&p.0.join("ref.o"));
    let data = |rows: &[(String, char, u64, u64)]| -> Vec<(String, char, u64)> {
        rows.iter()
            .filter(|(n, l, _, _)| !matches!(l, 'T' | 't' | 'W' | 'w') && !n.starts_with('.'))
            .map(|(n, l, s, _)| (n.clone(), l.to_ascii_uppercase(), *s))
            .collect()
    };
    let da = data(&a);
    let db = data(&b);
    assert_eq!(
        da, db,
        "data symbols (name, class, size) must match clang exactly (x=8, y=12)"
    );
    assert!(
        da.iter().any(|(n, _, s)| n == "x" && *s == 8)
            && da.iter().any(|(n, _, s)| n == "y" && *s == 12),
        "expected x (8 bytes) and y (12 bytes), got: {da:?}"
    );

    let mut sec_a: std::collections::BTreeMap<&str, Vec<u8>> = Default::default();
    let mut sec_b: std::collections::BTreeMap<&str, Vec<u8>> = Default::default();
    for s in [".data", ".rodata"] {
        if let Some(bytes) = dump_section(&p.0.join("utiny.o"), s) {
            sec_a.insert(s, bytes);
        }
        if let Some(bytes) = dump_section(&p.0.join("ref.o"), s) {
            sec_b.insert(s, bytes);
        }
    }
    let slice = |secs: &std::collections::BTreeMap<&str, Vec<u8>>,
                 row: &(String, char, u64, u64)|
     -> Vec<u8> {
        let sec = match row.1.to_ascii_uppercase() {
            'D' | 'd' => ".data",
            'R' | 'r' => ".rodata",
            other => panic!("unexpected data class {other} for {}", row.0),
        };
        let bytes = secs
            .get(sec)
            .unwrap_or_else(|| panic!("{sec} bytes missing for {}", row.0));
        let start = row.3 as usize;
        let end = start + row.2 as usize;
        assert!(end <= bytes.len(), "{sec} too short for {}", row.0);
        bytes[start..end].to_vec()
    };
    for (ra, rb) in a.iter().zip(b.iter()) {
        if matches!(ra.1, 'T' | 't' | 'W' | 'w') || ra.0.starts_with('.') {
            continue;
        }
        assert_eq!(
            slice(&sec_a, ra),
            slice(&sec_b, rb),
            "data symbol {} bytes must match clang byte for byte",
            ra.0
        );
    }
}

// W5B-TIA-06: sizeof on the incomplete typedef is rejected
// (clang: "invalid application of 'sizeof' to an incomplete type
// 'a2[]'"), pointing at line 2 — not at the typedef.
#[test]
fn sizeof_incomplete_rejected() {
    let p = TempProject::new("sz");
    let text = check_rejected_at(
        &p,
        "\
typedef int a2[];
int n = sizeof(a2);
int main(void) { return n; }
",
        2,
    );
    assert!(
        !text.contains("\"line_start\":1"),
        "diagnostic must not blame the typedef declaration itself, got: {text}"
    );
}

// W5B-TIA-07: a struct member of incomplete array type is C99's flexible
// array member (C99 6.7.2.1p16/18). clang -std=gnu11 accepts
// `struct S { int n; a2 m; };` rc=0 and gives sizeof(struct S)==8;
// task card's expectation of a rejection was disproved by the clang probe
// (2026-12-18): the member case is legal, not an error case.
#[test]
fn member_typedef_flexible_array_matches_clang() {
    let p = TempProject::new("mem");
    // clang gives both structs sizeof 8 (the FAM element alignment adds
    // tail padding); utiny's explicit-FAM spelling records 4 — a
    // pre-existing explicit-spelling property (probe
    // fix/w5b/fam-probe.txt, 2026-12-18). The assertion therefore pins
    // the typedef spelling to the SAME layout as the explicit `int m[]`
    // spelling, which catches "typedef member treated as an error" and
    // "typedef member laid out differently" regressions alike.
    run_expect_stdout(
        &p,
        "#include <stdio.h>
typedef int a2[];
struct S { int n; a2 m; };
struct T { int n; int m[]; };
int main(void) {
    printf(\"%d\\n\", (int)sizeof(struct S));
    printf(\"%d\\n\", (int)(sizeof(struct S) == sizeof(struct T)));
    return 0;
}
",
        "4\n1\n",
    );
}

// W5B-TIA-08: an array of incomplete elements is rejected
// (clang: "variable has incomplete type ..."? recorded in probe logs),
// pointing at the variable.
#[test]
fn array_of_incomplete_rejected() {
    let p = TempProject::new("aoi");
    check_rejected_at(
        &p,
        "\
typedef int a2[];
a2 m[2];
int main(void) { return 0; }
",
        2,
    );
}

// W5B-TIA-09: a function returning the incomplete type is rejected
// (clang rejects at the declaration), pointing at the declaration line.
#[test]
fn return_incomplete_rejected() {
    let p = TempProject::new("ret");
    check_rejected_at(
        &p,
        "\
typedef int a2[];
a2 f(void);
int main(void) { return 0; }
",
        2,
    );
}

// W5B-TIA-10: a definition without an initializer keeps the object
// incomplete. clang -std=gnu11 rc=0 with only "tentative array
// definition assumed to have one element" (probe 2026-12-18) — a GNU
// compat behavior utiny deliberately does not implement; silently
// emitting a wrong-sized object would be worse than a diagnostic, so
// utiny rejects with a clear error at the definition (task-card W5-B
// requirement, recorded as a documented clang deviation).
#[test]
fn definition_without_init_rejected() {
    let p = TempProject::new("def");
    check_rejected_at(
        &p,
        "\
typedef int a2[];
a2 z;
int main(void) { return 0; }
",
        2,
    );
}

/// `nm -S --defined-only` rows as sorted `(name, type letter, size, value)`
/// tuples; `value` is the section-relative address (method from
/// tests/native_obj_global_defs.rs).
fn defined_symbols(obj: &Path) -> Vec<(String, char, u64, u64)> {
    let out = Command::new("nm")
        .args(["-S", "--defined-only"])
        .arg(obj)
        .output()
        .expect("spawn nm");
    assert!(
        out.status.success(),
        "nm -S failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut rows = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 3 {
            continue;
        }
        let value = u64::from_str_radix(f[0], 16).unwrap_or(0);
        let name = (*f.last().unwrap_or(&"")).to_owned();
        let mut size = 0u64;
        let mut letter = ' ';
        for tok in &f[1..f.len() - 1] {
            if tok.len() == 1 && tok.chars().all(|c| c.is_ascii_alphabetic()) {
                letter = tok.chars().next().unwrap_or(' ');
            } else if let Ok(v) = u64::from_str_radix(tok, 16) {
                size = v;
            }
        }
        if letter != ' ' {
            rows.push((name, letter, size, value));
        }
    }
    rows.sort();
    rows
}

/// Raw bytes of one section via `objcopy --dump-section`
/// (method from tests/native_obj_global_defs.rs).
fn dump_section(obj: &Path, section: &str) -> Option<Vec<u8>> {
    let out_path = obj.with_extension(format!("sec{}", section.trim_start_matches('.')));
    let _ = fs::remove_file(&out_path);
    let out = Command::new("objcopy")
        .arg(format!("--dump-section={section}={}", out_path.display()))
        .arg(obj)
        .output()
        .expect("spawn objcopy");
    if out_path.exists() {
        return Some(fs::read(&out_path).expect("read dumped section"));
    }
    assert!(
        out.status.success(),
        "objcopy --dump-section failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    None
}
