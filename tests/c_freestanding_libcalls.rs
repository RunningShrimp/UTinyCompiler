//! W5-Q (AC-STD-NATIVE-20, 2026-12-18): freestanding (`stdlib=false`) library
//! names and runtime memory builtins.
//!
//! Two behaviors are pinned:
//! 1. With manifest `stdlib=false` the VM stdlib shim names (`printf`,
//!    `sprintf`, `sscanf`, `fprintf`) are ordinary TU-declared functions: the
//!    call keeps its own declaration and binds like any external function
//!    (TU definition wins, otherwise an external symbol). Kernel sources:
//!    `arch/x86/boot/cpu.c:28` (`sprintf(buf, "i%d86", level)` via
//!    `arch/x86/boot/compressed/cpu.c`). `stdlib=true` keeps the shim.
//! 2. `__builtin_{memset,memcpy,memmove,memcmp}` in function bodies lower to
//!    calls to the same-named C functions (builtin prototype signature when
//!    the TU declares nothing; TU declaration/definition wins otherwise).
//!    Kernel sources: `arch/x86/boot/cpucheck.c:116`, `arch/x86/boot/main.c:39`
//!    (boot's string.h maps them to `__builtin_memset`/`__builtin_memcpy`).
//!
//! Judge: clang 21.1.8 (6ubuntu1) `-std=gnu11 -O0` x86_64, 2026-12-18.
//! Strict TDD (R2): before the fix every case except the `stdlib=true` pin
//! fails with `E-C11-DECLARATION`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmExecResult, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-w5q-{tag}-{}", std::process::id()));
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

fn manifest(stdlib: bool) -> String {
    format!(
        "{{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
    )
}

fn vm_build(p: &TempProject, src: &str, stdlib: bool) -> BuildOutcome {
    p.write("main.c", src);
    p.write("project.json", &manifest(stdlib));
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("must build: {e:?}"))
}

/// The deterministic VM reports `main`'s integer return as the single entry
/// value (`VmValue::Int`, signed); this extracts it without pinning the
/// `IntWidth` spelling.
fn vm_exit_code(exec: VmExecResult) -> i64 {
    let rendered = format!("{:?}", exec.values);
    assert_eq!(
        exec.values.len(),
        1,
        "main returns one value, got {rendered}"
    );
    assert!(
        rendered.contains("signed: true"),
        "main result must be signed: {rendered}"
    );
    let idx = rendered
        .find("bits: ")
        .unwrap_or_else(|| panic!("main result lacks int bits: {rendered}"))
        + "bits: ".len();
    let rest = &rendered[idx..];
    let end = rest
        .find(['}', ',', ')'])
        .unwrap_or_else(|| panic!("bits unterminated: {rendered}"));
    rest[..end].trim().parse::<i64>().expect("bits numeric")
}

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

/// TEST-C-FREESTANDING-01: `stdlib=false` + a TU-declared variadic `sprintf`
/// must pass `check` unchanged (clang accepts ww21.c; the old shim rewrite
/// demanded the undeclared virtual helper `utiny_sprintf_0`).
#[test]
fn freestanding_sprintf_check_passes() {
    let p = TempProject::new("sprintf-check");
    p.write(
        "main.c",
        r#"int sprintf(char *buf, const char *fmt, ...);
static const char *name(void) { static char buf[6]; sprintf(buf, "abc"); return buf; }
int main(void) { return name()[0] == 'a' ? 0 : 1; }
"#,
    );
    p.write("project.json", &manifest(false));
    let out = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-w5q",
        ],
    );
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        out.status.success(),
        "freestanding check must accept TU-declared sprintf, stderr: {stderr}"
    );
    assert!(
        !stderr.contains("E-C11-DECLARATION"),
        "no declaration error expected: {stderr}"
    );
    assert!(
        !stderr.contains("utiny_sprintf"),
        "no virtual helper may appear: {stderr}"
    );
}

