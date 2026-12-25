//! r19-c1g: struct/union lvalues used as GNU asm `"m"` inputs denote the
//! original object's storage (clang/GCC contract), not a copy. The r19-c1
//! independent validation rejected the baseline because
//! `lower_asm_input_operand` only addressed array lvalues: a struct `m` input
//! lowered through `lower_expr_decayed`, so LIR received a temporary copy and
//! a template store landed on the copy instead of the source object. Test
//! IDs: C1G-01..10.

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
            "utiny-c-asm-struct-m-{tag}-{}-{n}",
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

/// C1G-01: the verifier's a16 source verbatim: the template store to an `m`
/// input lands on the original struct, so `s.a` becomes 0x99 (153) like
/// clang. Covered across `--safety-checks off/on` x `--opt-level 0..3`.
#[test]
fn c1g_01_a16_struct_m_input_write_reaches_original_object() {
    let src = r##"#include <stdio.h>
struct S { unsigned char a; unsigned char b; };
int main(void) {
    struct S s; s.a = 0x10; s.b = 0x20;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl %[in], %[t]\n\tmovb $0x99, %[in]"
        : [t] "=r"(got) : [in] "m"(s) : "memory");
    printf("%u %u %u\n", got, s.a, s.b);
    return 0;
}
"##;
    let p = TempProject::new("a16", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang reference exit code");
    assert_eq!(ref_stdout, b"16 153 32\n", "clang reference output");
    for safety in ["off", "on"] {
        for opt in 0u8..=3 {
            let (code, stdout) = utiny_exe(&p, "a16", safety, "-O0", opt);
            assert_eq!(
                stdout, ref_stdout,
                "a16: stdout differs (safety={safety}, opt={opt})"
            );
            assert_eq!(
                code, ref_code,
                "a16: exit code differs (safety={safety}, opt={opt})"
            );
        }
    }
}

/// C1G-02: lvalue struct/union memory inputs in every shape (`*p` deref,
/// padded struct, nested struct field, bitfield struct, union, array element)
/// denote the original object; a template store is visible through the
/// source object and the runtime matches clang byte for byte.
#[test]
fn c1g_02_lvalue_struct_and_union_writes_reach_original_object() {
    let shapes: [(&str, &str); 6] = [
        (
            "deref",
            r##"#include <stdio.h>
struct S { unsigned char a; unsigned char b; };
int main(void) {
    struct S s; s.a = 0x10; s.b = 0x20;
    struct S *p = &s;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl %[in], %[t]\n\tmovb $0xab, %[in]"
        : [t] "=&r"(got) : [in] "m"(*p) : "memory");
    printf("%u %u %u\n", got, s.a, s.b);
    return 0;
}
"##,
        ),
        (
            "padded",
            r##"#include <stdio.h>
struct S { unsigned char a; unsigned int pad; unsigned char b; };
int main(void) {
    struct S s; s.a = 0x10; s.pad = 0x11223344u; s.b = 0x20;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl %[in], %[t]\n\tmovb $0xab, %[in]"
        : [t] "=&r"(got) : [in] "m"(s) : "memory");
    printf("%u %u %u %u\n", got, s.a, s.pad, s.b);
    return 0;
}
"##,
        ),
        (
            "nested_field",
            r##"#include <stdio.h>
struct Inner { unsigned char x; unsigned char y; };
struct Outer { struct Inner in; unsigned char z; };
int main(void) {
    struct Outer o; o.in.x = 0x10; o.in.y = 0x20; o.z = 0x30;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl 1%[in], %[t]\n\tmovb $0xab, %[in]"
        : [t] "=&r"(got) : [in] "m"(o.in) : "memory");
    printf("%u %u %u %u\n", got, o.in.x, o.in.y, o.z);
    return 0;
}
"##,
        ),
        (
            "bitfield",
            r##"#include <stdio.h>
struct BF { unsigned int a : 4; unsigned int b : 4; unsigned char c; };
int main(void) {
    struct BF s; s.a = 3; s.b = 5; s.c = 0x22;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl %[in], %[t]\n\tmovb $0x99, %[in]"
        : [t] "=&r"(got) : [in] "m"(s) : "memory");
    printf("%u %u %u %u\n", got, (unsigned)s.a, (unsigned)s.b, (unsigned)s.c);
    return 0;
}
"##,
        ),
        (
            "union",
            r##"#include <stdio.h>
union U { unsigned int i; unsigned char b[4]; };
int main(void) {
    union U u; u.b[0] = 1; u.b[1] = 2; u.b[2] = 3; u.b[3] = 4;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl 3%[in], %[t]\n\tmovb $0x99, %[in]"
        : [t] "=&r"(got) : [in] "m"(u) : "memory");
    printf("%u %u %u %u %u\n", got, (unsigned)u.b[0], (unsigned)u.b[1],
           (unsigned)u.b[2], (unsigned)u.b[3]);
    return 0;
}
"##,
        ),
        (
            "array_element",
            r##"#include <stdio.h>
struct S { unsigned char a; unsigned char b; };
int main(void) {
    struct S arr[2];
    arr[0].a = 0x10; arr[0].b = 0x20;
    arr[1].a = 0x30; arr[1].b = 0x40;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl %[in], %[t]\n\tmovb $0xab, %[in]"
        : [t] "=&r"(got) : [in] "m"(arr[1]) : "memory");
    printf("%u %u %u %u %u\n", got, arr[0].a, arr[1].a, arr[1].b, arr[0].b);
    return 0;
}
"##,
        ),
    ];
    for (tag, src) in shapes {
        assert_runtime_matches_clang(tag, src);
    }
}

