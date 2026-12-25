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
