//! r19-c3: the kernel lane (`stdlib=false`) entry-less emission must produce
//! self-contained freestanding C: only clang's freestanding headers, explicit
//! prototypes for every external callee, a libc-free trap, no heap/dynamic
//! alloca shims and `-ffreestanding` on the downstream compile command.
//! Hosted (`stdlib=true`) text and the `--emit exe` lane stay byte-identical.
//! Test IDs: C3-01..C3-14.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const TRIPLE: &str = "x86_64-unknown-linux-gnu";

const FREESTANDING_MANIFEST: &str = r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"include_dirs":[],"defines":{},"forced_includes":[],"stdlib":false}"#;
const HOSTED_MANIFEST: &str = r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"include_dirs":[],"defines":{},"forced_includes":[],"stdlib":true}"#;

const HOSTED_INCLUDES: [&str; 8] = [
    "#include <stdbool.h>",
    "#include <stddef.h>",
    "#include <stdint.h>",
    "#include <stdio.h>",
    "#include <stdlib.h>",
    "#include <string.h>",
    "#include <math.h>",
    "#include <limits.h>",
];
const FREESTANDING_INCLUDES: [&str; 4] = [
    "#include <stdbool.h>",
    "#include <stddef.h>",
    "#include <stdint.h>",
    "#include <limits.h>",
];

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
    fn new(tag: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("utiny-c3-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp project dir");
        TempProject(dir)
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

fn run_utiny_build(p: &TempProject, extra: &[&str], out: &str) -> Output {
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

fn build(p: &TempProject, manifest: &str, src: &str, extra: &[&str], out: &str) -> Output {
    p.write("tu.c", src);
    p.write("project.json", manifest);
    run_utiny_build(p, extra, out)
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn includes_of(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| l.trim_start().starts_with("#include"))
        .collect()
}

fn has_word(text: &str, word: &str) -> bool {
    let is_id = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(word).any(|(i, m)| {
        let before = text[..i].chars().next_back().is_none_or(|c| !is_id(c));
        let after = text[i + m.len()..].chars().next().is_none_or(|c| !is_id(c));
        before && after
    })
}

/// True when `name` is called as a bare function: the character before
/// `name(` is not an identifier character, so a compiler builtin such as
/// `__builtin_trunc(` does not count as the bare `trunc(` call.
fn has_bare_call(text: &str, name: &str) -> bool {
    let is_id = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let needle = format!("{name}(");
    text.match_indices(&needle)
        .any(|(i, _)| text[..i].chars().next_back().is_none_or(|c| !is_id(c)))
}

/// Every line that declares or defines a function named `name` (prototype,
/// forward declaration, or definition). Call sites and comments are excluded,
/// so a second declaration in any spelling changes the count.
fn declaration_lines<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    let is_id = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let needle = format!("{name}(");
    text.lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with("/*") || trimmed.starts_with('*') || trimmed.starts_with("//") {
                return false;
            }
            let mut pos = None;
            for (i, _) in line.match_indices(&needle) {
                let before = line[..i].chars().next_back();
                if before.is_none_or(|c| !is_id(c)) {
                    pos = Some(i);
                    break;
                }
            }
            let Some(pos) = pos else {
                return false;
            };
            let prefix = line[..pos].trim_end();
            if prefix.is_empty()
                || prefix.contains('=')
                || prefix.contains('(')
                || prefix.contains(';')
                || prefix.contains(',')
                || prefix.ends_with("return")
            {
                return false;
            }
            let rest = line[pos + needle.len()..].trim_end();
            rest.ends_with(';') || rest.ends_with('{')
        })
        .collect()
}

fn assert_hosted_compile_argv(actual: &[String], expected: &[&str], ctx: &str) {
    let refs: Vec<&str> = actual.iter().map(String::as_str).collect();
    assert_eq!(
        refs.as_slice(),
        expected,
        "{ctx}: complete downstream compile argv must equal the pre-c3 baseline"
    );
    assert!(
        !actual.iter().any(|a| a == "-ffreestanding"),
        "{ctx}: hosted compile argv must not carry -ffreestanding: {actual:?}"
    );
}

fn prototype_line<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!(" {name}(");
    text.lines().find(|l| {
        l.trim_end().ends_with(';')
            && l.contains(&needle)
            && !l.trim_start().starts_with("static")
            && !l.trim_start().starts_with("/*")
    })
}

fn nm_output(p: &TempProject, obj: &str, args: &[&str]) -> String {
    let out = Command::new("nm")
        .current_dir(p.path())
        .args(args)
        .arg(obj)
        .output()
        .expect("spawn nm");
    assert!(
        out.status.success(),
        "nm {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn defined_symbols(p: &TempProject, obj: &str) -> Vec<String> {
    let args: &[&str] = if cfg!(target_os = "macos") {
        &["-gU"]
    } else {
        &["--defined-only"]
    };
    nm_output(p, obj, args)
        .lines()
        .filter_map(|l| l.split_whitespace().last().map(str::to_owned))
        .collect()
}

fn undefined_symbols(p: &TempProject, obj: &str) -> Vec<String> {
    nm_output(p, obj, &["-u"])
        .lines()
        .filter_map(|l| l.split_whitespace().last().map(str::to_owned))
        .filter(|s| s != "U")
        .collect()
}

fn run_cmd(cwd: &Path, prog: &str, args: &[&str]) -> Output {
    Command::new(prog)
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("spawn {prog}: {e}"))
}

