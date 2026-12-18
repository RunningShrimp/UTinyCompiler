//! W5-M (2026-12-18): string literal escape decoding must be byte-exact with
//! `clang -std=gnu11 -O0` (Ubuntu clang 21.1.8, x86_64). Baseline r6
//! (03098e9) decoded `"\x41"` as `x41`, `"\0"` as `0`, `"\101"` as `101`,
//! and re-encoded raw non-ASCII source bytes as Latin-1 chars twice, so
//! "é" occupied 8 bytes. Both channels (VM and c11-emit `--emit obj`)
//! consume the same frontend payload, so the VM byte assertions below plus
//! one native object-data case pin the whole defect.
//! The VM stdio shim accepts at most one variadic printf argument per call
//! (see tests/c_gnu_case_range.rs), so each value prints on its own line.
//!
//! TEST-C-STRING-ESCAPE-01 — hex escapes: byte values + sizeof.
//! TEST-C-STRING-ESCAPE-02 — embedded NUL bytes are real.
//! TEST-C-STRING-ESCAPE-03 — octal escapes (1-3 digits, `\08`).
//! TEST-C-STRING-ESCAPE-04 — raw non-ASCII bytes preserved verbatim.
//! TEST-C-STRING-ESCAPE-05 — adjacent literal concatenation.
//! TEST-C-STRING-ESCAPE-06 — positions: file-scope array, static local,
//!   local array, pointer literals, string pointer array.
//! TEST-C-STRING-ESCAPE-07 — unknown escapes keep the character (`\q`,
//!   `\?`) and simple escapes stay correct (`\t`, `\\`).
//! TEST-C-STRING-ESCAPE-08 — `\xg`, `\x100`, `\400` rejected like clang.
//! TEST-C-STRING-ESCAPE-09 — char constants unchanged (regression pin).
//! TEST-C-STRING-ESCAPE-10 — native `--emit obj` channel data bytes.
//! TEST-C-STRING-ESCAPE-11 — GNU `\e` is ESC (0x1B).
//! TEST-C-STRING-ESCAPE-12 — `\uXXXX` / `\UXXXXXXXX` are hard-rejected (no decoder
//!   yet; a silent wrong value must not pass).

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
        let path = std::env::temp_dir().join(format!("utiny-w5m-{tag}-{}", std::process::id()));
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

