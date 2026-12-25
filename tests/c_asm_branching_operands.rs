//! r19-c1j1: asm operand expressions that can branch (`?:`, `&&`, `||`,
//! statement expressions, subscripts with branching indices) must not lose
//! earlier operand values when the branch terminator ends the current block.
//! The lowering spills pending operand values to temporaries before such an
//! operand and reloads them in operand order, so `AsmAt` sees the same stack
//! as for a non-branching operand list.
//! Test IDs: C1J1-01..08.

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
            "utiny-c-asm-branch-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp project dir");
        let p = TempProject(dir);
        p.write("tu.c", src);
        p.write(
            "project.json",
            r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":true}"#,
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

fn run_prog(cwd: &Path, prog: &str, args: &[&str]) -> Output {
    Command::new(prog)
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn program")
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

fn utiny_exe(
    p: &TempProject,
    tag: &str,
    safety: &str,
    cc_arg: &str,
    opt_level: u8,
) -> (i32, Vec<u8>) {
    let opt_tag = cc_arg.trim_start_matches('-');
    let cache = format!("cache-{tag}-{safety}-{opt_tag}-{opt_level}");
    let out_name = format!("utiny-{tag}-{safety}-{opt_tag}-{opt_level}.bin");
    let opt = opt_level.to_string();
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
            opt.as_str(),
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
        "{tag}: utiny native exe build (safety={safety}, cc={cc_arg}, opt={opt_level}) failed:\n{}",
        combined(&out)
    );
    let run = run_prog(p.path(), &format!("./{out_name}"), &[]);
    assert!(
        run.stderr.is_empty(),
        "{tag}: utiny program stderr must be empty (safety={safety}, cc={cc_arg}, opt={opt_level}): {}",
        String::from_utf8_lossy(&run.stderr)
    );
    (run.status.code().unwrap_or(-1), run.stdout)
}

fn assert_runtime_matches_clang(tag: &str, src: &str) {
    let p = TempProject::new(tag, src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    for safety in ["off", "on"] {
        let (code, stdout) = utiny_exe(&p, tag, safety, "-O0", 0);
        assert_eq!(
            stdout,
            ref_stdout,
            "{tag}: utiny stdout (safety={safety}) differs from clang -std=gnu11\nref={:?}\nutiny={:?}",
            String::from_utf8_lossy(&ref_stdout),
            String::from_utf8_lossy(&stdout)
        );
        assert_eq!(code, ref_code, "{tag}: exit code differs (safety={safety})");
    }
}

fn c11_text(tag: &str, src: &str) -> (TempProject, String) {
    let p = TempProject::new(tag, src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"#,
    );
    let out = run_build(&p, &["--emit", "c11", "--error-format", "short"], "gen.c");
    assert!(
        out.status.success(),
        "{tag}: entry-less c11 emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    (p, text)
}

/// C1J1-01: a register output followed by a `?:` input (the first row of the
/// field report) must compile and match clang for both condition values.
#[test]
fn c1j1_01_output_plus_ternary_input_matches_clang() {
    let src = r#"#include <stdio.h>
int main(void) {
    int c1 = 1, c0 = 0, a = 11, b = 22;
    int o1 = 0, o2 = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(o1) : "r"(c1 ? a : b));
    __asm__ __volatile__("movl %1, %0" : "=r"(o2) : "r"(c0 ? a : b));
    printf("%d %d\n", o1, o2);
    return 0;
}
"#;
    let p = TempProject::new("out-ternary", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang output+ternary exit code");
    assert_eq!(ref_stdout, b"11 22\n", "clang output+ternary output");
    assert_runtime_matches_clang("out-ternary", src);
}

/// C1J1-02: `?:` in the first, second and third input position with one and
/// two earlier inputs, plus named operands.
#[test]
fn c1j1_02_ternary_in_each_input_position_and_named_operands_match_clang() {
    let src = r#"#include <stdio.h>
int main(void) {
    int c = 1, a = 5, b = 9;
    int r1 = 0, r2 = 0, r3 = 0, r4 = 0;
    __asm__ __volatile__("movl %2, %0" : "=r"(r1) : "r"(c ? a : b), "r"(a));
    __asm__ __volatile__("movl %2, %0" : "=r"(r2) : "r"(a), "r"(c ? a : b));
    __asm__ __volatile__("movl %3, %0" : "=r"(r3) : "r"(a), "r"(b), "r"(c ? a : b));
    __asm__ __volatile__("movl %[sel], %[out]" : [out] "=r"(r4) : [x] "r"(a), [sel] "r"(c ? a : b));
    printf("%d %d %d %d\n", r1, r2, r3, r4);
    return 0;
}
"#;
    let p = TempProject::new("positions", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang positions exit code");
    assert_eq!(ref_stdout, b"5 5 5 5\n", "clang positions output");
    assert_runtime_matches_clang("positions", src);
}

/// C1J1-03: `&&` and `||` inputs after an earlier operand.
#[test]
fn c1j1_03_short_circuit_inputs_match_clang() {
    let src = r#"#include <stdio.h>
int main(void) {
    int c = 2, a = 1, b = 0;
    int r1 = -1, r2 = -1;
    __asm__ __volatile__("movl %2, %0" : "=r"(r1) : "r"(a), "r"(a && c));
    __asm__ __volatile__("movl %2, %0" : "=r"(r2) : "r"(a), "r"(b || c));
    printf("%d %d\n", r1, r2);
    return 0;
}
"#;
    let p = TempProject::new("logical", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang logical exit code");
    assert_eq!(ref_stdout, b"1 1\n", "clang logical output");
    assert_runtime_matches_clang("logical", src);
}

/// C1J1-04: memory operands with a branching pointer choice, a subscript
/// whose index branches (value and `m` forms) and a statement expression with
/// control flow.
#[test]
fn c1j1_04_m_inputs_index_and_statement_expression_match_clang() {
    let src = r#"#include <stdio.h>
int main(void) {
    int c = 1;
    int x = 0x1111;
    int pv = 0x2222, qv = 0x3333;
    int *p = &pv, *q = &qv;
    int arr[3] = {0x44, 0x55, 0x66};
    int o1 = 0, o2 = 0, o3 = 0, o4 = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(o1) : "m"(x), "m"(*(c ? p : q)));
    __asm__ __volatile__("movl %2, %0" : "=r"(o2) : "r"(x), "r"(arr[c ? 1 : 2]));
    __asm__ __volatile__("movl %1, %0" : "=r"(o3) : "m"(arr[c ? 1 : 2]));
    __asm__ __volatile__("movl %1, %0" : "=r"(o4) : "r"(({ int t = x; if (t > 0) t += 1; else t = -t; while (t > 0x9999) t--; t; })));
    printf("%x %x %x %x\n", o1, o2, o3, o4);
    return 0;
}
"#;
    let p = TempProject::new("m-index-stmt", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang m/index/stmt exit code");
    assert_eq!(
        ref_stdout, b"1111 55 55 1112\n",
        "clang m/index/stmt output"
    );
    assert_runtime_matches_clang("m-index-stmt", src);
}

/// C1J1-05: a struct `+m` output with a `?:` input, a `long` ternary result
/// (mixed int/long arms) and a pointer/null-pointer-constant ternary.
#[test]
fn c1j1_05_struct_output_and_mixed_type_ternary_match_clang() {
    let src = r#"#include <stdio.h>
struct S { int a; int b; };
int main(void) {
    int c = 1, a = 7, b = 9;
    long bl = 1234567890123L;
    long lo = 0;
    int *pv = &a;
    unsigned long got = 0;
    struct S s = {1, 2};
    __asm__ __volatile__("movl $0x1234, %0" : "+m"(s) : "r"(c ? a : b));
    __asm__ __volatile__("movq %1, %0" : "=r"(lo) : "r"(c ? (long)a : bl));
    __asm__ __volatile__("movq %1, %0" : "=r"(got) : "r"(c ? pv : (int *)0));
    printf("%d %d %ld %d\n", s.a, s.b, lo, got == (unsigned long)pv);
    return 0;
}
"#;
    let p = TempProject::new("struct-mixed", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang struct/mixed exit code");
    assert_eq!(ref_stdout, b"4660 2 7 1\n", "clang struct/mixed output");
    assert_runtime_matches_clang("struct-mixed", src);
}

/// C1J1-06: every operand expression is evaluated exactly once (branch taken
/// and not taken); evaluation order between operands is not asserted.
#[test]
fn c1j1_06_each_operand_evaluated_once() {
    let src = r#"#include <stdio.h>
static int condf(int *cc) { (*cc)++; return 1; }
static int af(int *ca) { (*ca)++; return 3; }
static int bf(int *cb) { (*cb)++; return 4; }
static int *pf(int *cp, int *pv) { (*cp)++; return pv; }
static int *qf(int *cq, int *qv) { (*cq)++; return qv; }
static int cond0(int *cc0) { (*cc0)++; return 0; }
static int af0(int *ca0) { (*ca0)++; return 5; }
static int bf0(int *cb0) { (*cb0)++; return 6; }
static int *pf0(int *cp0, int *pv) { (*cp0)++; return pv; }
static int *qf0(int *cq0, int *qv) { (*cq0)++; return qv; }
int main(void) {
    int cc = 0, ca = 0, cb = 0, cp = 0, cq = 0;
    int cc0 = 0, ca0 = 0, cb0 = 0, cp0 = 0, cq0 = 0;
    int pv = 21, qv = 22;
    int o1 = 0, o2 = 0, o3 = 0, o4 = 0, o5 = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(o1) : "r"(condf(&cc) ? af(&ca) : bf(&cb)));
    __asm__ __volatile__("movl %2, %0" : "=r"(o2) : "r"(af(&ca)), "r"(condf(&cc) ? af(&ca) : bf(&cb)));
    __asm__ __volatile__("movl %1, %0" : "=r"(o3) : "m"(*(condf(&cc) ? pf(&cp, &pv) : qf(&cq, &qv))));
    __asm__ __volatile__("movl %1, %0" : "=r"(o4) : "r"(cond0(&cc0) ? af0(&ca0) : bf0(&cb0)));
    __asm__ __volatile__("movl %1, %0" : "=r"(o5) : "m"(*(cond0(&cc0) ? pf0(&cp0, &pv) : qf0(&cq0, &qv))));
    int ok = o1 == 3 && o2 == 3 && o3 == 21 && cc == 3 && ca == 3 && cb == 0
        && cp == 1 && cq == 0 && o4 == 6 && o5 == 22 && cc0 == 2 && ca0 == 0
        && cb0 == 1 && cp0 == 0 && cq0 == 1;
    printf("%d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d\n",
        ok, o1, o2, o3, o4, o5, cc, ca, cb, cp, cq, cc0, ca0, cb0, cp0, cq0);
    return 0;
}
"#;
    let p = TempProject::new("once", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang once exit code");
    assert_eq!(
        ref_stdout, b"1 3 3 21 6 22 3 3 0 1 0 2 0 1 0 1\n",
        "clang once output"
    );
    assert_runtime_matches_clang("once", src);
}

/// C1J1-07: the main branching-operand shapes across `--safety-checks
/// off/on`, `--cc-arg -O0/-O2` and `--opt-level 0..3` all match clang and
/// keep stderr empty.
#[test]
fn c1j1_07_branching_operand_matrix_matches_clang() {
    let src = r#"#include <stdio.h>
struct S { int a; int b; };
int main(void) {
    int c = 1, a = 11, b = 22, x = 33;
    int o1 = 0, o2 = 0, o3 = 0, o4 = 0;
    int pv = 55, qv = 66;
    int *p = &pv, *q = &qv;
    int arr[3] = {7, 8, 9};
    struct S s = {1, 2};
    __asm__ __volatile__("movl %1, %0" : "=r"(o1) : "r"(c ? a : b));
    __asm__ __volatile__("movl %2, %0" : "=r"(o2) : "r"(x), "r"(c ? a : b));
    __asm__ __volatile__("movl %1, %0" : "=r"(o3) : "m"(x), "m"(*(c ? p : q)));
    __asm__ __volatile__("movl %1, %0" : "=r"(o4) : "r"(arr[c ? 1 : 2]));
    __asm__ __volatile__("movl $0x77, %0" : "+m"(s) : "r"(c ? a : b));
    printf("%d %d %d %d %d %d\n", o1, o2, o3, o4, s.a, s.b);
    return 0;
}
"#;
    let p = TempProject::new("matrix", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang matrix exit code");
    assert_eq!(ref_stdout, b"11 11 33 8 119 2\n", "clang matrix output");
    for safety in ["off", "on"] {
        for cc_arg in ["-O0", "-O2"] {
            for opt in 0u8..=3 {
                let (code, stdout) = utiny_exe(&p, "matrix", safety, cc_arg, opt);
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

/// C1J1-08: an entry-less `--emit obj` object whose functions have branching
/// asm operands links with a clang driver and runs; `--jobs 4` object bytes
/// equal `--full --jobs 1`.
#[test]
fn c1j1_08_entryless_branching_object_links_runs_and_jobs_parity() {
    let src = r#"unsigned int c1j1_sel(unsigned int c, unsigned int a, unsigned int b)
{
    unsigned int out = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(out) : "r"(c ? a : b));
    return out;
}

unsigned int c1j1_second(unsigned int c, unsigned int a, unsigned int b)
{
    unsigned int out = 0;
    __asm__ __volatile__("movl %2, %0" : "=r"(out) : "r"(a), "r"(c ? a : b));
    return out;
}
"#;
    let p = TempProject::new("obj-link", src);
    let j4 = run_build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cc-arg",
            "-O0",
            "--jobs",
            "4",
        ],
        "jobs4.o",
    );
    assert!(
        j4.status.success(),
        "entry-less --emit obj --jobs 4 must succeed: {}",
        combined(&j4)
    );
    let full = run_build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cc-arg",
            "-O0",
            "--full",
            "--jobs",
            "1",
        ],
        "full1.o",
    );
    assert!(
        full.status.success(),
        "entry-less --emit obj --full --jobs 1 must succeed: {}",
        combined(&full)
    );
    let j4_bytes = fs::read(p.path().join("jobs4.o")).expect("read jobs4.o");
    let full_bytes = fs::read(p.path().join("full1.o")).expect("read full1.o");
    assert!(
        j4_bytes.starts_with(b"\x7fELF"),
        "entry-less --emit obj must publish an ELF object"
    );
    assert_eq!(
        j4_bytes, full_bytes,
        "--jobs 4 object bytes must equal --full --jobs 1"
    );
    p.write(
        "driver.c",
        r#"#include <stdio.h>
extern unsigned int c1j1_sel(unsigned int c, unsigned int a, unsigned int b);
extern unsigned int c1j1_second(unsigned int c, unsigned int a, unsigned int b);
int main(void) {
    if (c1j1_sel(1u, 7u, 9u) != 7u) return 11;
    if (c1j1_sel(0u, 7u, 9u) != 9u) return 12;
    if (c1j1_second(1u, 7u, 9u) != 7u) return 13;
    if (c1j1_second(0u, 7u, 9u) != 9u) return 14;
    printf("%u\n", c1j1_second(0u, 7u, 9u));
    return 0;
}
"#,
    );
    let link = run_prog(
        p.path(),
        "clang",
        &[
            "-std=gnu11",
            "-O0",
            "driver.c",
            "jobs4.o",
            "-o",
            "linked.bin",
        ],
    );
    assert!(
        link.status.success(),
        "clang must link the driver with the emitted object:\n{}",
        combined(&link)
    );
    let run = run_prog(p.path(), "./linked.bin", &[]);
    assert!(
        run.stderr.is_empty(),
        "linked driver stderr must be empty: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.status.success(),
        "linked driver must exit 0, got {:?}:\n{}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout)
    );
    assert_eq!(
        run.stdout, b"9\n",
        "linked driver must observe the branching-operand asm results"
    );
}

/// C1J1-09: a non-branching three-operand asm (register output, `m` input,
/// ordinary input) keeps the direct operand forms `*(T *)vN` / `vN` with no
/// added temporary slots.
#[test]
fn c1j1_09_non_branching_three_operand_text_has_no_extra_temps() {
    let src = r#"int nb(int x, int y) {
    int o = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(o) : "m"(x), "r"(y));
    return o;
}
"#;
    let (_p, text) = c11_text("nb-text", src);
    let asm_line = text
        .lines()
        .find(|l| l.contains("movl %1, %0"))
        .unwrap_or_else(|| panic!("generated C has no asm line:\n{text}"));
    assert!(
        asm_line.contains(r#""=r"(*(int32_t *)v"#),
        "output operand must be a direct typed deref: {asm_line}"
    );
    assert!(
        asm_line.contains(r#""m"(*(int32_t *)v"#),
        "m input operand must be a direct typed deref: {asm_line}"
    );
    assert!(
        asm_line.contains(r#"), "r"(v"#),
        "ordinary input operand must be a direct value register: {asm_line}"
    );
    let tail = asm_line
        .split_once(r#": "=r"(*(int32_t *)v"#)
        .unwrap_or_else(|| panic!("unexpected asm operand tail: {asm_line}"))
        .1;
    let (out_rest, after_out) = tail
        .split_once(r#") : "m"(*(int32_t *)v"#)
        .unwrap_or_else(|| panic!("unexpected asm operand tail: {asm_line}"));
    let (m_rest, after_m) = after_out
        .split_once(r#"), "r"(v"#)
        .unwrap_or_else(|| panic!("unexpected asm operand tail: {asm_line}"));
    let r_rest = after_m
        .split_once(r#"))"#)
        .unwrap_or_else(|| panic!("unexpected asm operand tail: {asm_line}"))
        .0;
    for (label, reg) in [("output", out_rest), ("m", m_rest), ("r", r_rest)] {
        assert!(
            !reg.is_empty() && reg.chars().all(|c| c.is_ascii_digit()),
            "{label} operand must be a direct register form: {asm_line}"
        );
    }
    let before = &text[..text.find(asm_line).expect("asm line offset")];
    let after_line = before.lines().rev().take(4).collect::<Vec<_>>().join("\n");
    assert!(
        !after_line.contains(" = v"),
        "no temporary copy may be added before a non-branching asm:\n{after_line}"
    );
}
