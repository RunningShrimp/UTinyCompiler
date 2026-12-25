//! r19-c1k: restore null checks for GNU asm memory operands.
//!
//! A `"m"` input and an `m`-form output (`=m`/`+m`) address the lvalue object
//! through `lower_addr_of`, which never loads through the pointer, so the
//! value path's null check is skipped. This suite pins:
//! - static `E-CHECK-NULL-DEREF` along the operand's lvalue spine,
//! - the `--safety-checks on` runtime trap emitted before `__asm__`,
//! - byte-identical C under `--safety-checks off` and for non-asm programs on,
//! - the unchanged contract of existing memory-operand shapes.
//!
//! Test IDs: C1K-01..C1K-10.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const TRIPLE: &str = "x86_64-unknown-linux-gnu";
const TRAP_TEXT: &str = "utiny runtime trap: null pointer dereference (E-VM-NULL-DEREF)";
const DEFAULT_BASELINE: &str = "/home/admi/utiny-work/bin/utiny-r19c1j-dbg";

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

fn baseline_bin() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("UTINY_R19C1K_BASELINE") {
        let path = PathBuf::from(value);
        return path.is_file().then_some(path);
    }
    let path = PathBuf::from(DEFAULT_BASELINE);
    path.is_file().then_some(path)
}

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, src: &str) -> Self {
        Self::with_stdlib(tag, src, false)
    }

    fn with_stdlib(tag: &str, src: &str, stdlib: bool) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("utiny-c-asm-null-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp project dir");
        let p = TempProject(dir);
        p.write("tu.c", src);
        p.write(
            "project.json",
            &format!(
                r#"{{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":{stdlib}}}"#
            ),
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

fn run_build_with(bin: &Path, p: &TempProject, cache: &str, extra: &[&str], out: &str) -> Output {
    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--cache-dir",
        cache,
        "--target",
        "native",
        "--target-triple",
        TRIPLE,
        "--backend",
        "c11-emit",
    ];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--out", out]);
    Command::new(bin)
        .current_dir(p.path())
        .args(&args)
        .output()
        .expect("spawn utiny build")
}

fn run_build(p: &TempProject, extra: &[&str], out: &str) -> Output {
    run_build_with(utiny_bin(), p, "cache", extra, out)
}

fn run_prog(cwd: &Path, prog: &str, args: &[&str]) -> Output {
    Command::new(prog)
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn program")
}

fn c11_text(p: &TempProject, safety: &str) -> String {
    let cache = format!("cache-c11-{safety}");
    let out = run_build_with(
        utiny_bin(),
        p,
        &cache,
        &[
            "--emit",
            "c11",
            "--safety-checks",
            safety,
            "--error-format",
            "short",
        ],
        "gen.c",
    );
    assert!(
        out.status.success(),
        "entry-less c11 emit (safety={safety}) must succeed: {}",
        combined(&out)
    );
    fs::read_to_string(p.path().join("gen.c")).expect("read gen.c")
}

fn expect_rejected(tag: &str, src: &str) {
    let p = TempProject::new(tag, src);
    let out = run_build(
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
    let msg = combined(&out);
    assert!(
        !out.status.success(),
        "{tag}: must be rejected, got success: {msg}"
    );
    assert!(
        msg.contains("E-CHECK-NULL-DEREF"),
        "{tag}: expected E-CHECK-NULL-DEREF, got: {msg}"
    );
    assert!(
        !p.path().join("tu.o").exists(),
        "{tag}: a rejected build must not publish an object"
    );
}

fn expect_accepted(tag: &str, src: &str) {
    let p = TempProject::new(tag, src);
    let out = run_build(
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
    let msg = combined(&out);
    assert!(out.status.success(), "{tag}: must build, got: {msg}");
    assert!(
        !msg.contains("E-CHECK-NULL-DEREF"),
        "{tag}: control must not report E-CHECK-NULL-DEREF: {msg}"
    );
    assert!(
        p.path().join("tu.o").exists(),
        "{tag}: accepted build must publish an object"
    );
}

fn check_json_diags(p: &TempProject) -> Vec<serde_json::Value> {
    let out = Command::new(utiny_bin())
        .current_dir(p.path())
        .args([
            "check",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-check",
            "--error-format",
            "json",
        ])
        .output()
        .expect("spawn utiny check");
    assert!(
        !out.status.success(),
        "check must reject the TU: {}",
        combined(&out)
    );
    let mut diags = Vec::new();
    for line in combined(&out).lines() {
        let line = line.trim();
        if line.starts_with('{')
            && let Ok(value) = serde_json::from_str::<serde_json::Value>(line)
        {
            diags.push(value);
        }
    }
    diags
}

fn related_span(diag: &serde_json::Value) -> serde_json::Value {
    diag["spans"]
        .as_array()
        .expect("spans")
        .iter()
        .find(|s| s["is_primary"].as_bool() == Some(false))
        .cloned()
        .expect("diagnostic must carry a related span")
}

fn asm_line<'a>(text: &'a str, needle: &str) -> &'a str {
    text.lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("generated C has no asm line containing {needle}:\n{text}"))
}