fn expect_stdout(p: &TempProject, src: &str, expected: &str) {
    // The VM stdio shim takes at most one variadic printf argument per call
    // (one value per line); stdio.h comes from the stdlib virtual headers.
    let src = format!("#include <stdio.h>\n{src}");
    let outcome = build(p, &src).unwrap_or_else(|e| panic!("TU must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

fn expect_build_error(p: &TempProject, src: &str, needle: &str) {
    let err = build(p, src).expect_err("TU must be rejected");
    assert!(
        err.contains(needle),
        "diagnostic must mention {needle:?}, got: {err}"
    );
}

/// TEST-C-STRING-ESCAPE-01: `\xHH` decodes to the exact byte and sizeof
/// counts one byte per escape (clang: 65, 255, sizeof 3 / 3).
#[test]
fn hex_escape_bytes_and_sizeof() {
    let p = TempProject::new("hex");
    expect_stdout(
        &p,
        r#"_Static_assert(sizeof("\x41z") == 3, "hex literal sizeof");
int main(void) {
    const unsigned char s[] = "\x41\xff";
    printf("%d\n", s[0]);
    printf("%d\n", s[1]);
    printf("%d\n", (int)sizeof(s));
    return 0;
}
"#,
        "65\n255\n3\n",
    );
}

/// TEST-C-STRING-ESCAPE-02: `\0` embeds a real NUL byte (clang: sizeof 4,
/// s[1] == 0, s[2] == 'b', strlen semantics truncate at 1).
#[test]
fn embedded_nul_is_real() {
    let p = TempProject::new("nul");
    expect_stdout(
        &p,
        r#"int main(void) {
    const char s[] = "a\0b";
    printf("%d\n", (int)sizeof(s));
    printf("%d\n", s[1]);
    printf("%d\n", s[2]);
    printf("%d\n", s[1] + 1);
    return 0;
}
"#,
        "4\n0\n98\n1\n",
    );
}

/// TEST-C-STRING-ESCAPE-03: octal escapes read 1-3 digits (clang: 66, 4,
/// 1, 0, '8').
#[test]
fn octal_escapes_one_to_three_digits() {
    let p = TempProject::new("oct");
    expect_stdout(
        &p,
        r#"_Static_assert(sizeof("\101\102z") == 4, "octal sizeof");
int main(void) {
    const char s[] = "\101\102z";
    const unsigned char t[] = "\1";
    const char u[] = "\08";
    printf("%d\n", (int)sizeof(s));
    printf("%d\n", s[1]);
    printf("%d\n", s[0]);
    printf("%d\n", t[0]);
    printf("%d\n", u[0]);
    printf("%d\n", u[1]);
    return 0;
}
"#,
        "4\n66\n65\n1\n0\n56\n",
    );
}

/// TEST-C-STRING-ESCAPE-04: raw non-ASCII source bytes stay verbatim UTF-8
/// (clang: "éx" is c3 a9 78 00, sizeof 4, s[0] == 195).
#[test]
fn raw_non_ascii_bytes_preserved() {
    let p = TempProject::new("utf8");
    expect_stdout(
        &p,
        r#"_Static_assert(sizeof("é") == 3, "raw non-ascii sizeof");
int main(void) {
    const char s[] = "éx";
    printf("%d\n", (int)sizeof(s));
    printf("%d\n", (unsigned char)s[0]);
    printf("%d\n", (unsigned char)s[1]);
    printf("%d\n", (unsigned char)s[2]);
    return 0;
}
"#,
        "4\n195\n169\n120\n",
    );
}

/// TEST-C-STRING-ESCAPE-05: adjacent literals concatenate the decoded bytes
/// (clang: "a" "\x41" "b" is 61 41 62 00, sizeof 4). Pinned through the
/// expression channel (parse_postfix merges, parse_const_u64_fn folds);
/// adjacent literals inside an initializer array are a pre-existing separate
/// gap (length derivation takes the first literal only), recorded in
/// AC-STD-NATIVE-19.
#[test]
fn adjacent_concatenation_uses_decoded_bytes() {
    let p = TempProject::new("concat");
    expect_stdout(
        &p,
        r#"int main(void) {
    _Static_assert(sizeof("a" "\x41" "b") == 4, "concat sizeof");
    const char *p = 0;
    p = "a" "\x41" "b";
    printf("%d\n", p[0]);
    printf("%d\n", p[1]);
    printf("%d\n", p[2]);
    printf("%d\n", (int)sizeof("a" "\x41" "b"));
    return 0;
}
"#,
        "97\n65\n98\n4\n",
    );
}

/// TEST-C-STRING-ESCAPE-06: every literal position carries the same bytes:
/// file-scope array, static local array, local array, pointer literals and a
/// string pointer array (clang values, 2026-12-18).
#[test]
fn literal_positions_all_byte_exact() {
    let p = TempProject::new("positions");
    expect_stdout(
        &p,
        r#"static const char g[] = "\x41\xff";
static const char *names[] = { "\x41", "b\0c", "\101" };
static const char *gp = "\xff\xfe";
int main(void) {
    static const char sl[] = "\376\377";
    const char la[] = "a\0bc";
    const char *p = "éQ";
    printf("%d\n", g[0]);
    printf("%d\n", (unsigned char)g[1]);
    printf("%d\n", (int)sizeof(g));
    printf("%d\n", names[0][0]);
    printf("%d\n", names[1][1]);
    printf("%d\n", names[2][0]);
    printf("%d\n", (unsigned char)sl[0]);
    printf("%d\n", (unsigned char)sl[1]);
    printf("%d\n", (unsigned char)p[0]);
    printf("%d\n", (int)sizeof(sl));
    printf("%d\n", (int)sizeof(la));
    printf("%d\n", (unsigned char)gp[1]);
    return 0;
}
"#,
        "65\n255\n3\n65\n0\n65\n254\n255\n195\n3\n5\n254\n",
    );
}

/// TEST-C-STRING-ESCAPE-07: unknown escapes keep the escaped character
/// (clang keeps 'q'/'?' and only warns) and the simple escapes stay correct.
#[test]
fn unknown_escape_keeps_character() {
    let p = TempProject::new("unknown");
    expect_stdout(
        &p,
        r#"int main(void) {
    const char q[] = "a\qb";
    const char w[] = "\?/";
    const char e[] = "a\tb\\";
    printf("%d\n", q[1]);
    printf("%d\n", (int)sizeof(q));
    printf("%d\n", w[0]);
    printf("%d\n", w[1]);
    printf("%d\n", e[0]);
    printf("%d\n", e[1]);
    printf("%d\n", e[2]);
    printf("%d\n", e[3]);
    return 0;
}
"#,
        "113\n4\n63\n47\n97\n9\n98\n92\n",
    );
}

/// TEST-C-STRING-ESCAPE-08: `\x` with no hex digit, `\x100` and `\400`
/// (values out of byte range) are compile errors like clang (2026-12-18:
/// "\x used with no following hex digits", "hex escape sequence out of
/// range", "octal escape sequence out of range", all rc=1).
#[test]
fn bad_escapes_rejected_like_clang() {
    let p = TempProject::new("badx");
    expect_build_error(
        &p,
        r#"int main(void){const char s[] = "\xg"; return s[0];}"#,
        "E-C11-SYNTAX",
    );
    let p2 = TempProject::new("hexover");
    expect_build_error(
        &p2,
        r#"int main(void){const char s[] = "\x100"; return s[0];}"#,
        "E-C11-SYNTAX",
    );
    let p3 = TempProject::new("octover");
    expect_build_error(
        &p3,
        r#"int main(void){const char s[] = "\400"; return s[0];}"#,
        "E-C11-SYNTAX",
    );
}

