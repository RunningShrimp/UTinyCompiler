//! r19-c1a (wall B2 in the r18 L2 analysis): `c11-emit` must emit asm
//! templates as valid C string literals and keep symbolic operand names.
//!
//! B2a: `c_quote` only escaped `\\` and `\"`, so a multi-line template (the
//! kernel's ALTINSTR replacement strings carry real LF/TAB and `#` comment
//! lines) produced a raw newline inside a C string literal; clang then saw
//! `expected string literal in 'asm'` and treated the next line starting with
//! `#` as a preprocessor directive. B2b: `emit_asm` ignored `op.name`, so a
//! template using `%[name]` failed with `unknown symbolic operand name`.
//! Templates are now escaped byte for byte (3-digit octal for other control
//! bytes) and operand names are printed as `[name]` before the constraint.
//! A template that names a non-existent operand is still passed through and
//! rejected by clang (`E-NATIVE-TOOLCHAIN-FAILED`), never silently rewritten.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const TRIPLE: &str = "x86_64-unknown-linux-gnu";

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

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, src: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "utiny-c-asm-template-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp project dir");
        let p = TempProject(dir);
        p.write("tu.c", src);
        p.write(
            "project.json",
            r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"#,
        );
        p
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.0.join(name), content).expect("write file");
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn run_build(p: &TempProject, extra: &[&str], out: &str) -> Output {
    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--cache-dir",
        "cache",
        "--target",
        "native",
        "--target-triple",
        TRIPLE,
        "--backend",
        "c11-emit",
    ];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--out", out]);
    Command::new(utiny_bin())
        .current_dir(p.path())
        .args(&args)
        .output()
        .expect("spawn utiny build")
}

fn run_clang(cwd: &Path, args: &[&str]) -> Output {
    Command::new("clang")
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn clang")
}

fn nm_has_symbol(obj: &Path, name: &str) -> bool {
    let out = Command::new("nm")
        .args(["--defined-only"])
        .arg(obj)
        .output()
        .expect("spawn nm");
    assert!(
        out.status.success(),
        "nm failed on {}: {}",
        obj.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|line| line.split_whitespace().last() == Some(name))
}

/// A multi-line template with a `#` comment line is emitted as one escaped C
/// string literal (no raw newline), the emitted C compiles, and the entry-less
/// object lane produces an object carrying the function symbol.
#[test]
fn multi_line_template_is_escaped_and_compiles() {
    let p = TempProject::new(
        "multiline",
        "unsigned long red_nl(unsigned long x)\n\
         {\n\
             unsigned long r = x;\n\
             __asm__ __volatile__(\"mov %1, %0\\n\\t# alt text\\n\\tnop\" : \"=r\"(r) : \"r\"(x) : \"memory\");\n\
             return r;\n\
         }\n",
    );
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11 emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert!(
        text.contains(r#""mov %1, %0\n\t# alt text\n\tnop""#),
        "template must be one escaped C string literal:\n{text}"
    );
    assert!(
        !text.contains("\"mov %1, %0\n"),
        "template must not contain a raw newline:\n{text}"
    );
    let cc = run_clang(
        p.path(),
        &["-std=gnu11", "-O0", "-c", "gen.c", "-o", "gen.o"],
    );
    assert!(
        cc.status.success(),
        "emitted C with a multi-line asm template must compile: {}",
        combined(&cc)
    );
    let obj = run_build(
        &p,
        &["--emit", "obj", "--safety-checks", "off", "--cc-arg", "-O0"],
        "tu.o",
    );
    assert!(
        obj.status.success(),
        "multi-line asm template must build an object: {}",
        combined(&obj)
    );
    assert!(
        nm_has_symbol(&p.path().join("tu.o"), "red_nl"),
        "object must define the red_nl symbol"
    );
}

/// Symbolic operand names are emitted as `[name]` before the constraint so
/// the template's `%[nr]`/`%[var]` references resolve downstream. The `Ir`
/// input is a 64-bit constant so clang's register choice matches `btsq`.
#[test]
fn symbolic_operand_names_are_emitted() {
    let p = TempProject::new(
        "names",
        "unsigned long red_sym(unsigned long x)\n\
         {\n\
             unsigned long v = x;\n\
             __asm__ __volatile__(\"btsq %[nr], %[var]\" : [var] \"+m\"(v) : [nr] \"Ir\"(3UL) : \"memory\");\n\
             return v;\n\
         }\n",
    );
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11 emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert!(
        text.contains("[var] \"+m\"(*"),
        "output operand must carry its `[var]` name before the constraint:\n{text}"
    );
    assert!(
        text.contains("[nr] \"Ir\"(v"),
        "input operand must carry its `[nr]` name before the constraint:\n{text}"
    );
    assert!(
        text.contains("btsq %[nr], %[var]"),
        "template operand references must stay verbatim:\n{text}"
    );
    let obj = run_build(
        &p,
        &["--emit", "obj", "--safety-checks", "off", "--cc-arg", "-O0"],
        "tu.o",
    );
    assert!(
        obj.status.success(),
        "symbolic operand names must build an object: {}",
        combined(&obj)
    );
    assert!(
        nm_has_symbol(&p.path().join("tu.o"), "red_sym"),
        "object must define the red_sym symbol"
    );
}

/// A template naming an operand that does not exist is not rewritten: the
/// object lane still fails in the downstream toolchain.
#[test]
fn unknown_symbolic_operand_still_fails_through_toolchain() {
    let p = TempProject::new(
        "bogus",
        "void red_bad_asm(void)\n\
         {\n\
             __asm__ __volatile__(\"nop %[bogus]\");\n\
         }\n",
    );
    let text_out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        text_out.status.success(),
        "c11 text emission accepts the opaque asm: {}",
        combined(&text_out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert!(
        text.contains("nop %[bogus]"),
        "template must not be rewritten:\n{text}"
    );
    let obj = run_build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--error-format",
            "short",
        ],
        "tu.o",
    );
    let msg = combined(&obj);
    assert!(
        !obj.status.success(),
        "unknown %[bogus] must still be rejected, got success: {msg}"
    );
    assert!(
        msg.contains("E-NATIVE-TOOLCHAIN-FAILED"),
        "expected E-NATIVE-TOOLCHAIN-FAILED, got: {msg}"
    );
    assert!(
        !p.path().join("tu.o").exists(),
        "a failed build must not publish an object"
    );
}