fn vreg_after(line: &str, marker: &str) -> String {
    let off = line
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker} in {line}"));
    let tail = &line[off + marker.len()..];
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    assert!(!digits.is_empty(), "no register after {marker} in {line}");
    format!("v{digits}")
}

/// Asserts every `(marker, operand)` pair has its null check in the text
/// before the `__asm__` line, in operand order, in the `emit_load` shape.
fn assert_checks_before_asm(text: &str, needle: &str, markers: &[&str], ctx: &str) {
    let line = asm_line(text, needle);
    let pos = text
        .find(line)
        .unwrap_or_else(|| panic!("{ctx}: asm line offset"));
    let before = &text[..pos];
    let mut last = 0usize;
    for marker in markers {
        let reg = vreg_after(line, marker);
        let check = format!("if (({reg}) == NULL) {{");
        let at = before.rfind(&check).unwrap_or_else(|| {
            panic!("{ctx}: missing null check for {reg} before the asm:\n{text}")
        });
        assert!(
            at >= last,
            "{ctx}: checks must follow operand order before the asm:\n{before}"
        );
        last = at;
        let rest = before[at + check.len()..].trim_start();
        assert!(
            rest.starts_with("utiny_trap(\"null pointer dereference\", \"E-VM-NULL-DEREF\");"),
            "{ctx}: null check for {reg} must trap in the emit_load shape:\n{before}"
        );
    }
}