// C3-01: freestanding text carries exactly the four freestanding headers and
// no host runtime dependency.
#[test]
fn c3_01_freestanding_c11_text_is_self_contained() {
    let p = TempProject::new("c3-01");
    let src = "int add(int a, int b) { return a + b; }\n";
    let out = build(&p, FREESTANDING_MANIFEST, src, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "freestanding --emit c11 must succeed: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    let inc = includes_of(&text);
    assert_eq!(
        inc.as_slice(),
        &FREESTANDING_INCLUDES,
        "freestanding includes must be exactly the freestanding set:\n{text}"
    );
    for host in ["<stdio.h>", "<stdlib.h>", "<string.h>", "<math.h>"] {
        assert!(
            !text.contains(host),
            "host header {host} must not appear:\n{text}"
        );
    }
    for word in [
        "malloc", "calloc", "realloc", "free", "fprintf", "printf", "stderr", "stdout", "exit",
        "abort",
    ] {
        assert!(
            !has_word(&text, word),
            "freestanding text must not mention `{word}`:\n{text}"
        );
    }
    assert!(
        !text.contains("utiny_rt_"),
        "no heap shim may appear:\n{text}"
    );
    assert!(
        !text.contains("utiny_dyn_alloca"),
        "no dynamic alloca shim may appear:\n{text}"
    );
}

// C3-02: the two kernel-lane libc-collision shapes. A TU defining the kernel
// `memcmp` signature emits an object exporting `memcmp`, and a TU that only
// declares/calls `memcpy` gets a const-qualified standard prototype.
#[test]
fn c3_02_kernel_memcmp_memcpy_shapes_emit_objects() {
    let memcmp_src = r#"typedef unsigned long size_t;
int memcmp(const void *s1, const void *s2, size_t len) {
    const unsigned char *a = s1;
    const unsigned char *b = s2;
    size_t i;
    for (i = 0; i < len; i = i + 1) {
        if (a[i] != b[i]) { return a[i] < b[i] ? -1 : 1; }
    }
    return 0;
}
int probe_memcmp(const void *a, const void *b) { return memcmp(a, b, 4); }
"#;
    let p = TempProject::new("c3-02-memcmp");
    let out = build(
        &p,
        FREESTANDING_MANIFEST,
        memcmp_src,
        &["--emit", "c11"],
        "gen.c",
    );
    assert!(
        out.status.success(),
        "freestanding TU defining memcmp must emit text: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert!(
        !text.contains("int memcmp(const void *"),
        "a TU-defined memcmp must not get a second standard prototype:\n{text}"
    );
    assert!(
        text.contains("int32_t memcmp("),
        "the kernel memcmp definition must stay the generated symbol:\n{text}"
    );
    let out = build(
        &p,
        FREESTANDING_MANIFEST,
        memcmp_src,
        &["--emit", "obj"],
        "tu.o",
    );
    assert!(
        out.status.success(),
        "freestanding TU defining memcmp must emit an object: {}",
        stderr_of(&out)
    );
    let defined = defined_symbols(&p, "tu.o");
    assert!(
        defined.iter().any(|s| s == "memcmp"),
        "the object must export memcmp: {defined:?}"
    );
    assert!(
        defined.iter().any(|s| s == "probe_memcmp"),
        "the object must export probe_memcmp: {defined:?}"
    );

    let memcpy_src = r#"typedef unsigned long size_t;
void *memcpy(void *d, const void *s, size_t n);
int copy4(unsigned char *d, const unsigned char *s) { memcpy(d, s, 4); return d[0]; }
"#;
    let q = TempProject::new("c3-02-memcpy");
    let out = build(
        &q,
        FREESTANDING_MANIFEST,
        memcpy_src,
        &["--emit", "c11"],
        "gen.c",
    );
    assert!(
        out.status.success(),
        "freestanding TU calling memcpy must emit text: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(q.path().join("gen.c")).expect("read gen.c");
    let proto = text
        .lines()
        .find(|l| l.trim_start().starts_with("void *memcpy("))
        .unwrap_or_else(|| panic!("memcpy standard prototype missing:\n{text}"));
    assert!(
        proto.contains("const void *"),
        "memcpy prototype must carry const: {proto}"
    );
    let out = build(
        &q,
        FREESTANDING_MANIFEST,
        memcpy_src,
        &["--emit", "obj"],
        "tu.o",
    );
    assert!(
        out.status.success(),
        "freestanding TU declaring/calling memcpy must emit an object: {}",
        stderr_of(&out)
    );

    // Hosted control: the old wall is still the hosted lane's current state.
    let h = TempProject::new("c3-02-hosted");
    let out = build(&h, HOSTED_MANIFEST, memcmp_src, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "hosted --emit c11 must succeed: {}",
        stderr_of(&out)
    );
    let hosted_text = fs::read_to_string(h.path().join("gen.c")).expect("read hosted gen.c");
    assert_eq!(includes_of(&hosted_text).as_slice(), &HOSTED_INCLUDES);
    let out = build(&h, HOSTED_MANIFEST, memcmp_src, &["--emit", "obj"], "tu.o");
    let msg = stderr_of(&out);
    assert!(!out.status.success(), "hosted memcmp obj is still rejected");
    assert!(
        msg.contains("conflicting types"),
        "hosted control keeps the conflicting-types failure: {msg}"
    );
}

// C3-03: every external callee (strchr, variadic printf, custom) has an
// explicit prototype in freestanding text and the object links and runs like
// clang.
#[test]
fn c3_03_external_callees_have_prototypes_and_link() {
    let src = r#"typedef unsigned long size_t;
char *strchr(const char *s, int c);
int printf(const char *fmt, ...);
int custom_ext(int x);
int probe(const char *s, const char *fmt, int x) {
    char *p = strchr(s, 98);
    int n = printf(fmt, x);
    return custom_ext(x) + (p != 0 ? 1 : 0) + n;
}
"#;
    let p = TempProject::new("c3-03");
    let out = build(&p, FREESTANDING_MANIFEST, src, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "freestanding text must emit: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    for name in ["strchr", "printf", "custom_ext"] {
        let line = prototype_line(&text, name)
            .unwrap_or_else(|| panic!("explicit prototype for `{name}` missing:\n{text}"));
        if name == "printf" {
            assert!(
                line.contains("..."),
                "printf prototype must be variadic: {line}"
            );
        }
    }
    let out = build(&p, FREESTANDING_MANIFEST, src, &["--emit", "obj"], "tu.o");
    assert!(
        out.status.success(),
        "freestanding object must compile: {}",
        stderr_of(&out)
    );

    p.write(
        "harness.c",
        r#"extern int probe(const char *, const char *, int);
int custom_ext(int x) { return x + 10; }
char *strchr(const char *s, int c) { (void)s; (void)c; return (char *)0; }
int printf(const char *fmt, ...) { (void)fmt; return 7; }
int main(void) { return probe("abc", "%d", 5); }
"#,
    );
    let link = run_cmd(
        p.path(),
        "clang",
        &[
            "-std=c11",
            "-O0",
            "-fno-strict-aliasing",
            "-fwrapv",
            "tu.o",
            "harness.c",
            "-o",
            "run.bin",
        ],
    );
    assert!(
        link.status.success(),
        "linking the freestanding object failed: {}",
        stderr_of(&link)
    );
    let run = run_cmd(p.path(), "./run.bin", &[]);
    let ref_link = run_cmd(
        p.path(),
        "clang",
        &[
            "-std=c11",
            "-O0",
            "-fno-strict-aliasing",
            "-fwrapv",
            "tu.c",
            "harness.c",
            "-o",
            "ref.bin",
        ],
    );
    assert!(
        ref_link.status.success(),
        "clang reference link failed: {}",
        stderr_of(&ref_link)
    );
    let reference = run_cmd(p.path(), "./ref.bin", &[]);
    assert_eq!(
        run.status.code(),
        reference.status.code(),
        "freestanding object result must match clang: utiny={:?} clang={:?}",
        run.status.code(),
        reference.status.code()
    );
    assert_eq!(run.status.code(), Some(22));
}

// C3-04: the freestanding trap uses `__builtin_trap()` and no stdio/exit.
#[test]
fn c3_04_freestanding_trap_is_libc_free() {
    let p = TempProject::new("c3-04");
    let src = "int dv(int a, int b) { return a / b; }\n";
    let out = build(
        &p,
        FREESTANDING_MANIFEST,
        src,
        &["--emit", "c11", "--safety-checks", "on"],
        "gen.c",
    );
    assert!(
        out.status.success(),
        "freestanding trap text must emit: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert!(
        text.contains("static _Noreturn void utiny_trap(const char *kind, const char *code)"),
        "freestanding trap signature missing:\n{text}"
    );
    assert!(
        text.contains("__builtin_trap();"),
        "trap must call __builtin_trap:\n{text}"
    );
    for word in ["fprintf", "stderr", "exit"] {
        assert!(
            !has_word(&text, word),
            "trap must not depend on `{word}`:\n{text}"
        );
    }
    assert!(!text.contains("<stdio.h>"));
    let out = build(
        &p,
        FREESTANDING_MANIFEST,
        src,
        &["--emit", "obj", "--safety-checks", "on"],
        "tu.o",
    );
    assert!(
        out.status.success(),
        "trap object must compile: {}",
        stderr_of(&out)
    );
    assert!(p.path().join("tu.o").is_file());
}

// C3-05: heap and dynamic alloca need the hosted runtime and are refused on
// the freestanding lane before any artifact is written.
#[test]
fn c3_05_heap_and_dynamic_alloca_are_refused() {
    let heap_src = "void *malloc(unsigned long n);\nint f(unsigned long n) { int *p = (int *)malloc(n); return p ? p[0] : 0; }\n";
    let p = TempProject::new("c3-05-heap");
    for emit in ["obj", "c11"] {
        let out_name = if emit == "obj" { "heap.o" } else { "gen.c" };
        let out = build(
            &p,
            FREESTANDING_MANIFEST,
            heap_src,
            &["--emit", emit, "--error-format", "short"],
            out_name,
        );
        let msg = stderr_of(&out);
        assert!(
            !out.status.success(),
            "heap TU ({emit}) must be refused: {msg}"
        );
        assert!(
            msg.contains("freestanding lane has no heap runtime"),
            "heap diagnostic wording missing ({emit}): {msg}"
        );
        assert!(
            msg.contains("E-NATIVE-UNSUPPORTED-INST"),
            "heap diagnostic code missing ({emit}): {msg}"
        );
        assert!(
            !p.path().join(out_name).exists(),
            "a refused freestanding build must not publish {out_name}"
        );
    }

    let vla_src = "int f(int n) { int a[n]; a[0] = 1; return a[0]; }\n";
    let q = TempProject::new("c3-05-vla");
    for emit in ["obj", "c11"] {
        let out_name = if emit == "obj" { "vla.o" } else { "gen.c" };
        let out = build(
            &q,
            FREESTANDING_MANIFEST,
            vla_src,
            &["--emit", emit, "--error-format", "short"],
            out_name,
        );
        let msg = stderr_of(&out);
        assert!(
            !out.status.success(),
            "VLA TU ({emit}) must be refused: {msg}"
        );
        assert!(
            msg.contains("freestanding lane has no heap runtime"),
            "dynamic-alloca diagnostic wording missing ({emit}): {msg}"
        );
        assert!(
            msg.contains("E-NATIVE-UNSUPPORTED-INST"),
            "dynamic-alloca diagnostic code missing ({emit}): {msg}"
        );
        assert!(
            !q.path().join(out_name).exists(),
            "a refused freestanding build must not publish {out_name}"
        );
    }
}

#[cfg(unix)]
fn run_with_fake_cc(
    p: &TempProject,
    manifest: &str,
    src: &str,
    extra: &[&str],
    out: &str,
) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;
    let log = p.path().join("cc-invocations.log");
    let cc = p.path().join("fake-cc.sh");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' --utiny-call-- >> '{log}'\nprintf '%s\\n' \"$@\" >> '{log}'\nexec clang \"$@\"\n",
        log = log.display()
    );
    fs::write(&cc, script).expect("write fake cc");
    fs::set_permissions(&cc, fs::Permissions::from_mode(0o755)).expect("chmod fake cc");
    p.write("tu.c", src);
    p.write("project.json", manifest);
    let cc_text = cc.to_str().expect("utf8 cc path");
    let mut args: Vec<&str> = vec!["--cc", cc_text];
    args.extend_from_slice(extra);
    let result = run_utiny_build(p, &args, out);
    assert!(
        result.status.success(),
        "build through fake cc must succeed: {}",
        stderr_of(&result)
    );
    let log_text = fs::read_to_string(&log).expect("read fake cc log");
    let mut invocations: Vec<Vec<String>> = Vec::new();
    for line in log_text.lines() {
        if line == "--utiny-call--" {
            invocations.push(Vec::new());
        } else if let Some(cur) = invocations.last_mut() {
            cur.push(line.to_owned());
        }
    }
    invocations
        .into_iter()
        .find(|v| v.iter().any(|a| a == "-c"))
        .expect("fake cc must see a compile invocation")
}