/// `%%` and `%0`/`%1` in the template pass through untouched and the escaped
/// literal still compiles.
#[test]
fn percent_escapes_and_positional_refs_pass_through() {
    let p = TempProject::new(
        "percent",
        "unsigned long red_pct(unsigned long x)\n\
         {\n\
             unsigned long r = x;\n\
             __asm__ __volatile__(\"mov %1, %0\\n\\t# 100%% literal\\n\\t\" : \"=r\"(r) : \"r\"(x));\n\
             return r;\n\
         }\n",
    );
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11 emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert!(
        text.contains(r#""mov %1, %0\n\t# 100%% literal\n\t""#),
        "`%%` and positional `%N` must be escaped/preserved verbatim:\n{text}"
    );
    let cc = run_clang(
        p.path(),
        &["-std=gnu11", "-O0", "-c", "gen.c", "-o", "gen.o"],
    );
    assert!(
        cc.status.success(),
        "emitted C with `%%`/`%N` template must compile: {}",
        combined(&cc)
    );
}

/// Other control bytes in a template become three-digit octal escapes (never
/// raw bytes and never `\x`, which would swallow following hex digits).
#[test]
fn control_bytes_escape_to_three_digit_octal() {
    let p = TempProject::new(
        "control",
        "unsigned long red_ctl(unsigned long x)\n\
         {\n\
             unsigned long r = x;\n\
             __asm__ __volatile__(\"mov %1, %0\\n\\t# ctl \\001\\177\\n\\tnop\" : \"=r\"(r) : \"r\"(x));\n\
             return r;\n\
         }\n",
    );
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11 emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert!(
        text.contains(r#""mov %1, %0\n\t# ctl \001\177\n\tnop""#),
        "control bytes must be literal three-digit octal escapes:\n{text}"
    );
    assert!(
        !text.contains('\u{1}') && !text.contains('\u{7f}'),
        "raw control bytes must not survive into the C text:\n{text}"
    );
    let cc = run_clang(
        p.path(),
        &["-std=gnu11", "-O0", "-c", "gen.c", "-o", "gen.o"],
    );
    assert!(
        cc.status.success(),
        "emitted C with escaped control bytes must compile: {}",
        combined(&cc)
    );
}

// ============================================================================
// r19-c1d: `?` escaping under `-std=c11`, literal round-trip, and audit
// probes for user-controlled text in generated C. Test IDs C1D-01..25.
// ============================================================================

/// Escapes raw bytes into a C string literal for the utiny source. `?` stays
/// raw because the utiny frontend does not perform C trigraph translation.
fn c_source_literal(bytes: &[u8]) -> String {
    let mut out = String::from("\"");
    for &byte in bytes {
        match byte {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(byte as char),
            other => out.push_str(&format!("\\{other:03o}")),
        }
    }
    out.push('"');
    out
}

/// C11 translation phase 1: replaces every trigraph in a generated string
/// literal body, modelling `clang -std=c11` (the fixed downstream flag).
fn trigraph_phase(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'?' && i + 2 < raw.len() && raw[i + 1] == b'?' {
            let replaced = match raw[i + 2] {
                b'=' => Some(b'#'),
                b'/' => Some(b'\\'),
                b'\'' => Some(b'^'),
                b'(' => Some(b'['),
                b')' => Some(b']'),
                b'!' => Some(b'|'),
                b'<' => Some(b'{'),
                b'>' => Some(b'}'),
                b'-' => Some(b'~'),
                _ => None,
            };
            if let Some(byte) = replaced {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

/// Decodes C escape sequences in a literal body to raw bytes.
fn decode_c_escapes(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] != b'\\' {
            out.push(raw[i]);
            i += 1;
            continue;
        }
        i += 1;
        assert!(i < raw.len(), "dangling backslash in generated C literal");
        match raw[i] {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0c),
            b'v' => out.push(0x0b),
            b'\\' => out.push(b'\\'),
            b'"' => out.push(b'"'),
            b'\'' => out.push(b'\''),
            b'?' => out.push(b'?'),
            b'0'..=b'7' => {
                let mut value = 0u32;
                let mut digits = 0usize;
                while digits < 3 && i < raw.len() && (b'0'..=b'7').contains(&raw[i]) {
                    value = value * 8 + u32::from(raw[i] - b'0');
                    i += 1;
                    digits += 1;
                }
                out.push((value & 0xff) as u8);
                continue;
            }
            b'x' => {
                i += 1;
                let mut value = 0u32;
                while i < raw.len() && raw[i].is_ascii_hexdigit() {
                    value = value * 16
                        + u32::from_str_radix(&(raw[i] as char).to_string(), 16)
                            .expect("hex digit");
                    i += 1;
                }
                out.push((value & 0xff) as u8);
                continue;
            }
            other => panic!("unsupported C escape \\{}", other as char),
        }
        i += 1;
    }
    out
}

/// Every C string literal after the first `__asm__`, decoded through the C11
/// trigraph phase and escape rules.
fn asm_literals_after(text: &str) -> Vec<Vec<u8>> {
    let start = text
        .find("__asm__")
        .expect("generated C must contain __asm__");
    let bytes = text.as_bytes();
    let mut i = start + "__asm__".len();
    let mut literals = Vec::new();
    while i < bytes.len() {
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        i += 1;
        let raw_start = i;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                break;
            }
            i += 1;
        }
        assert!(
            i < bytes.len(),
            "unterminated string literal in generated C"
        );
        let raw = trigraph_phase(&bytes[raw_start..i]);
        literals.push(decode_c_escapes(&raw));
        i += 1;
    }
    literals
}