fn clang_reference(p: &TempProject, src: &str) -> (i32, Vec<u8>) {
    p.write("ref.c", src);
    let cc = run_prog(
        p.path(),
        "clang",
        &[
            "-std=gnu11",
            "-O0",
            "-fno-strict-aliasing",
            "-fwrapv",
            "ref.c",
            "-o",
            "ref.bin",
        ],
    );
    assert!(
        cc.status.success(),
        "clang reference must compile:\n{}",
        combined(&cc)
    );
    let run = run_prog(p.path(), "./ref.bin", &[]);
    assert!(
        run.stderr.is_empty(),
        "clang reference stderr must be empty: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    (run.status.code().unwrap_or(-1), run.stdout)
}

fn exe_out_name(tag: &str, safety: &str, cc_arg: &str, opt: u8) -> String {
    let opt_tag = cc_arg.trim_start_matches('-');
    format!("utiny-{tag}-{safety}-{opt_tag}-{opt}.bin")
}

fn build_exe_and_run(
    p: &TempProject,
    tag: &str,
    safety: &str,
    cc_arg: &str,
    opt: u8,
) -> (i32, Vec<u8>, Vec<u8>) {
    let opt_tag = cc_arg.trim_start_matches('-');
    let cache = format!("cache-{tag}-{safety}-{opt_tag}-{opt}");
    let out_name = exe_out_name(tag, safety, cc_arg, opt);
    let opt_s = opt.to_string();
    let out = Command::new(utiny_bin())
        .current_dir(p.path())
        .args([
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            cache.as_str(),
            "--target",
            "native",
            "--target-triple",
            TRIPLE,
            "--backend",
            "c11-emit",
            "--emit",
            "exe",
            "--cc-arg",
            cc_arg,
            "--opt-level",
            opt_s.as_str(),
            "--safety-checks",
            safety,
            "--error-format",
            "short",
            "--out",
            out_name.as_str(),
        ])
        .output()
        .expect("spawn utiny build");
    assert!(
        out.status.success(),
        "{tag}: native exe build (safety={safety}, cc={cc_arg}, opt={opt}) failed:\n{}",
        combined(&out)
    );
    let run = run_prog(p.path(), &format!("./{out_name}"), &[]);
    (run.status.code().unwrap_or(-1), run.stdout, run.stderr)
}

/// C1K-01: every null lvalue-spine shape used as an asm memory operand is
/// rejected with E-CHECK-NULL-DEREF and publishes no object.
#[test]
fn c1k_01_null_lvalue_spine_asm_memory_operands_report_e_check_null_deref() {
    let cases: [(&str, &str); 11] = [
        (
            "scalar-input",
            r#"int f(void) { int *p = 0; int got = 0; __asm__ __volatile__("mov %1, %0" : "=r"(got) : "m"(*p)); return got; }"#,
        ),
        (
            "cast-zero-input",
            r#"int f(void) { unsigned got = 0; __asm__ __volatile__("mov %1, %0" : "=r"(got) : "m"(*(unsigned *)0)); return (int)got; }"#,
        ),
        (
            "null-macro-input",
            r#"int f(void) { int got = 0; __asm__ __volatile__("mov %1, %0" : "=r"(got) : "m"(*NULL)); return got; }"#,
        ),
        (
            "out-m",
            r#"int f(void) { int *p = 0; __asm__ __volatile__("movl $1, %0" : "=m"(*p)); return 0; }"#,
        ),
        (
            "plus-m",
            r#"int f(void) { int *p = 0; __asm__ __volatile__("movl $1, %0" : "+m"(*p)); return 0; }"#,
        ),
        (
            "index",
            r#"int f(int i) { int *p = 0; int got = 0; __asm__ __volatile__("mov %1, %0" : "=r"(got) : "m"(p[i])); return got; }"#,
        ),
        (
            "arrow",
            r#"struct S { int f; }; int g(void) { struct S *p = 0; int got = 0; __asm__ __volatile__("mov %1, %0" : "=r"(got) : "m"(p->f)); return got; }"#,
        ),
        (
            "arrow-array",
            r#"struct S { int arr[3]; }; int g(void) { struct S *p = 0; int got = 0; __asm__ __volatile__("mov %1, %0" : "=r"(got) : "m"(p->arr[1])); return got; }"#,
        ),
        (
            "index-field",
            r#"struct S { int f; }; int g(int i) { struct S *p = 0; int got = 0; __asm__ __volatile__("mov %1, %0" : "=r"(got) : "m"(p[i].f)); return got; }"#,
        ),
        (
            "arrow-nested-array",
            r#"struct S { int arr[3]; }; struct T { struct S s; }; int g(void) { struct T *q = 0; int got = 0; __asm__ __volatile__("mov %1, %0" : "=r"(got) : "m"(q->s.arr[0])); return got; }"#,
        ),
        (
            "aggregate-input",
            r#"struct S { int a; int b; }; int g(void) { struct S *ps = 0; int got = 0; __asm__ __volatile__("movl %1, %0" : "=r"(got) : "m"(*ps)); return got; }"#,
        ),
    ];
    for (tag, src) in cases {
        expect_rejected(tag, src);
    }
}

/// C1K-02: the asm null diagnostic has the same code, message and related
/// span ("pointer initialized to null here") as a plain `*p` read on the same
/// declaration.
#[test]
fn c1k_02_asm_null_diagnostic_matches_plain_read_shape() {
    let src = r#"int probe(void) {
    int *p = 0;
    __asm__ __volatile__("nop" : : "m"(*p));
    int v = *p;
    return v;
}
"#;
    let p = TempProject::new("null-shape", src);
    let diags = check_json_diags(&p);
    let nulls: Vec<&serde_json::Value> = diags
        .iter()
        .filter(|d| d["code"].as_str() == Some("E-CHECK-NULL-DEREF"))
        .collect();
    assert_eq!(
        nulls.len(),
        2,
        "expected one asm and one value-read diagnostic, got: {nulls:#?}"
    );
    let mut asm_diag: Option<&serde_json::Value> = None;
    let mut read_diag: Option<&serde_json::Value> = None;
    for diag in &nulls {
        let spans = diag["spans"].as_array().expect("spans");
        let text = spans
            .iter()
            .find(|s| s["is_primary"].as_bool() == Some(true))
            .and_then(|s| s["text"].as_str())
            .unwrap_or_default();
        if text.contains(r#""m"(*p)"#) {
            asm_diag = Some(diag);
        } else if text.contains("int v = *p;") {
            read_diag = Some(diag);
        }
    }
    let asm_diag = asm_diag.expect("asm memory operand must report E-CHECK-NULL-DEREF");
    let read_diag = read_diag.expect("plain *p read must report E-CHECK-NULL-DEREF");
    assert_eq!(asm_diag["message"], read_diag["message"], "messages differ");
    let asm_related = related_span(asm_diag);
    let read_related = related_span(read_diag);
    assert_eq!(
        asm_related["label"], "pointer initialized to null here",
        "related span label: {asm_related:?}"
    );
    assert_eq!(
        asm_related, read_related,
        "asm and plain read must carry the same related span"
    );
}