/// Captures the downstream compile argv through a fake cc that records every
/// argument and exits non-zero, so the build fails after the command is built.
/// `--version` is answered so toolchain discovery still succeeds.
#[cfg(unix)]
fn capture_compile_argv_with_failing_cc(
    p: &TempProject,
    manifest: &str,
    src: &str,
    extra: &[&str],
    out: &str,
) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;
    let log = p.path().join("cc-invocations.log");
    let cc = p.path().join("failing-cc.sh");
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'fake-cc 1.0'; exit 0; fi\nif [ \"$1\" = \"-dumpmachine\" ]; then echo '{triple}'; exit 0; fi\nprintf '%s\\n' --utiny-call-- >> '{log}'\nprintf '%s\\n' \"$@\" >> '{log}'\nexit 1\n",
        triple = TRIPLE,
        log = log.display()
    );
    fs::write(&cc, script).expect("write failing fake cc");
    fs::set_permissions(&cc, fs::Permissions::from_mode(0o755)).expect("chmod failing fake cc");
    p.write("tu.c", src);
    p.write("project.json", manifest);
    let cc_text = cc.to_str().expect("utf8 cc path");
    let mut args: Vec<&str> = vec!["--cc", cc_text];
    args.extend_from_slice(extra);
    let result = run_utiny_build(p, &args, out);
    let msg = stderr_of(&result);
    assert!(
        !result.status.success(),
        "a cc that exits non-zero must fail the build: {msg}"
    );
    assert!(
        !p.path().join(out).exists(),
        "a failed build must not publish {out}"
    );
    let log_text = fs::read_to_string(&log).expect("read failing fake cc log");
    let mut invocations: Vec<Vec<String>> = Vec::new();
    for line in log_text.lines() {
        if line == "--utiny-call--" {
            invocations.push(Vec::new());
        } else if let Some(cur) = invocations.last_mut() {
            cur.push(line.to_owned());
        }
    }
    invocations
        .into_iter()
        .find(|v| v.iter().any(|a| a == "-c"))
        .unwrap_or_else(|| panic!("fake cc must see a compile invocation; log={log_text:?}"))
}

