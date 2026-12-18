//! W5-H: `sizeof(<string literal>)` folds to the byte count of the string's
//! array type (chars + terminating NUL, C11 6.3.2.3p7/6.5.3.4) inside
//! file-scope constant contexts (`c11-native/0.5`): `_Static_assert`,
//! array lengths, enum values, case labels, bit-field widths, static
//! initializers, attribute arguments, and the entry-less `--emit obj`
//! channel. Adjacent string literals concatenate before folding (C11
//! 6.4.5p4), so `sizeof("" PFX)` with `PFX "block."` is 7.
//! Kernel blockers (2026-12-18 read-only excerpts): `sizeof("" prefix) - 1
//! <= __MODULE_NAME_LEN` in the `module_param_cb` chain
//! (include/linux/moduleparam.h:300) and the `MODULE_LICENSE` /
//! `MODULE_DESCRIPTION` chain (include/linux/module.h:238).
//! Baseline failures (utiny @1c70deaf4bc81686, probes u1-u5 2026-12-18):
//! `sizeof("abc")` at file scope -> E-C11-SYNTAX "expected type name or
//! declared identifier after sizeof("; `sizeof(s)` for the file-scope
//! `static const char s[] = "abc";` -> E-C11-DECLARATION "unknown
//! identifier s in sizeof". Both real-TU probes (rapl.o, disk-events.o)
//! first break on the same message.
//! Strict TDD (R2): every positive case below failed on baseline.
//! Reference values pinned against `clang -std=gnu11 -O0` host runs
//! (2026-12-18, Ubuntu clang x86_64).
//!
//! TEST-C-SIZEOF-STRLIT-01 — u1/u2/u3 verbatim: `_Static_assert` shapes.
//! TEST-C-SIZEOF-STRLIT-02 — u4 verbatim: `sizeof(s)` over a file-scope
//!   array variable (must fold to 4, not a pointer size).
//! TEST-C-SIZEOF-STRLIT-03 — u5 verbatim: file-scope array length (run).
//! TEST-C-SIZEOF-STRLIT-04 — concatenation, empty literal, escapes.
//! TEST-C-SIZEOF-STRLIT-05 — every constant context: enum value, bit-field
//!   width, case label (run), member `aligned(...)`, static initializer,
//!   `_Static_assert`.
//! TEST-C-SIZEOF-STRLIT-06 — entry-less obj channel: `static const char
//!   buf[sizeof("hello")] = "hello";` data bytes identical to clang -O0.
//! TEST-C-SIZEOF-STRLIT-07 — negative: undercounting (no NUL) rejected
//!   like clang (static assert failure, rc=1).
//! TEST-C-SIZEOF-STRLIT-08 — negative: unknown identifier keeps the
//!   E-C11-DECLARATION contract.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

fn utiny_bin() -> &'static Path {
    static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe.parent().and_then(Path::parent).expect("profile dir");
        profile_dir.join("utiny")
    })
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-w5h-{tag}-{}", std::process::id()));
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