/// TEST-C-FREESTANDING-02: `stdlib=false` VM run — the TU defines its own
/// variadic `sprintf` (no va_start, sound fixed-arity lowering) and the call
/// must bind to THAT definition (writes the format string, returns its
/// length). clang 21.1.8 `-std=gnu11 -O0` returns 0 for the same source.
#[test]
fn freestanding_sprintf_vm_binds_tu_definition() {
    let p = TempProject::new("sprintf-vm");
    let outcome = vm_build(
        &p,
        r#"int sprintf(char *buf, const char *fmt, ...) {
    int n = 0;
    while (fmt[n] != 0) { buf[n] = fmt[n]; n = n + 1; }
    buf[n] = 0;
    return n;
}
int main(void) {
    char buf[8];
    return sprintf(buf, "abcd") == 4 && buf[0] == 'a' && buf[3] == 'd' && buf[4] == 0 ? 0 : 1;
}
"#,
        false,
    );
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    assert_eq!(
        vm_exit_code(exec),
        0,
        "TU-defined sprintf must write and return the length"
    );
}

/// TEST-C-FREESTANDING-03: `stdlib=true` keeps the virtual stdlib shim —
/// `sprintf("%d", 42)` still fills the buffer through `utiny_sprintf_i` and
/// `printf` prints it. Non-regression pin for the hosted profile.
#[test]
fn hosted_sprintf_still_shims() {
    let p = TempProject::new("sprintf-hosted");
    let outcome = vm_build(
        &p,
        r#"#include <stdio.h>
int main(void) {
    char buf[8];
    sprintf(buf, "%d", 42);
    printf("%s\n", buf);
    return 0;
}
"#,
        true,
    );
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    assert_eq!(String::from_utf8(exec.stdout).expect("utf-8"), "42\n");
}

/// TEST-C-FREESTANDING-04: `__builtin_{memset,memcpy,memmove}` bind to the
/// TU's own counting definitions; values are written, the counters prove the
/// TU definitions are the ones called, and the returned pointer equals the
/// first argument (clang 21.1.8 returns 0 for the same source).
#[test]
fn mem_builtins_bind_to_tu_definitions() {
    let p = TempProject::new("mem-vm");
    let outcome = vm_build(
        &p,
        r#"static int memset_calls;
static int memcpy_calls;
static int memmove_calls;
static unsigned long memset_last_n;
void *memset(void *d, int c, unsigned long n) {
    unsigned char *p = d;
    unsigned long i;
    for (i = 0; i < n; i = i + 1) p[i] = (unsigned char)c;
    memset_calls = memset_calls + 1;
    memset_last_n = n;
    return d;
}
void *memcpy(void *d, const void *s, unsigned long n) {
    unsigned char *p = d;
    const unsigned char *q = s;
    unsigned long i;
    for (i = 0; i < n; i = i + 1) p[i] = q[i];
    memcpy_calls = memcpy_calls + 1;
    return d;
}
void *memmove(void *d, const void *s, unsigned long n) {
    unsigned char *p = d;
    const unsigned char *q = s;
    unsigned long i;
    for (i = 0; i < n; i = i + 1) p[i] = q[i];
    memmove_calls = memmove_calls + 1;
    return d;
}
int main(void) {
    unsigned char g[8];
    unsigned char s[4];
    unsigned char t[4];
    void *r;
    s[0] = 1;
    s[1] = 2;
    s[2] = 3;
    s[3] = 4;
    r = __builtin_memset(g, 7, sizeof(g));
    if (r != g) return 1;
    if (g[0] != 7 || g[7] != 7) return 2;
    if (memset_calls != 1 || memset_last_n != 8) return 3;
    __builtin_memcpy(t, s, sizeof(s));
    if (t[0] != 1 || t[3] != 4) return 4;
    if (memcpy_calls != 1) return 5;
    __builtin_memmove(g, s, sizeof(s));
    if (g[0] != 1 || g[3] != 4 || g[4] != 7) return 6;
    if (memmove_calls != 1) return 7;
    return 0;
}
"#,
        false,
    );
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    assert_eq!(
        vm_exit_code(exec),
        0,
        "mem builtins must reach the TU definitions"
    );
}