// C3-06: hosted (`stdlib=true`) text is byte-identical to the pre-c3 baseline
// and its downstream command carries no `-ffreestanding`; `stdlib=false`
// `--emit exe` also stays on the hosted lane.
#[test]
fn c3_06_hosted_text_and_exe_lane_are_unchanged() {
    const CASES: &[(&str, &str, &str)] = &[
        (
            "exe",
            include_str!("fixtures/c3_hosted/exe.c"),
            "0edcb3cfc25925f3f3b26b813407b92324e6bfcd76cff3ca997cfcc8af351981",
        ),
        (
            "obj",
            include_str!("fixtures/c3_hosted/obj.c"),
            "d375faff361722165548b5cc612fecf672e5ae6000edbeb0067ea786c43b72cf",
        ),
        (
            "asm",
            include_str!("fixtures/c3_hosted/asm.c"),
            "ee89f86f77ba3a2194d18b8b04b41486db3cf1259afdf776a6515c9944301f59",
        ),
        (
            "struct_copy",
            include_str!("fixtures/c3_hosted/struct_copy.c"),
            "ca1608058db1bb44a3d39b4ead47a236e4988bf61eea2412406c09c465ed6f6d",
        ),
        (
            "float_ops",
            include_str!("fixtures/c3_hosted/float_ops.c"),
            "2ea77c047c4836791fd8230315db4c4a70685583981cd1d2e1e28b1cbfe6166f",
        ),
        (
            "stdio_print",
            include_str!("fixtures/c3_hosted/stdio_print.c"),
            "22eab13459b989adbc3aa6e90542f451f87b239ed87aed7b3d854237854958a6",
        ),
        (
            "extern_call",
            include_str!("fixtures/c3_hosted/extern_call.c"),
            "9f541be6ba9a20c73395362928032728482e57e1aea524c1bf515e7f6019d12a",
        ),
    ];
    for (name, src, expected) in CASES {
        let p = TempProject::new(&format!("c3-06-{name}"));
        let out = build(&p, HOSTED_MANIFEST, src, &["--emit", "c11"], "gen.c");
        assert!(
            out.status.success(),
            "[{name}] hosted text: {}",
            stderr_of(&out)
        );
        let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
        assert_eq!(
            includes_of(&text).as_slice(),
            &HOSTED_INCLUDES,
            "[{name}] hosted includes must stay unchanged:\n{text}"
        );
        let digest = utiny_compiler::source::digest_bytes(text.as_bytes());
        assert_eq!(
            digest,
            format!("sha256:{expected}"),
            "[{name}] hosted --emit c11 must be byte-identical to the pre-c3 baseline"
        );
    }

    #[cfg(unix)]
    {
        let p = TempProject::new("c3-06-hosted-obj-cc");
        let args = run_with_fake_cc(
            &p,
            HOSTED_MANIFEST,
            include_str!("fixtures/c3_hosted/obj.c"),
            &["--emit", "obj"],
            "hosted.o",
        );
        assert!(
            !args.iter().any(|a| a == "-ffreestanding"),
            "hosted downstream command must not carry -ffreestanding: {args:?}"
        );
    }

    // `stdlib=false` `--emit exe` keeps the hosted prelude and command.
    let p = TempProject::new("c3-06-exe-stdlib-false");
    let src = "int main(void) { int x = 1; return x - 1; }\n";
    let out = build(&p, FREESTANDING_MANIFEST, src, &["--emit", "c11"], "gen.c");
    assert!(
        out.status.success(),
        "stdlib=false exe text must emit: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert_eq!(
        includes_of(&text).as_slice(),
        &HOSTED_INCLUDES,
        "--emit exe stays on the hosted prelude even with stdlib=false"
    );
    assert!(
        text.contains("int main(void)"),
        "the exe wrapper must stay:\n{text}"
    );

    #[cfg(unix)]
    {
        let q = TempProject::new("c3-06-exe-cc");
        let args = run_with_fake_cc(
            &q,
            FREESTANDING_MANIFEST,
            src,
            &["--emit", "exe"],
            "app.bin",
        );
        assert!(
            !args.iter().any(|a| a == "-ffreestanding"),
            "--emit exe must not gain -ffreestanding: {args:?}"
        );
        assert!(q.path().join("app.bin").is_file());
    }
}

