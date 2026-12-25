//! r19-c1i: scalar/pointer lvalues used as GNU asm `"m"` inputs denote the
//! original object's storage (clang/GCC contract), exactly like outputs and
//! the r19-c1c/r19-c1g array/aggregate paths. A non-lvalue `"m"` input is
//! rejected like clang (`invalid lvalue in asm input for constraint 'm'`).
//!
//! The kernel rdfs16 shape `asm("movw %%fs:%1,%0" : "=r"(v) : "m"(*ptr))`
//! exposed the bug: lowering `*ptr` through `lower_expr_decayed` emitted a
//! segment-less load of `*ptr` followed by `%fs:` on the copy's stack slot.
//! Test IDs: C1I-01..10.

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
            "utiny-c-asm-scalar-m-{tag}-{}-{n}",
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

fn expect_rejected(tag: &str, src: &str, code: &str) {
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
    assert!(msg.contains(code), "{tag}: expected {code}, got: {msg}");
    assert!(
        !p.path().join("tu.o").exists(),
        "{tag}: a rejected build must not publish an object"
    );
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

/// C1I-01: the rdfs16 kernel shape. The generated asm input must be the
/// typed dereference of the pointer register (`"m"(*(uint16_t *)vN)`, the
/// original object's address), and the function must contain no segment-less
/// load of `*ptr` before that asm.
#[test]
fn c1i_01_rdfs16_generated_m_input_is_typed_deref_without_prior_load() {
    let src = r#"typedef unsigned short u16;
u16 rdfs16(unsigned long a)
{
    u16 *ptr = (u16 *)a;
    u16 v;
    __asm__ __volatile__("movw %%fs:%1,%0" : "=r"(v) : "m"(*ptr));
    return v;
}
"#;
    let (_p, text) = c11_text("rdfs16-text", src);
    let asm_line = text
        .lines()
        .find(|l| l.contains("movw %%fs:%1,%0"))
        .unwrap_or_else(|| panic!("generated C has no rdfs16 asm line:\n{text}"));
    assert!(
        asm_line.contains(r#""=r"(*(uint16_t *)v"#),
        "rdfs16 output must keep the typed deref: {asm_line}"
    );
    let marker = r#": "m"(*(uint16_t *)v"#;
    assert!(
        asm_line.contains(marker),
        "rdfs16 scalar m input must be a typed deref (not a value copy): {asm_line}"
    );
    let tail = &asm_line[asm_line.find(marker).unwrap() + marker.len()..];
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    assert!(!digits.is_empty(), "no register name in {asm_line}");
    let ptr_reg = format!("v{digits}");
    let before = &text[..text.find(asm_line).expect("asm line offset")];
    assert!(
        !before.contains(&format!("*(const uint16_t *){ptr_reg}")),
        "no segment-less uint16 load of {ptr_reg} may precede the asm:\n{before}"
    );
    assert!(
        !before.contains(&format!("*(uint16_t *){ptr_reg}")),
        "no uint16 load of {ptr_reg} may precede the asm:\n{before}"
    );
}

/// C1I-02: identity: every scalar/pointer lvalue shape binds `%1` to the
/// object's own address (`addr == (uintptr_t)&x`), matching clang.
#[test]
fn c1i_02_scalar_and_pointer_m_input_identity_matches_clang() {
    let src = r#"#include <stdio.h>
#include <stdint.h>
struct S { unsigned int pad; int field; };
int main(void) {
    int x = 1, *p = &x;
    unsigned long ul = 2;
    int arr[4] = {0, 1, 2, 3};
    struct S s; s.pad = 0; s.field = 5;
    const int cx = 7;
    volatile int vx = 8;
    static int sx = 9;
    uintptr_t a0 = 0, a1 = 0, a2 = 0, a3 = 0, a4 = 0, a5 = 0, a6 = 0, a7 = 0, a8 = 0;
    __asm__ __volatile__("leaq %1, %0" : "=r"(a0) : "m"(x));
    __asm__ __volatile__("leaq %1, %0" : "=r"(a1) : "m"(ul));
    __asm__ __volatile__("leaq %1, %0" : "=r"(a2) : "m"(p));
    __asm__ __volatile__("leaq %1, %0" : "=r"(a3) : "m"(*p));
    __asm__ __volatile__("leaq %1, %0" : "=r"(a4) : "m"(arr[2]));
    __asm__ __volatile__("leaq %1, %0" : "=r"(a5) : "m"(s.field));
    __asm__ __volatile__("leaq %1, %0" : "=r"(a6) : "m"(cx));
    __asm__ __volatile__("leaq %1, %0" : "=r"(a7) : "m"(vx));
    __asm__ __volatile__("leaq %1, %0" : "=r"(a8) : "m"(sx));
    int ok = a0 == (uintptr_t)&x && a1 == (uintptr_t)&ul && a2 == (uintptr_t)&p
        && a3 == (uintptr_t)&x && a4 == (uintptr_t)&arr[2]
        && a5 == (uintptr_t)&s.field && a6 == (uintptr_t)&cx
        && a7 == (uintptr_t)&vx && a8 == (uintptr_t)&sx;
    printf("%d\n", ok);
    return 0;
}
"#;
    let p = TempProject::new("identity", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang identity exit code");
    assert_eq!(ref_stdout, b"1\n", "clang identity must print 1");
    assert_runtime_matches_clang("identity", src);
}

/// C1I-03: `_Generic` selecting an lvalue is an lvalue (clang agrees); the
/// m input must address the selected object, not a copy.
#[test]
fn c1i_03_generic_lvalue_m_input_matches_clang() {
    let src = r#"#include <stdio.h>
int main(void) {
    int y = 5, z = 6;
    unsigned long addr = 0;
    __asm__ __volatile__("leaq %1, %0" : "=r"(addr) : "m"(_Generic(y, int: z)));
    printf("%d\n", addr == (unsigned long)&z);
    return 0;
}
"#;
    let p = TempProject::new("generic", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang generic exit code");
    assert_eq!(ref_stdout, b"1\n", "clang generic must print 1");
    assert_runtime_matches_clang("generic", src);
}

/// C1I-04: a scalar compound literal is an lvalue (C11 6.5.2.5p4), so its
/// `m` input must also emit the typed deref of the literal's storage.
#[test]
fn c1i_04_compound_literal_m_input_is_typed_deref() {
    let src = r#"unsigned long f(void)
{
    unsigned long addr = 0;
    __asm__ __volatile__("leaq %1, %0" : "=r"(addr) : "m"((int){7}));
    return addr;
}
"#;
    let (_p, text) = c11_text("compound-literal", src);
    let asm_line = text
        .lines()
        .find(|l| l.contains("leaq %1, %0"))
        .unwrap_or_else(|| panic!("generated C has no compound literal asm:\n{text}"));
    assert!(
        asm_line.contains(r#": "m"(*(int32_t *)v"#),
        "compound literal m input must be a typed deref: {asm_line}"
    );
}

/// C1I-05: segment-relative runtime. Write via a `"+m"` output and read via
/// an `"m"` input using `%fs:` on an offset from the FS base obtained with
/// `syscall(SYS_arch_prctl=158, ARCH_GET_FS=0x1003, &base)`. Both sides must
/// match clang (the input must be the original object's address).
#[test]
fn c1i_05_segment_relative_m_input_matches_clang() {
    let src = r#"#include <stdio.h>
extern long syscall(long, ...);
static unsigned long fs_base(void) {
    unsigned long base = 0;
    long r = syscall(158, 0x1003, &base);
    if (r != 0) return 0;
    return base;
}
int main(void) {
    unsigned target = 0;
    unsigned long base = fs_base();
    unsigned long off = (unsigned long)&target - base;
    unsigned val = 0x55667788;
    __asm__ __volatile__("movl %1,%%fs:%0" : "+m"(*(unsigned *)off) : "ri"(val) : "memory");
    unsigned v = 0;
    __asm__ __volatile__("movl %%fs:%1,%0" : "=r"(v) : "m"(*(unsigned *)off));
    printf("%x %x\n", target, v);
    return 0;
}
"#;
    let p = TempProject::new("fs-runtime", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang segment-relative exit code");
    assert_eq!(
        ref_stdout, b"55667788 55667788\n",
        "clang segment-relative output"
    );
    assert_runtime_matches_clang("fs-runtime", src);
}

/// C1I-06: reading a scalar `m` input gives the object's value, and a
/// template store to the input changes the original object like clang.
#[test]
fn c1i_06_scalar_m_input_read_and_write_reach_object() {
    let src = r#"#include <stdio.h>
int main(void) {
    int x = 0x1234;
    int out = 0;
    __asm__ __volatile__("mov %1, %0" : "=r"(out) : "m"(x));
    __asm__ __volatile__("movl $0x5678, %0" : : "m"(x));
    printf("%u %u\n", (unsigned)out, (unsigned)x);
    return 0;
}
"#;
    let p = TempProject::new("read-write", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang read/write exit code");
    assert_eq!(
        ref_stdout, b"4660 22136\n",
        "clang read/write output (0x1234 read, 0x5678 written)"
    );
    assert_runtime_matches_clang("read-write", src);
}

/// C1I-07: multi-instruction template with a scalar `m` input and an unbound
/// `"=r"` output: the output gets `&`, the input is a typed deref, and the
/// a15-style runtime differential matches clang.
#[test]
fn c1i_07_multi_instruction_scalar_m_input_early_clobber_matches_clang() {
    let src = r#"#include <stdio.h>
int main(void) {
    unsigned int s = 0x10;
    unsigned int got = 0;
    __asm__ __volatile__("movl %[in], %[t]\n\tmovl $0x77, %[in]"
        : [t] "=r"(got) : [in] "m"(s) : "memory");
    printf("%u %u\n", got, s);
    return 0;
}
"#;
    let text_proj = TempProject::new("multi-text", src);
    let text_out = run_build(
        &text_proj,
        &["--emit", "c11", "--error-format", "short"],
        "gen.c",
    );
    assert!(
        text_out.status.success(),
        "multi-text: c11 emit must succeed: {}",
        combined(&text_out)
    );
    let text = fs::read_to_string(text_proj.path().join("gen.c")).expect("read gen.c");
    let asm_line = text
        .lines()
        .find(|l| l.contains("movl %[in], %[t]"))
        .unwrap_or_else(|| panic!("generated C has no multi-instruction asm:\n{text}"));
    assert!(
        asm_line.contains(r#"[t] "=&r"(*"#),
        "unbound output in a multi-instruction asm with a scalar m input needs &: {asm_line}"
    );
    assert!(
        asm_line.contains(r#"[in] "m"(*(uint32_t *)v"#),
        "scalar m input must be a typed deref: {asm_line}"
    );
    let p = TempProject::new("multi-runtime", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang multi exit code");
    assert_eq!(ref_stdout, b"16 119\n", "clang multi output");
    assert_runtime_matches_clang("multi-runtime", src);
}

/// C1I-08: non-lvalue `m` inputs (every type) are rejected with
/// `E-C11-ASM-OPERAND` and publish no object; an incomplete record `m` input
/// is also rejected (`E-TYPE-INCOMPLETE`).
#[test]
fn c1i_08_non_lvalue_and_incomplete_m_inputs_are_rejected_without_object() {
    let cases: [(&str, &str, &str); 10] = [
        (
            "binary",
            "void f(int x) { __asm__ __volatile__(\"nop\" : : \"m\"(x + 1)); }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "call-scalar",
            "static int h(void) { return 1; }\nvoid f(void) { __asm__ __volatile__(\"nop\" : : \"m\"(h())); }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "call-struct",
            "struct S { int a; };\nstatic struct S g(void) { struct S s; s.a = 1; return s; }\nvoid f(void) { __asm__ __volatile__(\"nop\" : : \"m\"(g())); }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "int-literal",
            "void f(void) { __asm__ __volatile__(\"nop\" : : \"m\"(123)); }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "assign",
            "void f(int x, int y) { __asm__ __volatile__(\"nop\" : : \"m\"(x = y)); }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "ternary",
            "void f(int c, int x, int y) { __asm__ __volatile__(\"nop\" : : \"m\"(c ? x : y)); }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "comma",
            "void f(int x, int y) { __asm__ __volatile__(\"nop\" : : \"m\"(x, y)); }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "addr-of",
            "void f(int x) { __asm__ __volatile__(\"nop\" : : \"m\"(&x)); }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "field-rvalue",
            "struct S { int a; };\nstatic struct S mk(void) { struct S s; s.a = 1; return s; }\nvoid f(void) { __asm__ __volatile__(\"nop\" : : \"m\"(mk().a)); }",
            "E-C11-ASM-OPERAND",
        ),
        (
            "incomplete-struct",
            "struct S;\nextern struct S s;\nvoid f(void) { __asm__ __volatile__(\"nop\" : : \"m\"(s)); }",
            "E-TYPE-INCOMPLETE",
        ),
    ];
    for (tag, src, code) in cases {
        expect_rejected(tag, src, code);
    }
}

/// C1I-09: the main scalar-m case is exercised across `--safety-checks
/// off/on`, `--cc-arg -O0/-O2` and `--opt-level 0..3`; every combination
/// must match clang and keep the program's stderr empty.
#[test]
fn c1i_09_main_case_matrix_safety_cc_opt_matches_clang() {
    let src = r#"#include <stdio.h>
#include <stdint.h>
int main(void) {
    int x = 0x1234;
    int out = 0;
    uintptr_t addr = 0;
    __asm__ __volatile__("mov %1, %0" : "=r"(out) : "m"(x));
    __asm__ __volatile__("leaq %1, %0" : "=r"(addr) : "m"(x));
    __asm__ __volatile__("movl $0x5678, %0" : : "m"(x));
    printf("%x %d %x\n", out, addr == (uintptr_t)&x, x);
    return 0;
}
"#;
    let p = TempProject::new("main-matrix", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang main matrix exit code");
    assert_eq!(ref_stdout, b"1234 1 5678\n", "clang main matrix output");
    for safety in ["off", "on"] {
        for cc_arg in ["-O0", "-O2"] {
            for opt in 0u8..=3 {
                let (code, stdout) = utiny_exe(&p, "matrix", safety, cc_arg, opt);
                assert_eq!(
                    stdout, ref_stdout,
                    "main matrix stdout differs (safety={safety}, cc={cc_arg}, opt={opt})"
                );
                assert_eq!(
                    code, ref_code,
                    "main matrix exit code differs (safety={safety}, cc={cc_arg}, opt={opt})"
                );
            }
        }
    }
}

/// C1I-10: an entry-less `--emit obj` object with scalar `"m"` inputs links
/// with a clang driver and runs (the template store reaches the caller's
/// object), and `--jobs 4` object bytes equal `--full --jobs 1`.
#[test]
fn c1i_10_entryless_scalar_m_object_links_runs_and_jobs_parity() {
    let src = r#"unsigned int c1i_read_obj(unsigned int *p)
{
    unsigned int out = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(out) : "m"(*p));
    return out;
}

void c1i_write_obj(unsigned int *p)
{
    __asm__ __volatile__("movl $0x55667788, %0" : : "m"(*p));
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
extern unsigned int c1i_read_obj(unsigned int *p);
extern void c1i_write_obj(unsigned int *p);
int main(void) {
    unsigned int x = 0x11223344u;
    if (c1i_read_obj(&x) != 0x11223344u) return 11;
    c1i_write_obj(&x);
    if (x != 0x55667788u) return 12;
    printf("%x\n", x);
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
        run.stdout, b"55667788\n",
        "linked driver must observe the template store reaching the original object"
    );
}