/// TEST-C-STRING-ESCAPE-09: char literal decoding is already correct on the
/// baseline — pinned here so the string fix cannot regress it.
#[test]
fn char_constants_unchanged() {
    let p = TempProject::new("charlit");
    expect_stdout(
        &p,
        r#"_Static_assert('\0' == 0, "nul char");
_Static_assert('\x41' == 65, "hex char");
_Static_assert('\101' == 65, "octal char");
int main(void) {
    printf("%d\n", '\377');
    printf("%d\n", '\n');
    return 0;
}
"#,
        "255\n10\n",
    );
}

/// TEST-C-STRING-ESCAPE-11: GNU `\e` is ESC (clang -std=gnu11 accepts
/// silently; `sizeof("\e")` == 2 and byte 27 measured 2026-12-18).
#[test]
fn gnu_escape_is_esc() {
    let p = TempProject::new("gnu-esc");
    expect_stdout(
        &p,
        r#"_Static_assert(sizeof("\e") == 2, "gnu esc sizeof");
int main(void) {
    const char s[] = "a\eb";
    printf("%d\n", (unsigned char)s[1]);
    return 0;
}
"#,
        "27\n",
    );
}

/// TEST-C-STRING-ESCAPE-12: `\uXXXX` / `\UXXXXXXXX` are hard-rejected instead of
/// silently decoding to the letters (clang decodes them to UTF-8 bytes; there is
/// no decoder here yet, so a wrong value must not pass).
#[test]
fn universal_character_names_rejected() {
    let p = TempProject::new("ucn");
    expect_build_error(
        &p,
        r#"static const char s[] = "a\u00e9b";
int main(void) { return 0; }
"#,
        "universal character names",
    );
    expect_build_error(
        &p,
        r#"static const char s[] = "a\U000000e9b";
int main(void) { return 0; }
"#,
        "universal character names",
    );
}

/// TEST-C-STRING-ESCAPE-10: the native `--emit obj` channel stores the same
/// bytes in the object's data sections (clang reference values; the entry-
/// less manifest keeps the symbols named).
#[test]
fn native_obj_string_data_bytes() {
    fn data_symbol_bytes(obj: &Path, name: &str) -> Vec<u8> {
        let out = Command::new("nm")
            .args(["-S", "--defined-only"])
            .arg(obj)
            .output()
            .expect("run nm");
        assert!(out.status.success(), "nm must succeed on {obj:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        let mut found = None;
        for line in text.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() == 4
                && parts[3] == name
                && matches!(parts[2].chars().next(), Some('R' | 'r' | 'D' | 'd'))
            {
                let value = u64::from_str_radix(parts[0], 16).expect("nm value hex");
                let size = u64::from_str_radix(parts[1], 16).expect("nm size hex");
                found = Some((value, size));
            }
        }
        let (value, size) =
            found.unwrap_or_else(|| panic!("symbol {name} must be defined in {obj:?}"));
        for section in [".rodata", ".data"] {
            let dump = obj.with_extension(format!("sec{}", section.trim_start_matches('.')));
            let _ = fs::remove_file(&dump);
            let ok = Command::new("objcopy")
                .args(["--dump-section", &format!("{section}={}", dump.display())])
                .arg(obj)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if !ok || !dump.exists() {
                continue;
            }
            let bytes = fs::read(&dump).expect("section bytes");
            let start = value as usize;
            let end = start + size as usize;
            if end <= bytes.len() {
                return bytes[start..end].to_vec();
            }
        }
        panic!("symbol {name} bytes not found in a data section of {obj:?}");
    }

    let dir = std::env::temp_dir().join(format!("utiny-w5m-obj-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create obj temp dir");
    fs::write(
        dir.join("tu.c"),
        "static const char t[] = \"\\x41\\xffQ\";\nstatic const char u[] = \"éx\";\n",
    )
    .expect("write tu.c");
    fs::write(
        dir.join("project.json"),
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#,
    )
    .expect("write manifest");

    let out = Command::new(utiny_bin())
        .current_dir(&dir)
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
    assert_eq!(
        data_symbol_bytes(&dir.join("utiny.o"), "t"),
        vec![0x41, 0xff, 0x51, 0x00],
        "\"\\x41\\xffQ\" must store A, 0xff, Q, NUL"
    );
    assert_eq!(
        data_symbol_bytes(&dir.join("utiny.o"), "u"),
        vec![0xc3, 0xa9, 0x78, 0x00],
        "\"éx\" must store the raw UTF-8 bytes of é then x then NUL"
    );
}