/// C1K-03: non-deref or non-null memory operands stay accepted (no
/// E-CHECK-NULL-DEREF).
#[test]
fn c1k_03_non_null_and_non_deref_memory_operand_controls_build() {
    let cases: [(&str, &str); 4] = [
        (
            "local",
            r#"int f(void) { int x = 1; int got = 0; __asm__ __volatile__("mov %1, %0" : "=r"(got) : "m"(x)); return got; }"#,
        ),
        (
            "array-element",
            r#"int f(void) { int arr[3] = {1, 2, 3}; int got = 0; __asm__ __volatile__("movl %1, %0" : "=r"(got) : "m"(arr[1])); return got; }"#,
        ),
        (
            "non-null-address",
            r#"int f(void) { unsigned got = 0; __asm__ __volatile__("mov %1, %0" : "=r"(got) : "m"(*(unsigned *)0x1000)); return (int)got; }"#,
        ),
        (
            "generic-local",
            r#"int f(void) { int y = 5, z = 6; unsigned long a = 0; __asm__ __volatile__("leaq %1, %0" : "=r"(a) : "m"(_Generic(y, int: z))); return (int)(a == (unsigned long)&z); }"#,
        ),
    ];
    for (tag, src) in cases {
        expect_accepted(tag, src);
    }
}

/// C1K-04: with `--safety-checks on`, a null pointer behind an asm memory
/// operand traps before the asm executes, in the same shape as a plain `*p`
/// read. Array elements use index 0: a null base plus a non-zero index forms
/// a non-null computed address, so the operand-address check (`vN == NULL`)
/// cannot fire for a non-zero offset (the same reason a plain `p[1]` read
/// does not trap); the non-zero offset is covered by the static spine check.
#[test]
fn c1k_04_null_pointer_asm_memory_operands_trap_at_runtime() {
    let control_src = r#"int f(int *p) { return *p; }
int main(void) { return f(0); }
"#;
    let control_proj = TempProject::new("c1k-trap-control", control_src);
    let (control_code, control_stdout, control_stderr) =
        build_exe_and_run(&control_proj, "control", "on", "-O0", 0);
    assert_eq!(control_code, 1, "plain *p null read must trap with exit 1");
    assert!(control_stdout.is_empty(), "trap stdout must be empty");
    assert!(
        String::from_utf8_lossy(&control_stderr).contains(TRAP_TEXT),
        "control trap stderr: {}",
        String::from_utf8_lossy(&control_stderr)
    );

    let cases: [(&str, &str); 6] = [
        (
            "scalar",
            r#"int f(int *p) { int got = 0; __asm__ __volatile__("movl %1, %0" : "=r"(got) : "m"(*p)); return got; }
int main(void) { return f(0); }
"#,
        ),
        (
            "struct",
            r#"struct S { int a; int b; };
int f(struct S *p) { int got = 0; __asm__ __volatile__("movl %1, %0" : "=r"(got) : "m"(*p)); return got; }
int main(void) { return f(0); }
"#,
        ),
        (
            "array-zero",
            r#"int f(int *p) { int got = 0; __asm__ __volatile__("movl %1, %0" : "=r"(got) : "m"(p[0])); return got; }
int main(void) { return f(0); }
"#,
        ),
        (
            "struct-array-zero",
            r#"struct S { int arr[2]; int z; };
int f(struct S *p) { int got = 0; __asm__ __volatile__("movl %1, %0" : "=r"(got) : "m"(p->arr[0])); return got; }
int main(void) { return f(0); }
"#,
        ),
        (
            "out-m",
            r#"int f(int *p) { __asm__ __volatile__("movl $1, %0" : "=m"(*p)); return 0; }
int main(void) { return f(0); }
"#,
        ),
        (
            "plus-m",
            r#"int f(int *p) { __asm__ __volatile__("addl $1, %0" : "+m"(*p)); return 0; }
int main(void) { return f(0); }
"#,
        ),
    ];
    for (tag, src) in cases {
        let p = TempProject::new(tag, src);
        let (code, stdout, stderr) = build_exe_and_run(&p, tag, "on", "-O0", 0);
        assert_eq!(
            code,
            1,
            "{tag}: null asm memory operand must trap with exit 1; stderr={}",
            String::from_utf8_lossy(&stderr)
        );
        assert_eq!(
            stderr, control_stderr,
            "{tag}: trap stderr must match the plain *p trap"
        );
        assert_eq!(
            stdout, control_stdout,
            "{tag}: trap stdout must match the plain *p trap"
        );
    }
}