fn long_template_bytes() -> Vec<u8> {
    let unit = b"movb $1, %0\n\t# alt \"quoted\" \\ ??= ??/ ??! %= %% %[name]\n\t";
    let mut bytes = Vec::new();
    while bytes.len() < 13_000 {
        bytes.extend_from_slice(unit);
    }
    bytes
}

/// C1D-01: the first string literal after `__asm__` decodes to the source
/// template byte for byte under C11 trigraph + escape rules.
#[test]
fn asm_template_literals_round_trip_under_c11_trigraph_phase() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("quotes-backslashes", b"movb $1, %0 # \"q\" \\ end".to_vec()),
        (
            "percent-forms",
            b"mov %1, %0\n\t# 100%% literal %= %[name]".to_vec(),
        ),
        (
            "multi-line-comment",
            b"movb $1, %0\n\t# alt text\n\tmovb $2, %0".to_vec(),
        ),
        (
            "control-bytes",
            vec![0x01, 0x07, 0x08, 0x0b, 0x0c, 0x1b, 0x7f, b'A'],
        ),
        ("utf8", "café € 日本語".as_bytes().to_vec()),
        ("trigraph-equals", b"a??=b".to_vec()),
        ("trigraph-slash", b"splice ??/\n\tnext".to_vec()),
        ("trigraph-pipe", b"t??!u".to_vec()),
        ("trailing-backslash", b"tail\\".to_vec()),
        ("trailing-newline", b"line\n".to_vec()),
        ("empty", Vec::new()),
        ("long-13kb", long_template_bytes()),
    ];
    for (tag, template) in cases {
        let src = format!(
            "void f(void)\n{{\n    __asm__ __volatile__({});\n}}\n",
            c_source_literal(&template)
        );
        let p = TempProject::new(&format!("lit-{tag}"), &src);
        let out = run_build(&p, &["--emit", "c11"], "gen.c");
        assert!(
            out.status.success(),
            "{tag}: c11 emit must succeed: {}",
            combined(&out)
        );
        let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
        let literals = asm_literals_after(&text);
        assert_eq!(
            literals.first().expect("asm template literal"),
            &template,
            "{tag}: decoded template must equal the source template byte for byte\n{text}"
        );
    }
}