fn build(p: &TempProject, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#;
    p.write("project.json", manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn run_expect_stdout(p: &TempProject, src: &str, expected: &str) {
    let outcome = build(p, src).unwrap_or_else(|e| panic!("TU must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// TEST-C-SIZEOF-STRLIT-01: the three kernel-shaped `_Static_assert` probes
/// (verbatim) must build: direct literal, macro-concatenated prefix, and a
/// macro argument that is a string literal.
#[test]
fn static_assert_forms_fold() {
    let u1 = r#"_Static_assert(sizeof("abc") == 4, "u1");
int main(void) { return 0; }
"#;
    build(&TempProject::new("u1"), u1).unwrap_or_else(|e| panic!("u1 must build: {e}"));
    let u2 = r#"#define PFX "block."
_Static_assert(sizeof("" PFX) - 1 == 6, "u2");
int main(void) { return 0; }
"#;
    build(&TempProject::new("u2"), u2).unwrap_or_else(|e| panic!("u2 must build: {e}"));
    let u3 = r#"#define MOD(desc) _Static_assert(sizeof(desc) - 1 == 3, "u3")
MOD("abc");
int main(void) { return 0; }
"#;
    build(&TempProject::new("u3"), u3).unwrap_or_else(|e| panic!("u3 must build: {e}"));
}

/// TEST-C-SIZEOF-STRLIT-02: u4 verbatim — `sizeof(s)` over the file-scope
/// `static const char s[] = "abc";` folds to 4 (clang probe: `sizeof(s)`
/// is 4; folding it to a pointer size 8 fails this assert).
#[test]
fn file_scope_array_variable_folds() {
    let u4 = r#"static const char s[] = "abc";
_Static_assert(sizeof(s) == 4, "u4");
int main(void) { return 0; }
"#;
    build(&TempProject::new("u4"), u4).unwrap_or_else(|e| panic!("u4 must build: {e}"));
}

/// TEST-C-SIZEOF-STRLIT-03: u5 verbatim — the file-scope array length
/// folds to 4 ints, so `sizeof(a)` is 16 (clang -O0 host run).
#[test]
fn array_length_runs() {
    let p = TempProject::new("u5");
    let src = r#"#include <stdio.h>
int a[sizeof("abc")];
int main(void) { printf("%d\n", (int)sizeof(a)); return 0; }
"#;
    run_expect_stdout(&p, src, "16\n");
}

/// TEST-C-SIZEOF-STRLIT-04: adjacent literals concatenate (C11 6.4.5p4),
/// the empty literal still counts its NUL, escapes count as their encoded
/// bytes. clang -O0 host run: 3, 1, 4.
#[test]
fn concatenation_escapes_empty() {
    let p = TempProject::new("concat");
    let src = r#"#include <stdio.h>
int main(void) {
    printf("%d\n", (int)sizeof("a" "b"));
    printf("%d\n", (int)sizeof(""));
    printf("%d\n", (int)sizeof("a\n\t"));
    return 0;
}
"#;
    run_expect_stdout(&p, src, "3\n1\n4\n");
}

/// TEST-C-SIZEOF-STRLIT-05: every constant context folds like clang -O0
/// (host run 2026-12-18): enum value 3, bit-field width 2 (holds 3), case
/// labels 4 (pick(4)=42, pick(5)=43), member aligned(sizeof("a")) (=2) makes
/// the struct alignment 2, static initializer 2. `aligned(sizeof("ab"))`
/// (=3) is covered by TEST-C-SIZEOF-STRLIT-09: clang rejects it
/// ("requested alignment is not a power of 2", rc=1).
#[test]
fn constant_contexts_all_fold() {
    let p = TempProject::new("consts");
    let src = r#"#include <stdio.h>
_Static_assert(sizeof("hello") == 6, "sa");
enum { E = sizeof("ab") };
struct BF { unsigned b : sizeof("a"); };
struct SA { char c; char pad __attribute__((aligned(sizeof("a")))); };
static int si = sizeof("abc") - 2;
int pick(int v) { switch (v) { case sizeof("abc"): return 42; case 5: return 43; } return 44; }
int main(void) {
    printf("%d\n", E);
    struct BF x;
    x.b = 3;
    printf("%d\n", (int)x.b);
    printf("%d\n", pick(4));
    printf("%d\n", pick(5));
    printf("%d\n", (int)_Alignof(struct SA));
    printf("%d\n", si);
    return 0;
}
"#;
    run_expect_stdout(&p, src, "3\n3\n42\n43\n2\n2\n");
}

/// TEST-C-SIZEOF-STRLIT-06: entry-less obj channel — `static const char
/// buf[sizeof("hello")] = "hello";` compiles to an object whose `buf`
/// symbol matches clang -O0 byte for byte ("hello" + NUL, 6 bytes).
#[test]
fn obj_channel_data_bytes_match_clang() {
    let p = TempProject::new("obj");
    // The entry-less reference function keeps clang from dropping the
    // unreferenced static object (clang emits nothing for an unused static
    // const at -O0, probe 2026-12-18); only `buf` is compared.
    p.write(
        "tu.c",
        "static const char buf[sizeof(\"hello\")] = \"hello\";\nconst void *entryless_ref(void) { return buf; }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"#,
    );
    let out = Command::new(utiny_bin())
        .current_dir(&p.0)
        .args([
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
        ])
        .output()
        .expect("spawn utiny");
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
    let utiny_obj = p.0.join("utiny.o");
    let ref_obj = p.0.join("ref.o");
    let (la, sa, va) = symbol_row(&utiny_obj, "buf").expect("buf symbol in utiny.o");
    let (lb, sb, vb) = symbol_row(&ref_obj, "buf").expect("buf symbol in ref.o");
    assert_eq!(sa, sb, "buf size must match clang");
    assert_eq!(sa, 6, "buf must be 6 bytes (5 chars + NUL)");
    let sec_of = |letter: char| match letter {
        'D' | 'd' => ".data",
        'R' | 'r' => ".rodata",
        other => panic!("unexpected buf symbol class '{other}'"),
    };
    assert_eq!(sec_of(la), sec_of(lb), "buf section class must match clang");
    let sec = sec_of(la);
    let bytes_a = dump_section(&p.0, "utiny.o", sec).unwrap_or_else(|| panic!("{sec} bytes"));
    let bytes_b = dump_section(&p.0, "ref.o", sec).unwrap_or_else(|| panic!("{sec} bytes"));
    let slice_a = bytes_a[va as usize..va as usize + sa as usize].to_vec();
    let slice_b = bytes_b[vb as usize..vb as usize + sb as usize].to_vec();
    assert_eq!(slice_a, slice_b, "buf bytes must match clang byte for byte");
    assert_eq!(slice_a, b"hello\0", "buf must hold \"hello\" + NUL");
}

/// TEST-C-SIZEOF-STRLIT-07: undercounting (dropping the NUL) must fail the
/// static assertion like clang (rc=1 "static expression is not an integral
/// constant expression" / "failed"), never fold to a pass.
#[test]
fn undercount_without_nul_rejected() {
    let p = TempProject::new("neg-nul");
    let src = r#"_Static_assert(sizeof("abc") == 3, "nul dropped");
int main(void) { return 0; }
"#;
    assert!(
        build(&p, src).is_err(),
        "`sizeof(\"abc\") == 3` must fail like clang's static assert"
    );
}

/// TEST-C-SIZEOF-STRLIT-08: an undeclared identifier keeps the existing
/// E-C11-DECLARATION contract (clang: undeclared identifier, rc=1); the
/// string-literal support must not swallow it.
#[test]
fn unknown_identifier_still_rejected() {
    let p = TempProject::new("neg-ident");
    let src = r#"_Static_assert(sizeof(no_such_thing) == 1, "x");
int main(void) { return 0; }
"#;
    let err = build(&p, src).expect_err("undeclared operand must be rejected");
    assert!(
        err.contains("unknown identifier no_such_thing in sizeof"),
        "expected the unknown-identifier diagnostic, got: {err}"
    );
}

/// TEST-C-SIZEOF-STRLIT-10 (W5-H round 2): `extern int ext[];` keeps the
/// array type incomplete in the file-scope registry (C11 6.9.2), so
/// `sizeof(ext)` in a constant context is rejected like clang ("invalid
/// application of 'sizeof' to an incomplete type 'int[]'", rc=1, probe
/// 2026-12-18) instead of folding to the tentative length-1 placeholder
/// (4). The diagnostic must mention incompleteness — a static-assert value
/// failure would not distinguish a wrong fold from a real rejection.
#[test]
fn extern_incomplete_array_sizeof_rejected() {
    let p = TempProject::new("ext-inc");
    let src = r#"extern int ext[];
_Static_assert(sizeof(ext) == 4, "x");
int main(void) { return 0; }
"#;
    let err = build(&p, src).expect_err("sizeof over an extern-incomplete array must be rejected");
    assert!(
        err.contains("incomplete"),
        "expected an incomplete-type diagnostic (not a static-assert value failure), got: {err}"
    );
}

/// TEST-C-SIZEOF-STRLIT-11: the trailing complete definition merges per
/// C11 6.2.7, restoring the known length (clang: sizeof == 40).
#[test]
fn extern_array_then_definition_folds() {
    let p = TempProject::new("ext-def");
    let src = r#"extern int ext[];
int ext[10];
_Static_assert(sizeof(ext) == 40, "");
int main(void) { return 0; }
"#;
    build(&p, src).unwrap_or_else(|e| panic!("extern+definition TU must build: {e}"));
}

/// TEST-C-SIZEOF-STRLIT-12: complete extern pointer types keep folding
/// (clang: sizeof(char*) == 8).
#[test]
fn extern_pointer_sizeof_unchanged() {
    let p = TempProject::new("ext-ptr");
    let src = r#"extern char *p;
_Static_assert(sizeof(p) == 8, "");
int main(void) { return 0; }
"#;
    build(&p, src).unwrap_or_else(|e| panic!("extern pointer TU must build: {e}"));
}

/// TEST-C-SIZEOF-STRLIT-13: extern incomplete arrays stay usable through
/// array-to-pointer decay and subscripting (clang rc=0 on both shapes).
#[test]
fn extern_incomplete_array_decay_and_index() {
    let p = TempProject::new("ext-use");
    let src = r#"extern char buf[];
extern int arr[];
int f(int i) { return arr[i]; }
int main(void) { char *q = buf; return f(1); }
"#;
    build(&p, src).unwrap_or_else(|e| panic!("decay/subscript TU must build: {e}"));
}

/// TEST-C-SIZEOF-STRLIT-14 (W5-H2 round 2): `sizeof` over the incomplete
/// extern array inside a function body is rejected like clang (rc=1, same
/// incomplete-type error; decision 27) — the body sizeof path consults the
/// same unsized-extern name list as the file-scope constant context.
#[test]
fn body_sizeof_extern_incomplete_rejected() {
    let p = TempProject::new("ext-body");
    let src = r#"extern int arr[];
int g(void) { return sizeof(arr); }
int main(void) { return 0; }
"#;
    let err = build(&p, src)
        .expect_err("body sizeof(arr) over an incomplete extern array must be rejected");
    assert!(
        err.contains("incomplete"),
        "expected an incomplete-type diagnostic (not a value failure), got: {err}"
    );
}

/// TEST-C-SIZEOF-STRLIT-15: after the definition, the body sees the
/// completed length (clang host run: 40).
#[test]
fn body_sizeof_after_definition() {
    let p = TempProject::new("ext-body-def");
    let src = r#"#include <stdio.h>
extern int arr[];
int arr[10];
int h(void) { return (int)sizeof(arr); }
int main(void) { printf("%d\n", h()); return 0; }
"#;
    run_expect_stdout(&p, src, "40\n");
}

/// TEST-C-SIZEOF-STRLIT-16 (W5-H2): after the trailing definition merges
/// (C11 6.2.7), subscript access through the completed type still lowers
/// and runs (clang -O0 host run 2026-12-18: ext[1] is the second element).
#[test]
fn body_index_after_definition_runs() {
    let p = TempProject::new("ext-idx");
    let src = r#"#include <stdio.h>
extern int ext[];
int ext[10] = {1, 2, 3, 4, 5, 6, 7, 8, 9, 0};
int main(void) { printf("%d\n", ext[1]); return 0; }
"#;
    run_expect_stdout(&p, src, "2\n");
}

/// TEST-C-SIZEOF-STRLIT-17 (W5-H2): definition first, trailing extern
/// interface keeps the known length (C11 6.2.7; clang rc=0, sizeof == 40);
/// the unsized extern must not mark the completed name.
#[test]
fn definition_before_extern_keeps_length() {
    let p = TempProject::new("ext-order");
    let src = r#"int ext[10];
extern int ext[];
_Static_assert(sizeof(ext) == 40, "");
int main(void) { return 0; }
"#;
    build(&p, src).unwrap_or_else(|e| panic!("definition-first TU must build: {e}"));
}

/// TEST-C-SIZEOF-STRLIT-09: `aligned(sizeof("ab"))` (=3) is not a power of
/// two, so clang rejects it ("requested alignment is not a power of 2",
/// rc=1, probe 2026-12-18); utiny must keep rejecting it too (existing
/// power-of-two check), with the fold now possible at all.
#[test]
fn non_power_of_two_aligned_rejected() {
    let p = TempProject::new("neg-align");
    let src = r#"struct S { char c; char pad __attribute__((aligned(sizeof("ab")))); };
int main(void) { return 0; }
"#;
    let err = build(&p, src).expect_err("aligned(3) must be rejected like clang");
    assert!(
        err.contains("power-of-two"),
        "expected the power-of-two alignment diagnostic, got: {err}"
    );
}

/// `nm -S --defined-only` row for `sym` as `(type letter, size, value)`;
/// `value` is the section-relative address in a relocatable object.
fn symbol_row(obj: &Path, sym: &str) -> Option<(char, u64, u64)> {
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
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.last().copied() != Some(sym) || f.len() < 3 {
            continue;
        }
        let value = u64::from_str_radix(f[0], 16).unwrap_or(0);
        let mut letter = ' ';
        let mut size = 0u64;
        for tok in &f[1..f.len() - 1] {
            if tok.len() == 1 && tok.chars().all(|c| c.is_ascii_alphabetic()) {
                letter = tok.chars().next().expect("single char");
            } else if let Ok(s) = u64::from_str_radix(tok, 16) {
                size = s;
            }
        }
        return Some((letter, size, value));
    }
    None
}

/// `objcopy --dump-section` bytes, or `None` when the object has no such
/// section.
fn dump_section(dir: &Path, obj: &str, section: &str) -> Option<Vec<u8>> {
    let raw = dir.join(format!(
        "dump-{}-{}",
        obj.replace(".o", ""),
        section.replace('.', "_")
    ));
    let out = Command::new("objcopy")
        .current_dir(dir)
        .args([
            "--dump-section",
            &format!(
                "{section}={}",
                raw.file_name().expect("file name").to_string_lossy()
            ),
            obj,
        ])
        .output()
        .expect("spawn objcopy");
    if !out.status.success() {
        return None;
    }
    fs::read(&raw).ok()
}