/// C1K-05: the generated checks sit before the `__asm__` statement, so the
/// trap fires before any template side effect can run.
#[test]
fn c1k_05_null_checks_precede_the_asm_statement() {
    let src = r#"int f(int *p, int *out) {
    __asm__ __volatile__("movl $119, %0" : "=m"(*out) : "m"(*p));
    return 0;
}
"#;
    let p = TempProject::new("c1k-before-asm", src);
    let text = c11_text(&p, "on");
    assert_checks_before_asm(
        &text,
        "movl $119, %0",
        &[r#""=m"(*(int32_t *)v"#, r#""m"(*(int32_t *)v"#],
        "c1k-05",
    );
}

/// C1K-06: `--safety-checks off` emits no null-deref trap for asm memory
/// operands, while `on` does.
#[test]
fn c1k_06_safety_off_emits_no_null_trap_for_asm_memory_operands() {
    let cases: [(&str, &str); 2] = [
        (
            "input",
            r#"int f(int *p) { int got = 0; __asm__ __volatile__("movl %1, %0" : "=r"(got) : "m"(*p)); return got; }
"#,
        ),
        (
            "output",
            r#"int f(int *p) { __asm__ __volatile__("movl $1, %0" : "=m"(*p)); return 0; }
"#,
        ),
    ];
    for (tag, src) in cases {
        let p = TempProject::new(tag, src);
        let off = c11_text(&p, "off");
        assert!(
            !off.contains("utiny_trap"),
            "{tag}: safety off must emit no trap:\n{off}"
        );
        assert!(
            off.contains("__asm__"),
            "{tag}: safety off must still emit the asm:\n{off}"
        );
        let on = c11_text(&p, "on");
        assert!(
            on.contains("utiny_trap(\"null pointer dereference\", \"E-VM-NULL-DEREF\")"),
            "{tag}: safety on must emit the null trap:\n{on}"
        );
    }
}