/// TEST-C-FREESTANDING-05: wrong arity is rejected (`E-C11-CALL-TYPE`, not
/// the old `E-C11-DECLARATION`), and `__builtin_memcmp` binds to a TU-defined
/// `int`-returning `memcmp` (clang 21.1.8 returns 0 for the same source).
#[test]
fn mem_builtin_arity_and_memcmp_int() {
    let p = TempProject::new("mem-arity");
    p.write(
        "main.c",
        r#"static unsigned char g[8];
int main(void) {
    __builtin_memset(g, 0);
    return 0;
}
"#,
    );
    p.write("project.json", &manifest(false));
    let out = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-w5q",
        ],
    );
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        !out.status.success(),
        "wrong arity must be rejected: {stderr}"
    );
    assert!(
        stderr.contains("E-C11-CALL-TYPE"),
        "expected an arity error, got: {stderr}"
    );

    let q = TempProject::new("memcmp-vm");
    let outcome = vm_build(
        &q,
        r#"static int memcmp_calls;
static int memcmp_last_n;
static const unsigned char a[3] = {1, 2, 3};
static const unsigned char b[3] = {1, 2, 4};
static const unsigned char c[3] = {1, 2, 3};
int memcmp(const void *x, const void *y, unsigned long n) {
    const unsigned char *p = x;
    const unsigned char *r = y;
    unsigned long i;
    memcmp_calls = memcmp_calls + 1;
    memcmp_last_n = (int)n;
    for (i = 0; i < n; i = i + 1) {
        if (p[i] != r[i]) return p[i] < r[i] ? -1 : 1;
    }
    return 0;
}
int main(void) {
    if (__builtin_memcmp(a, b, 3) != -1) return 1;
    if (__builtin_memcmp(a, c, 3) != 0) return 2;
    if (memcmp_calls != 2 || memcmp_last_n != 3) return 3;
    return 0;
}
"#,
        false,
    );
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    assert_eq!(
        vm_exit_code(exec),
        0,
        "__builtin_memcmp must return int and reach the TU memcmp"
    );
}

/// TEST-C-FREESTANDING-06: the native `--emit obj` channel keeps `sprintf`
/// (TU prototype, variadic) and `memset` (never declared — builtin prototype)
/// as undefined symbols; no virtual `utiny_*` helper may appear.
#[test]
fn native_obj_leaves_libcalls_undefined() {
    let dir = std::env::temp_dir().join(format!("utiny-w5q-obj-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create obj temp dir");
    fs::write(
        dir.join("tu.c"),
        r#"int sprintf(char *buf, const char *fmt, ...);
int main(void) {
    char buf[16];
    unsigned char g[8];
    sprintf(buf, "abc");
    __builtin_memset(g, 0, sizeof(g));
    return 0;
}
"#,
    )
    .expect("write tu.c");
    fs::write(
        dir.join("project.json"),
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}],"stdlib":false}"#,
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
        "native --emit obj must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let nm = Command::new("nm")
        .args(["-u"])
        .arg(dir.join("utiny.o"))
        .output()
        .expect("run nm");
    assert!(nm.status.success(), "nm -u must succeed");
    let text = String::from_utf8_lossy(&nm.stdout).to_string();
    let symbols: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter_map(|l| l.split(' ').next_back())
        .collect();
    assert!(
        symbols.contains(&"sprintf"),
        "sprintf must stay an undefined external symbol, nm -u: {text}"
    );
    assert!(
        symbols.contains(&"memset"),
        "memset (never declared) must be an undefined external symbol, nm -u: {text}"
    );
    assert!(
        !symbols.iter().any(|s| s.starts_with("utiny_")),
        "no virtual stdlib helper may remain, nm -u: {text}"
    );
}

/// TEST-C-FREESTANDING-01b: a freestanding variadic call with arguments
/// past the declared fixed parameters (`sprintf(buf, "i%d86", level)`, the
/// ww20 shape) is rejected with the existing variadic diagnostic: IR v2
/// cannot carry varargs (ABI-CC-07), and the lowering must not emit IR
/// that fails our own verifier (clang 21.1.8 accepts the shape: known
/// difference recorded in AC-STD-NATIVE-20).
#[test]
fn freestanding_variadic_tail_rejected_soundly() {
    let p = TempProject::new("sprintf-tail");
    p.write(
        "main.c",
        r#"static int level = 6;
int sprintf(char *buf, const char *fmt, ...);
int main(void) {
    char buf[16];
    sprintf(buf, "i%d86", level);
    return 0;
}
"#,
    );
    p.write("project.json", &manifest(false));
    let out = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-w5q",
        ],
    );
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        !out.status.success(),
        "a variadic tail cannot lower to IR v2: {stderr}"
    );
    assert!(
        stderr.contains("E-ABI-VARARGS-UNSUPPORTED"),
        "expected the existing variadic diagnostic, got: {stderr}"
    );
    assert!(
        !stderr.contains("E-IR-TYPE"),
        "must not emit verifier-rejected IR: {stderr}"
    );
    assert!(
        !stderr.contains("utiny_sprintf"),
        "no virtual helper rewrite: {stderr}"
    );
}