// C3-07: the freestanding object compile command carries `-ffreestanding`
// before the caller's `--cc-arg` flags, and does not duplicate it when the
// caller already passed `-ffreestanding`.
#[cfg(unix)]
#[test]
fn c3_07_freestanding_flag_precedes_cc_args_without_duplication() {
    let src = "extern int ext_fn(int x);\nint call_ext(int x) { return ext_fn(x); }\n";
    let p = TempProject::new("c3-07-flag");
    let args = run_with_fake_cc(
        &p,
        FREESTANDING_MANIFEST,
        src,
        &["--emit", "obj", "--cc-arg", "-mno-red-zone"],
        "free.o",
    );
    let ff_positions: Vec<usize> = args
        .iter()
        .enumerate()
        .filter(|(_, a)| a.as_str() == "-ffreestanding")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        ff_positions.len(),
        1,
        "freestanding compile must carry exactly one -ffreestanding: {args:?}"
    );
    let user_pos = args
        .iter()
        .position(|a| a == "-mno-red-zone")
        .expect("caller --cc-arg must be present");
    assert!(
        ff_positions[0] < user_pos,
        "-ffreestanding must precede --cc-arg flags: {args:?}"
    );

    let q = TempProject::new("c3-07-dup");
    let args = run_with_fake_cc(
        &q,
        FREESTANDING_MANIFEST,
        src,
        &[
            "--emit",
            "obj",
            "--cc-arg",
            "-ffreestanding",
            "--cc-arg",
            "-mno-red-zone",
        ],
        "free.o",
    );
    let count = args
        .iter()
        .filter(|a| a.as_str() == "-ffreestanding")
        .count();
    assert_eq!(
        count, 1,
        "caller-supplied -ffreestanding must not be duplicated: {args:?}"
    );
    assert!(
        args.iter().any(|a| a == "-mno-red-zone"),
        "other caller flags must survive: {args:?}"
    );
}