/// C1K-07: generated C is byte-identical to the starting binary under
/// `--safety-checks off` for asm memory operands and under `--safety-checks
/// on` for programs without asm. The byte comparison runs on the hosted
/// manifest (`stdlib=true`): the byte-identical promise holds only on the
/// hosted channel, while `stdlib=false` entry-less text is the freestanding
/// lane (r19-c3) and changes with later cards.
#[test]
fn c1k_07_generated_c_is_byte_identical_to_the_starting_binary() {
    let Some(base) = baseline_bin() else {
        eprintln!("c1k_07: starting binary not found; byte comparison skipped");
        return;
    };
    let asm_src = r#"struct S { unsigned int a; unsigned int b; };
int scalar_m(int *p) { int got = 0; __asm__ __volatile__("movl %1, %0" : "=r"(got) : "m"(*p)); return got; }
void struct_plus_m(struct S *s) { __asm__ __volatile__("addl $1, %[out]" : [out] "+m"(*s) : : "memory"); }
int array_m(void) { int arr[3] = {1, 2, 3}; int got = 0; __asm__ __volatile__("movl %1, %0" : "=r"(got) : "m"(arr)); return got; }
int multi_named(int *p, int *q) { int got = 0; __asm__ __volatile__("movl %[in], %[t]\n\taddl $1, %[t]" : [t] "=r"(got), [out] "+m"(*q) : [in] "m"(*p) : "memory"); return got; }
"#;
    let plain_src = r#"int deref(int *p) { return *p; }
int div3(int x) { return x / 3; }
int subscripts(int *p) { return p[1] + p[2]; }
"#;
    let cases: [(&str, &str, &str, bool); 2] = [
        ("asm-off", "off", asm_src, false),
        ("plain-on", "on", plain_src, true),
    ];
    for (tag, safety, src, stderr_empty) in cases {
        // Byte-identical output to the starting binary is only promised on the
        // hosted channel (stdlib=true); `stdlib=false` entry-less text is the
        // freestanding lane and changes with later cards.
        let p = TempProject::with_stdlib(tag, src, true);
        let extra = [
            "--emit",
            "c11",
            "--safety-checks",
            safety,
            "--error-format",
            "short",
        ];
        let new_cache = format!("cache-new-{tag}");
        let base_cache = format!("cache-base-{tag}");
        let new_out = run_build_with(utiny_bin(), &p, &new_cache, &extra, "new.c");
        let base_out = run_build_with(&base, &p, &base_cache, &extra, "base.c");
        assert!(
            new_out.status.success(),
            "{tag}: new binary c11 emit failed: {}",
            combined(&new_out)
        );
        assert!(
            base_out.status.success(),
            "{tag}: starting binary c11 emit failed: {}",
            combined(&base_out)
        );
        if stderr_empty {
            assert!(
                new_out.stderr.is_empty(),
                "{tag}: new binary stderr must be empty: {}",
                String::from_utf8_lossy(&new_out.stderr)
            );
            assert!(
                base_out.stderr.is_empty(),
                "{tag}: starting binary stderr must be empty: {}",
                String::from_utf8_lossy(&base_out.stderr)
            );
        }
        let new_text = fs::read(p.path().join("new.c")).expect("read new.c");
        let base_text = fs::read(p.path().join("base.c")).expect("read base.c");
        assert_eq!(
            new_text, base_text,
            "{tag}: generated C must be byte-identical to the starting binary"
        );
    }
}