/// C1D-02: constraint and clobber strings containing `?`, `"` and `\` decode
/// to their exact bytes too (they pass through the same C quoting).
#[test]
fn constraint_and_clobber_literals_round_trip_under_c11_trigraph_phase() {
    let constraint = b"=r?\"\\??=";
    let clobber = b"mem?\"\\??/";
    let src = format!(
        "void f(void)\n{{\n    unsigned int x = 0;\n    __asm__ __volatile__(\"nop\" : {}(x) : : {});\n}}\n",
        c_source_literal(constraint),
        c_source_literal(clobber)
    );
    let p = TempProject::new("lit-operands", &src);
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "c11 emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    let literals = asm_literals_after(&text);
    // r19-c1e: the operand is an unbound `=` output, so `emit_asm` prefixes
    // early-clobber `&` (the emitted output is a `*(T *)vN` dereference); the
    // `?`, `"` and `\` bytes must still round-trip exactly.
    assert_eq!(
        literals,
        vec![b"nop".to_vec(), b"=&r?\"\\??=".to_vec(), clobber.to_vec()],
        "template/constraint/clobber literals must decode exactly:\n{text}"
    );
}

fn run_utiny_native_exe(p: &TempProject, out: &str) -> Output {
    let build = Command::new(utiny_bin())
        .current_dir(p.path())
        .args([
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache",
            "--target",
            "native",
            "--target-triple",
            TRIPLE,
            "--backend",
            "c11-emit",
            "--emit",
            "exe",
            "--cc-arg",
            "-O0",
            "--safety-checks",
            "off",
            "--error-format",
            "short",
            "--out",
            out,
        ])
        .output()
        .expect("spawn utiny");
    assert!(
        build.status.success(),
        "native exe build must succeed: {}",
        combined(&build)
    );
    Command::new(p.path().join(out))
        .current_dir(p.path())
        .output()
        .expect("run built exe")
}

/// C1D-03: the validator's trigraph runtime probe (`??/` template byte
/// sequence) runs as clang -std=c11/gnu11 do (output `2 2`).
#[test]
fn trigraph_template_runtime_matches_clang() {
    let src = r#"#include <stdio.h>
int main(void) {
    unsigned char x = 0;
    __asm__ __volatile__("movb $1, %0\n\t# splice \?\?/\n\tmovb $2, %0" : "+m"(x));
    printf("%u %u\n", (unsigned)x, (unsigned)x);
    return 0;
}
"#;
    let p = TempProject::new("trigraph-run", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":true}"#,
    );
    p.write("ref.c", src);
    let cc = run_clang(p.path(), &["-std=gnu11", "-O0", "ref.c", "-o", "ref.bin"]);
    assert!(
        cc.status.success(),
        "clang reference must compile: {}",
        combined(&cc)
    );
    let reference = Command::new(p.path().join("ref.bin"))
        .current_dir(p.path())
        .output()
        .expect("run ref");
    assert_eq!(reference.stdout, b"2 2\n");
    let run = run_utiny_native_exe(&p, "prog");
    assert!(
        run.status.success(),
        "utiny-built program must exit 0: {}",
        combined(&run)
    );
    assert_eq!(
        run.stdout,
        reference.stdout,
        "trigraph template output must match clang: {}",
        combined(&run)
    );
}