// C3-08: entry-less freestanding objects are deterministic across job modes
// and build at every optimization level; `--emit c11` uses the same lane.
#[test]
fn c3_08_freestanding_parity_and_opt_levels() {
    let src = "int mul3(int x) { return x * 3; }\n";
    let p = TempProject::new("c3-08");
    let text_out = build(&p, FREESTANDING_MANIFEST, src, &["--emit", "c11"], "gen.c");
    assert!(
        text_out.status.success(),
        "--emit c11 must succeed: {}",
        stderr_of(&text_out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert_eq!(includes_of(&text).as_slice(), &FREESTANDING_INCLUDES);

    let j4 = build(
        &p,
        FREESTANDING_MANIFEST,
        src,
        &["--emit", "obj", "--jobs", "4"],
        "j4.o",
    );
    assert!(
        j4.status.success(),
        "--jobs 4 obj must succeed: {}",
        stderr_of(&j4)
    );
    let j1 = build(
        &p,
        FREESTANDING_MANIFEST,
        src,
        &["--emit", "obj", "--full", "--jobs", "1"],
        "j1.o",
    );
    assert!(
        j1.status.success(),
        "--full --jobs 1 obj must succeed: {}",
        stderr_of(&j1)
    );
    assert_eq!(
        fs::read(p.path().join("j4.o")).expect("read j4.o"),
        fs::read(p.path().join("j1.o")).expect("read j1.o"),
        "--jobs 4 and --full --jobs 1 objects must be byte-identical"
    );

    for level in 0..=3u8 {
        let out_name = format!("opt{level}.o");
        let opt = level.to_string();
        let out = build(
            &p,
            FREESTANDING_MANIFEST,
            src,
            &["--emit", "obj", "--opt-level", opt.as_str()],
            &out_name,
        );
        assert!(
            out.status.success(),
            "--opt-level {level} must build: {}",
            stderr_of(&out)
        );
        let bytes = fs::read(p.path().join(&out_name)).expect("read opt object");
        assert!(
            !bytes.is_empty(),
            "--opt-level {level} object must not be empty"
        );
    }
}

// C3-09: a freestanding float module uses compiler builtins instead of the
// hosted <math.h> functions (so an implicit declaration never hides the
// dependency), compiles downstream with `-ffreestanding`, and keeps the same
// text shape under `--safety-checks on` where the conversion traps.
#[test]
fn c3_09_freestanding_float_uses_builtins_and_compiles_downstream() {
    let src = "int to_int(double d) { return (int)d; }\ndouble mix(double a, double b) { return a * b + 1.0; }\n";
    for safety in ["off", "on"] {
        let p = TempProject::new(&format!("c3-09-{safety}"));
        let out = build(
            &p,
            FREESTANDING_MANIFEST,
            src,
            &["--emit", "c11", "--safety-checks", safety],
            "gen.c",
        );
        assert!(
            out.status.success(),
            "safety={safety}: freestanding float c11 must emit: {}",
            stderr_of(&out)
        );
        let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
        assert_eq!(
            includes_of(&text).as_slice(),
            &FREESTANDING_INCLUDES,
            "safety={safety}: freestanding includes must keep the freestanding set:\n{text}"
        );
        assert!(
            !text.contains("<math.h>"),
            "safety={safety}: freestanding float text must not include <math.h>:\n{text}"
        );
        assert!(
            text.contains("__builtin_trunc("),
            "safety={safety}: float-to-int must truncate with __builtin_trunc:\n{text}"
        );
        assert!(
            text.contains("__builtin_isfinite("),
            "safety={safety}: float-to-int must range-check with __builtin_isfinite:\n{text}"
        );
        for bare in ["trunc", "isfinite", "fmod"] {
            assert!(
                !has_bare_call(&text, bare),
                "safety={safety}: bare `{bare}(` call must not appear in freestanding text:\n{text}"
            );
        }
        if safety == "on" {
            assert!(
                text.contains(
                    "utiny_trap(\"invalid float-to-int conversion\", \"E-VM-FLOAT-TO-INT\");"
                ),
                "safety=on: out-of-range conversion must use the freestanding trap:\n{text}"
            );
            assert!(
                text.contains("__builtin_trap();"),
                "safety=on: the trap must be libc-free:\n{text}"
            );
        }
        let obj = build(
            &p,
            FREESTANDING_MANIFEST,
            src,
            &["--emit", "obj", "--safety-checks", safety],
            "tu.o",
        );
        assert!(
            obj.status.success(),
            "safety={safety}: freestanding float object must compile: {}",
            stderr_of(&obj)
        );
        assert!(
            p.path().join("tu.o").is_file(),
            "safety={safety}: float object must be published"
        );
        #[cfg(unix)]
        {
            let q = TempProject::new(&format!("c3-09-cc-{safety}"));
            let args = run_with_fake_cc(
                &q,
                FREESTANDING_MANIFEST,
                src,
                &["--emit", "obj", "--safety-checks", safety],
                "tu.o",
            );
            assert!(
                args.iter().any(|a| a == "-ffreestanding"),
                "safety={safety}: float object compile must pass -ffreestanding: {args:?}"
            );
        }
    }
}

// C3-10: the hosted downstream compile command is the complete pre-c3 argv
// (no -ffreestanding) for both entry-less `--emit obj` and `--emit exe`; the
// freestanding entry-less compile command is that exact argv plus one
// `-ffreestanding` before the caller's `--cc-arg` flags. The expected argv
// comes from the pre-c3 `utiny-r19c1k-dbg` binary's actual output.
#[cfg(unix)]
#[test]
fn c3_10_hosted_downstream_compile_argv_is_exact() {
    const HOSTED_OBJ_ARGV: [&str; 13] = [
        "-target",
        "x86_64-unknown-linux-gnu",
        "-x",
        "c",
        "-std=c11",
        "-c",
        "-O0",
        "-fno-strict-aliasing",
        "-fwrapv",
        "-o",
        "-",
        "-",
        "-mno-red-zone",
    ];
    let entryless = "int add(int a, int b) { return a + b; }\n";
    let p = TempProject::new("c3-10-hosted-obj");
    let hosted_obj = capture_compile_argv_with_failing_cc(
        &p,
        HOSTED_MANIFEST,
        entryless,
        &["--emit", "obj", "--cc-arg", "-mno-red-zone"],
        "hosted.o",
    );
    assert_hosted_compile_argv(
        &hosted_obj,
        &HOSTED_OBJ_ARGV,
        "hosted entry-less --emit obj",
    );

    let main_src = "int main(void) { return 0; }\n";
    let q = TempProject::new("c3-10-hosted-exe");
    let hosted_exe = capture_compile_argv_with_failing_cc(
        &q,
        HOSTED_MANIFEST,
        main_src,
        &["--emit", "exe", "--cc-arg", "-mno-red-zone"],
        "app.bin",
    );
    assert_hosted_compile_argv(&hosted_exe, &HOSTED_OBJ_ARGV, "hosted --emit exe");

    let r = TempProject::new("c3-10-free-obj");
    let free_obj = capture_compile_argv_with_failing_cc(
        &r,
        FREESTANDING_MANIFEST,
        entryless,
        &["--emit", "obj", "--cc-arg", "-mno-red-zone"],
        "free.o",
    );
    let ff_positions: Vec<usize> = free_obj
        .iter()
        .enumerate()
        .filter(|(_, a)| a.as_str() == "-ffreestanding")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        ff_positions.len(),
        1,
        "freestanding compile must carry exactly one -ffreestanding: {free_obj:?}"
    );
    let cc_arg_pos = free_obj
        .iter()
        .position(|a| a == "-mno-red-zone")
        .expect("caller --cc-arg flag must be present");
    assert!(
        ff_positions[0] < cc_arg_pos,
        "-ffreestanding must precede --cc-arg flags: {free_obj:?}"
    );
    assert_eq!(
        free_obj.len(),
        hosted_obj.len() + 1,
        "freestanding argv must be hosted argv plus exactly one -ffreestanding: {free_obj:?}"
    );
    let without: Vec<&str> = free_obj
        .iter()
        .filter(|a| a.as_str() != "-ffreestanding")
        .map(String::as_str)
        .collect();
    assert_eq!(
        without.as_slice(),
        &HOSTED_OBJ_ARGV,
        "removing -ffreestanding from the freestanding argv must reproduce the hosted argv"
    );
}

// C3-11: freestanding text declares all four standard memory functions; the
// three whose standard signature takes const pointer inputs carry const (the
// C11 `memset` signature has no const parameter), and a TU defining one of
// them (`memcmp`) gets only its own forward declaration + definition counted
// across every declaration line of that name.
#[test]
fn c3_11_memory_prototypes_cover_all_four_and_a_defined_one_displaces_its_prototype() {
    const PROTOTYPES: [(&str, &str, bool); 4] = [
        (
            "memcpy",
            "void *memcpy(void *dst, const void *src, size_t n);",
            true,
        ),
        (
            "memmove",
            "void *memmove(void *dst, const void *src, size_t n);",
            true,
        ),
        ("memset", "void *memset(void *dst, int c, size_t n);", false),
        (
            "memcmp",
            "int memcmp(const void *s1, const void *s2, size_t n);",
            true,
        ),
    ];
    let p = TempProject::new("c3-11-full");
    let out = build(
        &p,
        FREESTANDING_MANIFEST,
        "int add(int a, int b) { return a + b; }\n",
        &["--emit", "c11"],
        "gen.c",
    );
    assert!(
        out.status.success(),
        "freestanding text must emit: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    for (name, proto, needs_const) in PROTOTYPES {
        let decls = declaration_lines(&text, name);
        assert_eq!(
            decls.len(),
            1,
            "{name}: exactly one standard declaration expected, got {decls:?}"
        );
        assert_eq!(
            decls[0].trim_end(),
            proto,
            "{name}: standard prototype text"
        );
        if needs_const {
            assert!(
                decls[0].contains("const void *"),
                "{name}: prototype must carry const: {}",
                decls[0]
            );
        }
    }

    let memcmp_src = r#"typedef unsigned long size_t;
int memcmp(const void *s1, const void *s2, size_t len) {
    const unsigned char *a = s1;
    const unsigned char *b = s2;
    size_t i;
    for (i = 0; i < len; i = i + 1) {
        if (a[i] != b[i]) { return a[i] < b[i] ? -1 : 1; }
    }
    return 0;
}
int probe_memcmp(const void *a, const void *b) { return memcmp(a, b, 4); }
"#;
    let q = TempProject::new("c3-11-defined");
    let out = build(
        &q,
        FREESTANDING_MANIFEST,
        memcmp_src,
        &["--emit", "c11"],
        "gen.c",
    );
    assert!(
        out.status.success(),
        "freestanding TU defining memcmp must emit text: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(q.path().join("gen.c")).expect("read gen.c");
    for (name, proto, _) in [PROTOTYPES[0], PROTOTYPES[1], PROTOTYPES[2]] {
        let decls = declaration_lines(&text, name);
        assert_eq!(
            decls.len(),
            1,
            "{name}: standard prototype must remain: {decls:?}"
        );
        assert_eq!(
            decls[0].trim_end(),
            proto,
            "{name}: standard prototype text"
        );
    }
    let memcmp_decls = declaration_lines(&text, "memcmp");
    assert_eq!(
        memcmp_decls.len(),
        2,
        "a TU-defined memcmp must have only its own forward declaration and definition, got {memcmp_decls:#?}\n{text}"
    );
    for line in memcmp_decls {
        let trimmed = line.trim_start();
        assert!(
            trimmed.starts_with("int32_t memcmp("),
            "only the TU-derived memcmp declaration is allowed: {line}"
        );
        assert!(
            line.contains("void * v0, void * v1, uint64_t v2"),
            "the memcmp declaration must come from the TU definition: {line}"
        );
    }
}

// C3-12: a function-body wide string literal is lowered to a heap allocation
// by the frontend, so the freestanding lane must refuse it like an explicit
// malloc, for both text and object emission, publishing no file.
#[test]
fn c3_12_wide_string_literal_is_refused_as_heap_use() {
    let src = "int wprobe(void) { const int *s = (const int *)L\"abc\"; return s[0]; }\n";
    let p = TempProject::new("c3-12-wide");
    for emit in ["obj", "c11"] {
        let out_name = if emit == "obj" { "wide.o" } else { "gen.c" };
        let out = build(
            &p,
            FREESTANDING_MANIFEST,
            src,
            &["--emit", emit, "--error-format", "short"],
            out_name,
        );
        let msg = stderr_of(&out);
        assert!(
            !out.status.success(),
            "wide literal TU ({emit}) must be refused: {msg}"
        );
        assert!(
            msg.contains("E-NATIVE-UNSUPPORTED-INST"),
            "wide literal diagnostic code missing ({emit}): {msg}"
        );
        assert!(
            msg.contains("freestanding lane has no heap runtime"),
            "wide literal diagnostic wording missing ({emit}): {msg}"
        );
        assert!(
            !p.path().join(out_name).exists(),
            "a refused freestanding build must not publish {out_name}"
        );
    }
}

// C3-13: `--jobs 4` and `--full --jobs 1` objects stay byte-identical for a
// freestanding program that exercises memory-function calls, a safety trap,
// an external callee, an asm statement and a float conversion together.
#[test]
fn c3_13_parity_covers_memory_calls_traps_externs_asm_and_float() {
    let src = r#"typedef unsigned long size_t;
void *memset(void *d, int c, size_t n);
extern int ext_fn(int x);
int combo(double d, int a, int b) {
    int buf[4];
    memset(buf, 0, sizeof buf);
    int t = (int)d;
    __asm__ __volatile__("nop");
    return t + buf[0] + (a / b) + ext_fn(a);
}
"#;
    let p = TempProject::new("c3-13");
    let text_out = build(
        &p,
        FREESTANDING_MANIFEST,
        src,
        &["--emit", "c11", "--safety-checks", "on"],
        "gen.c",
    );
    assert!(
        text_out.status.success(),
        "combined freestanding c11 must emit: {}",
        stderr_of(&text_out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    for marker in [
        "memset(",
        "E-VM-DIVIDE-BY-ZERO",
        "ext_fn(",
        "__asm__",
        "__builtin_trunc(",
    ] {
        assert!(
            text.contains(marker),
            "combined program must exercise `{marker}`:\n{text}"
        );
    }
    let j4 = build(
        &p,
        FREESTANDING_MANIFEST,
        src,
        &["--emit", "obj", "--safety-checks", "on", "--jobs", "4"],
        "j4.o",
    );
    assert!(
        j4.status.success(),
        "--jobs 4 obj must succeed: {}",
        stderr_of(&j4)
    );
    let j1 = build(
        &p,
        FREESTANDING_MANIFEST,
        src,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "on",
            "--full",
            "--jobs",
            "1",
        ],
        "j1.o",
    );
    assert!(
        j1.status.success(),
        "--full --jobs 1 obj must succeed: {}",
        stderr_of(&j1)
    );
    let j4_bytes = fs::read(p.path().join("j4.o")).expect("read j4.o");
    let j1_bytes = fs::read(p.path().join("j1.o")).expect("read j1.o");
    assert!(
        j4_bytes.starts_with(b"\x7fELF"),
        "combined obj must be an ELF object"
    );
    assert_eq!(
        j4_bytes, j1_bytes,
        "--jobs 4 and --full --jobs 1 objects must be byte-identical for the combined program"
    );
}

// C3-14: a `--safety-checks on` freestanding object has no hosted runtime
// symbol in its undefined-symbol set.
#[test]
fn c3_14_trap_object_has_no_hosted_undefined_symbols() {
    let p = TempProject::new("c3-14");
    let src = "int dv(int a, int b) { return a / b; }\n";
    let out = build(
        &p,
        FREESTANDING_MANIFEST,
        src,
        &["--emit", "obj", "--safety-checks", "on"],
        "tu.o",
    );
    assert!(
        out.status.success(),
        "trap object must compile: {}",
        stderr_of(&out)
    );
    assert!(
        p.path().join("tu.o").is_file(),
        "trap object must be published"
    );
    let undef = undefined_symbols(&p, "tu.o");
    for forbidden in [
        "fprintf", "stderr", "exit", "abort", "malloc", "free", "printf",
    ] {
        assert!(
            !undef.iter().any(|s| s == forbidden),
            "trap object must not reference hosted symbol `{forbidden}`: {undef:?}"
        );
    }
}