/// C1K-08: a local `"m"` operand gets a check under `--safety-checks on` that
/// never fires; the program matches clang.
#[test]
fn c1k_08_local_m_operand_gets_check_that_never_fires_and_matches_clang() {
    let src = r#"int main(void) {
    int x = 0x1234;
    int out = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(out) : "m"(x));
    __asm__ __volatile__("movl $0x5678, %0" : : "m"(x));
    return (out == 0x1234 && x == 0x5678) ? 0 : 1;
}
"#;
    let p = TempProject::new("c1k-local-m", src);
    let text = c11_text(&p, "on");
    assert_checks_before_asm(
        &text,
        "movl %1, %0",
        &[r#""=r"(*(int32_t *)v"#, r#""m"(*(int32_t *)v"#],
        "c1k-08 first asm",
    );
    assert_checks_before_asm(
        &text,
        "movl $0x5678, %0",
        &[r#""m"(*(int32_t *)v"#],
        "c1k-08 second asm",
    );
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang reference exit code");
    assert!(ref_stdout.is_empty(), "clang reference stdout");
    let (code, stdout, stderr) = build_exe_and_run(&p, "local-m", "on", "-O0", 0);
    assert!(
        stderr.is_empty(),
        "local m program stderr must be empty: {}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(code, ref_code, "local m exit code");
    assert_eq!(stdout, ref_stdout, "local m stdout");
}

/// C1K-09: the main local-m shape matches clang across `--safety-checks
/// off/on`, `--cc-arg -O0/-O2` and `--opt-level 0..3` with empty stderr.
#[test]
fn c1k_09_safety_cc_opt_matrix_matches_clang_with_empty_stderr() {
    let src = r#"int main(void) {
    int x = 0x1234;
    int out = 0;
    int y = 5;
    __asm__ __volatile__("movl %1, %0" : "=r"(out) : "m"(x));
    __asm__ __volatile__("movl $0x5678, %0" : : "m"(x));
    __asm__ __volatile__("addl $2, %0" : "+m"(y));
    return (out == 0x1234 && x == 0x5678 && y == 7) ? 0 : 1;
}
"#;
    let p = TempProject::new("c1k-matrix", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang matrix exit code");
    assert!(ref_stdout.is_empty(), "clang matrix stdout");
    for safety in ["off", "on"] {
        for cc_arg in ["-O0", "-O2"] {
            for opt in 0u8..=3 {
                let (code, stdout, stderr) = build_exe_and_run(&p, "matrix", safety, cc_arg, opt);
                assert!(
                    stderr.is_empty(),
                    "matrix stderr must be empty (safety={safety}, cc={cc_arg}, opt={opt}): {}",
                    String::from_utf8_lossy(&stderr)
                );
                assert_eq!(
                    stdout, ref_stdout,
                    "matrix stdout differs (safety={safety}, cc={cc_arg}, opt={opt})"
                );
                assert_eq!(
                    code, ref_code,
                    "matrix exit code differs (safety={safety}, cc={cc_arg}, opt={opt})"
                );
            }
        }
    }
}

/// C1K-10: an entry-less `--emit obj` object with asm memory operands links
/// and runs under both safety settings, and `--jobs 4` object bytes equal
/// `--full --jobs 1`.
#[test]
fn c1k_10_entryless_object_links_runs_and_jobs_parity_off_and_on() {
    let src = r#"unsigned int c1k_read_obj(unsigned int *p)
{
    unsigned int out = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(out) : "m"(*p));
    return out;
}

void c1k_write_obj(unsigned int *p)
{
    __asm__ __volatile__("movl $0x55667788, %0" : : "m"(*p));
}
"#;
    let p = TempProject::new("c1k-obj", src);
    p.write(
        "driver.c",
        r#"#include <stdio.h>
extern unsigned int c1k_read_obj(unsigned int *p);
extern void c1k_write_obj(unsigned int *p);
int main(void) {
    unsigned int x = 0x11223344u;
    if (c1k_read_obj(&x) != 0x11223344u) return 11;
    c1k_write_obj(&x);
    if (x != 0x55667788u) return 12;
    printf("%x\n", x);
    return 0;
}
"#,
    );
    for safety in ["off", "on"] {
        let jobs4_name = format!("jobs4-{safety}.o");
        let full_name = format!("full1-{safety}.o");
        let j4_cache = format!("cache-j4-{safety}");
        let full_cache = format!("cache-full-{safety}");
        let j4 = run_build_with(
            utiny_bin(),
            &p,
            &j4_cache,
            &[
                "--emit",
                "obj",
                "--safety-checks",
                safety,
                "--cc-arg",
                "-O0",
                "--jobs",
                "4",
            ],
            &jobs4_name,
        );
        assert!(
            j4.status.success(),
            "safety={safety}: --emit obj --jobs 4 must succeed: {}",
            combined(&j4)
        );
        let full = run_build_with(
            utiny_bin(),
            &p,
            &full_cache,
            &[
                "--emit",
                "obj",
                "--safety-checks",
                safety,
                "--cc-arg",
                "-O0",
                "--full",
                "--jobs",
                "1",
            ],
            &full_name,
        );
        assert!(
            full.status.success(),
            "safety={safety}: --emit obj --full --jobs 1 must succeed: {}",
            combined(&full)
        );
        let j4_bytes = fs::read(p.path().join(&jobs4_name)).expect("read jobs4 object");
        let full_bytes = fs::read(p.path().join(&full_name)).expect("read full1 object");
        assert!(
            j4_bytes.starts_with(b"\x7fELF"),
            "safety={safety}: --emit obj must publish an ELF object"
        );
        assert_eq!(
            j4_bytes, full_bytes,
            "safety={safety}: --jobs 4 object bytes must equal --full --jobs 1"
        );
        let linked_name = format!("linked-{safety}.bin");
        let link_args = [
            "-std=gnu11",
            "-O0",
            "driver.c",
            jobs4_name.as_str(),
            "-o",
            linked_name.as_str(),
        ];
        let link = run_prog(p.path(), "clang", &link_args);
        assert!(
            link.status.success(),
            "safety={safety}: clang must link the driver with the emitted object:\n{}",
            combined(&link)
        );
        let run = run_prog(p.path(), &format!("./{linked_name}"), &[]);
        assert!(
            run.stderr.is_empty(),
            "safety={safety}: linked driver stderr must be empty: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(
            run.status.success(),
            "safety={safety}: linked driver must exit 0, got {:?}:\n{}",
            run.status.code(),
            String::from_utf8_lossy(&run.stdout)
        );
        assert_eq!(
            run.stdout, b"55667788\n",
            "safety={safety}: linked driver must observe the template store"
        );
    }
}