/// C1D-04: a multi-line template where every instruction affects the output
/// runs identically to clang.
#[test]
fn multi_line_every_instruction_affects_output() {
    let src = r#"#include <stdio.h>
int main(void) {
    unsigned char x = 1;
    __asm__ __volatile__(
        "addb $2, %0\n\t"
        "shlb $1, %0\n\t"
        "incb %0\n\t"
        "xorb $0x10, %0\n\t"
        "addb $1, %0"
        : "+m"(x));
    printf("%u\n", (unsigned)x);
    return 0;
}
"#;
    let p = TempProject::new("multiline-run", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":true}"#,
    );
    p.write("ref.c", src);
    let cc = run_clang(p.path(), &["-std=gnu11", "-O0", "ref.c", "-o", "ref.bin"]);
    assert!(
        cc.status.success(),
        "clang reference must compile: {}",
        combined(&cc)
    );
    let reference = Command::new(p.path().join("ref.bin"))
        .current_dir(p.path())
        .output()
        .expect("run ref");
    assert_eq!(reference.stdout, b"24\n");
    let run = run_utiny_native_exe(&p, "prog");
    assert!(
        run.status.success(),
        "utiny-built program must exit 0: {}",
        combined(&run)
    );
    assert_eq!(run.stdout, reference.stdout);
}

/// C1D-05: a `#line` anchor whose source filename contains `"` and `??!`
/// must stay a legal C11 string literal (quotes escaped, no trigraph).
#[test]
fn line_anchor_filename_is_escaped_for_c11() {
    let p = TempProject::new("line-anchor", "int placeholder(void) { return 0; }\n");
    let _ = fs::remove_file(p.path().join("tu.c"));
    let file = "we\"ird??!x.c";
    p.write(
        file,
        "void f(void)\n{\n    unsigned char a[4] = {1, 2, 3, 4};\n    unsigned int out = 0;\n    __asm__ __volatile__(\"movzbl %1, %0\" : \"=r\"(out) : \"m\"(a));\n    (void)out;\n}\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["we\"ird??!x.c"],"stdlib":false}"#,
    );
    let out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "c11 emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert!(
        text.contains("\"we\\\"ird\\?\\?!x.c\""),
        "#line filename must escape quote and `?` for -std=c11:\n{text}"
    );
    let cc = run_clang(p.path(), &["-std=c11", "-Werror", "-fsyntax-only", "gen.c"]);
    let msg = combined(&cc);
    assert!(
        cc.status.success(),
        "generated C with escaped #line filename must compile cleanly: {msg}"
    );
    assert!(
        !msg.contains("trigraph") && !msg.contains("extra tokens"),
        "escaped #line filename must not warn about trigraph/extra tokens: {msg}"
    );
}

/// C1D-06: audit probe - user string literals must survive under the fixed
/// downstream `-std=c11` flag (the C frontend emits byte data, not raw text).
#[test]
fn user_string_literals_are_trigraph_safe_under_c11() {
    let src = r#"#include <stdio.h>
static const char g[] = "g??=h";
int main(void) {
    char s[] = "a??=b";
    char t[] = "q\"\\\n";
    puts(g);
    puts(s);
    puts(t);
    return 0;
}
"#;
    let p = TempProject::new("str-audit", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":true}"#,
    );
    p.write("ref.c", src);
    let cc = run_clang(p.path(), &["-std=gnu11", "-O0", "ref.c", "-o", "ref.bin"]);
    assert!(
        cc.status.success(),
        "clang reference must compile: {}",
        combined(&cc)
    );
    let reference = Command::new(p.path().join("ref.bin"))
        .current_dir(p.path())
        .output()
        .expect("run ref");
    assert!(
        reference.status.success(),
        "clang reference must run: {}",
        combined(&reference)
    );
    let c11 = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        c11.status.success(),
        "c11 emit must succeed: {}",
        combined(&c11)
    );
    let cc = run_clang(p.path(), &["-std=c11", "-O0", "gen.c", "-o", "gen.bin"]);
    assert!(
        cc.status.success(),
        "generated C must compile under -std=c11: {}",
        combined(&cc)
    );
    let run = Command::new(p.path().join("gen.bin"))
        .current_dir(p.path())
        .output()
        .expect("run gen");
    assert!(
        run.status.success(),
        "generated program must exit 0: {}",
        combined(&run)
    );
    assert_eq!(
        run.stdout, reference.stdout,
        "string literal bytes must survive -std=c11 unchanged"
    );
}