/// C1G-03: identity: the `m` input operand addresses the source object itself,
/// so `%1` equals `&s` / `&u` in the template (clang/GCC contract).
#[test]
fn c1g_03_struct_and_union_m_input_identity_matches_clang() {
    let shapes: [(&str, &str); 2] = [
        (
            "struct",
            r##"#include <stdio.h>
#include <stdint.h>
struct S { unsigned int a; unsigned int b; };
int main(void) {
    struct S s; s.a = 3; s.b = 4;
    uintptr_t addr = 0;
    __asm__ __volatile__("leaq %1, %0" : "=r"(addr) : "m"(s));
    printf("%d\n", addr == (uintptr_t)&s);
    return 0;
}
"##,
        ),
        (
            "union",
            r##"#include <stdio.h>
#include <stdint.h>
union U { unsigned long x; unsigned char b[8]; };
int main(void) {
    union U u; u.x = 0x1122334455667788UL;
    uintptr_t addr = 0;
    __asm__ __volatile__("leaq %1, %0" : "=r"(addr) : "m"(u));
    printf("%d\n", addr == (uintptr_t)&u);
    return 0;
}
"##,
        ),
    ];
    for (tag, src) in shapes {
        assert_runtime_matches_clang(tag, src);
    }
}

/// C1G-04: a non-lvalue struct (function return value) cannot be an `m`
/// input. r19-c1i aligned utiny with clang (`invalid lvalue in asm input for
/// constraint 'm'`): the operand is rejected with `E-C11-ASM-OPERAND` and no
/// object is published. (Before r19-c1i this shape silently used a copy.)
#[test]
fn c1g_04_non_lvalue_struct_m_input_is_rejected() {
    let src = r##"struct S { unsigned int a; unsigned int b; };
static struct S make_s(void) { struct S s = {0x1234, 0x5678}; return s; }
int main(void) {
    unsigned int out = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(out) : "m"(make_s()));
    return (int)out;
}
"##;
    let p = TempProject::new("nonlvalue", src);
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
        "non-lvalue struct m input must be rejected, got success: {msg}"
    );
    assert!(
        msg.contains("E-C11-ASM-OPERAND"),
        "expected E-C11-ASM-OPERAND, got: {msg}"
    );
    assert!(
        !p.path().join("tu.o").exists(),
        "a rejected build must not publish an object"
    );
}

/// C1G-05: read-only lvalue regressions: `const` and `volatile` qualified
/// objects as `m` inputs read correctly, and a15 (same object as both `m`
/// input and `=m` output) still matches clang.
#[test]
fn c1g_05_const_volatile_and_alias_m_inputs_match_clang() {
    let shapes: [(&str, &str); 3] = [
        (
            "const",
            r##"#include <stdio.h>
struct S { unsigned long x; };
int main(void) {
    const struct S cs = {0x1122334455667788UL};
    unsigned long out = 0;
    __asm__ __volatile__("movq %1, %0" : "=r"(out) : "m"(cs));
    printf("%x %x\n", (unsigned int)(out >> 32), (unsigned int)out);
    return 0;
}
"##,
        ),
        (
            "volatile",
            r##"#include <stdio.h>
struct S { unsigned char a; unsigned char b; };
int main(void) {
    volatile struct S vs;
    vs.a = 0x31; vs.b = 0x42;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl %[in], %[t]"
        : [t] "=r"(got) : [in] "m"(vs) : "memory");
    printf("%u %u %u\n", got, (unsigned)vs.a, (unsigned)vs.b);
    return 0;
}
"##,
        ),
        (
            "a15",
            r##"#include <stdio.h>
struct S { unsigned char a; unsigned char b; };
int main(void) {
    struct S s; s.a = 0x10; s.b = 0x20;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl %[in], %[t]\n\tmovb $0x77, 1%[out]"
        : [t] "=r"(got), [out] "=m"(s) : [in] "m"(s) : "memory");
    printf("%u %u %u\n", got, s.a, s.b);
    return 0;
}
"##,
        ),
    ];
    for (tag, src) in shapes {
        assert_runtime_matches_clang(tag, src);
    }
}

/// C1G-06: entry-less `--emit obj` publishes an ELF object for a struct `m`
/// input, and `--jobs 4` matches `--full --jobs 1` byte for byte.
#[test]
fn c1g_06_entryless_struct_m_input_object_and_jobs_parity() {
    let src = r##"struct S { unsigned int a; unsigned int b; };
unsigned int c1g_read_struct(struct S *p)
{
    unsigned int out = 0;
    __asm__ __volatile__("movl %1, %0" : "=r"(out) : "m"(*p));
    return out;
}
"##;
    let p = TempProject::new("obj-parity", src);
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
        "entry-less --emit obj must succeed: {}",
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
}
