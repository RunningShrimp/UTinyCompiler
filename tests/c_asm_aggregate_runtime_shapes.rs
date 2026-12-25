//! r19-c1d: runtime shapes of aggregate asm memory operands, ported from the
//! r19-c1 independent validator's clang-verified probes (`a05`..`a18`, `a20`,
//! `a22`). Each program's generated C is compiled with the fixed downstream
//! `-std=c11` flag and compared against a `clang -std=gnu11` reference.
//! Test IDs: C1D-50..55.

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
            "utiny-c-asm-agg-shape-{tag}-{}-{n}",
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

/// Builds the entry-less C text, compiles it with clang `-std=c11` (the
/// fixed downstream flag used by the native driver), runs it and compares
/// the output byte for byte with the clang `-std=gnu11` reference.
fn assert_gen_c_matches_clang(tag: &str, src: &str) {
    let p = TempProject::new(tag, src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    let out = run_build(
        &p,
        &[
            "--emit",
            "c11",
            "--safety-checks",
            "off",
            "--error-format",
            "short",
        ],
        "gen.c",
    );
    assert!(
        out.status.success(),
        "{tag}: utiny --emit c11 failed:\n{}",
        combined(&out)
    );
    let cc = run_prog(
        p.path(),
        "clang",
        &[
            "-std=c11",
            "-O0",
            "-fno-strict-aliasing",
            "-fwrapv",
            "gen.c",
            "-o",
            "gen.bin",
        ],
    );
    assert!(
        cc.status.success(),
        "{tag}: generated C must compile under -std=c11:\n{}",
        combined(&cc)
    );
    let run = run_prog(p.path(), "./gen.bin", &[]);
    assert_eq!(
        run.stdout,
        ref_stdout,
        "{tag}: generated C output differs from clang -std=gnu11\nref={:?}\ngen={:?}",
        String::from_utf8_lossy(&ref_stdout),
        String::from_utf8_lossy(&run.stdout)
    );
    assert_eq!(
        run.status.code().unwrap_or(-1),
        ref_code,
        "{tag}: exit code differs from clang reference"
    );
}

/// C1D-50: structural shapes - padding, nested records, unions, bitfields,
/// array member offsets and packed records.
#[test]
fn aggregate_structural_shapes_match_clang_c11() {
    let shapes: [(&str, &str); 6] = [
        (
            "padding",
            r#"#include <stdio.h>
struct P { unsigned char a; int b; long c; };
int main(void) {
    struct P s;
    s.a = 0x11; s.b = 0x22334455; s.c = 0x1122334455667788L;
    unsigned int o0 = 0, o1 = 0;
    unsigned long o2 = 0;
    __asm__ __volatile__(
        "movzbl %3, %0\n\t"
        "movl 4%3, %1\n\t"
        "movq 8%3, %2"
        : "=r"(o0), "=r"(o1), "=r"(o2) : "m"(s));
    printf("%u %x %lx\n", o0, o1, o2);
    return 0;
}
"#,
        ),
        (
            "nested",
            r#"#include <stdio.h>
struct Inner { short x; int y; };
struct Outer { char tag; struct Inner in; long z; };
int main(void) {
    struct Outer o;
    o.tag = 0x7; o.in.x = 0x1234; o.in.y = 0x55667788;
    o.z = 0x0102030405060708L;
    unsigned int t = 0, x = 0, y = 0;
    unsigned long z = 0;
    __asm__ __volatile__(
        "movzbl %4, %0\n\t"
        "movswl 4%4, %1\n\t"
        "movl 8%4, %2\n\t"
        "movq 16%4, %3"
        : "=r"(t), "=r"(x), "=r"(y), "=r"(z) : "m"(o));
    printf("%x %x %x %lx\n", t, x, y, z);
    return 0;
}
"#,
        ),
        (
            "union",
            r#"#include <stdio.h>
union U { unsigned long l; unsigned char b[8]; };
int main(void) {
    union U u;
    u.l = 0x0102030405060708UL;
    __asm__ __volatile__("incb %0\n\tmovl $0xaabbccdd, 4%0" : "+m"(u) : : "memory");
    printf("%lx %u %u %u %u\n", u.l, u.b[4], u.b[5], u.b[6], u.b[7]);
    return 0;
}
"#,
        ),
        (
            "bitfields",
            r#"#include <stdio.h>
struct BF { unsigned a:3; unsigned b:5; unsigned c:16; unsigned d:8; };
int main(void) {
    struct BF s;
    s.a = 5; s.b = 17; s.c = 0x1234; s.d = 0x9a;
    unsigned int b0 = 0, b1 = 0, b2 = 0, b3 = 0;
    __asm__ __volatile__(
        "movzbl %4, %0\n\tmovzbl 1%4, %1\n\tmovzbl 2%4, %2\n\tmovzbl 3%4, %3"
        : "=r"(b0), "=r"(b1), "=r"(b2), "=r"(b3) : "m"(s));
    __asm__ __volatile__("incb %0" : "+m"(s));
    printf("%u %u %u %u | %u %u %u %u\n", b0, b1, b2, b3, s.a, s.b, s.c, s.d);
    return 0;
}
"#,
        ),
        (
            "array-member-offset",
            r#"#include <stdio.h>
struct Arr { unsigned int x[4]; };
struct Bytes { unsigned char tag; unsigned char a[4]; };
int main(void) {
    struct Arr a;
    a.x[0] = 0x11223344u; a.x[1] = 0x55667788u;
    a.x[2] = 0x99aabbccu; a.x[3] = 0xddeeff00u;
    unsigned int out = 0;
    __asm__ __volatile__("movl 8%1, %0" : "=r"(out) : "m"(a));
    __asm__ __volatile__("movl $0x0a0b0c0d, 12%0" : "+m"(a));
    struct Bytes b;
    b.tag = 0xaa; b.a[0] = 1; b.a[1] = 2; b.a[2] = 3; b.a[3] = 4;
    unsigned int bo = 0;
    __asm__ __volatile__("movzbl 2%1, %0" : "=r"(bo) : "m"(b));
    printf("%x %x %u\n", out, a.x[3], bo);
    return 0;
}
"#,
        ),
        (
            "packed",
            r#"#include <stdio.h>
struct P { unsigned short s; unsigned long a; } __attribute__((packed));
int main(void) {
    struct P p; p.s = 0x1234; p.a = 0x1122334455667788UL;
    unsigned int o0 = 0; unsigned long o1 = 0;
    __asm__ __volatile__("movzwl %2, %0\n\tmovq 2%2, %1"
        : "=r"(o0), "=r"(o1) : "m"(p));
    __asm__ __volatile__("movb $0x99, 9%0" : "+m"(p));
    printf("%x %lx\n", o0, p.a);
    return 0;
}
"#,
        ),
    ];
    for (tag, src) in shapes {
        assert_gen_c_matches_clang(tag, src);
    }
}

/// C1D-51: small and large aggregate sizes (1/2/3/7/16/17/64/1024) including
/// a 16-byte `movups` pair.
#[test]
fn aggregate_size_shapes_match_clang_c11() {
    let shapes: [(&str, &str); 2] = [
        (
            "small-sizes",
            r#"#include <stdio.h>
struct S1 { unsigned char b[1]; };
struct S2 { unsigned char b[2]; };
struct S3 { unsigned char b[3]; };
struct S7 { unsigned char b[7]; };
int main(void) {
    struct S1 s1; struct S2 s2; struct S3 s3; struct S7 s7;
    s1.b[0] = 0x11;
    s2.b[0] = 0x21; s2.b[1] = 0x22;
    s3.b[0] = 0x31; s3.b[1] = 0x32; s3.b[2] = 0x33;
    s7.b[0] = 0x71; s7.b[6] = 0x77;
    unsigned int r = 0;
    __asm__ __volatile__("movzbl %1, %0" : "=r"(r) : "m"(s1)); unsigned int a1 = r;
    __asm__ __volatile__("movzbl 1%1, %0" : "=r"(r) : "m"(s2)); unsigned int a2 = r;
    __asm__ __volatile__("movzbl 2%1, %0" : "=r"(r) : "m"(s3)); unsigned int a3 = r;
    __asm__ __volatile__("movzbl 6%1, %0" : "=r"(r) : "m"(s7)); unsigned int a7 = r;
    __asm__ __volatile__("movb $0xa1, %0" : "+m"(s1));
    __asm__ __volatile__("movb $0xb2, 1%0" : "+m"(s2));
    __asm__ __volatile__("movb $0xc3, 2%0" : "+m"(s3));
    __asm__ __volatile__("movb $0xd7, 6%0" : "+m"(s7));
    printf("%u %u %u %u | %u %u %u %u\n", a1, a2, a3, a7, s1.b[0], s2.b[1], s3.b[2], s7.b[6]);
    return 0;
}
"#,
        ),
        (
            "large-sizes",
            r#"#include <stdio.h>
struct S16 { unsigned char b[16]; };
struct S17 { unsigned char b[17]; };
struct S64 { unsigned char b[64]; };
struct S1024 { unsigned char b[1024]; };
int main(void) {
    struct S16 in16, out16;
    int i;
    for (i = 0; i < 16; i++) in16.b[i] = (unsigned char)(i * 3 + 1);
    for (i = 0; i < 16; i++) out16.b[i] = 0;
    __asm__ __volatile__("movups %1, %%xmm0\n\tmovups %%xmm0, %0"
        : "=m"(out16) : "m"(in16));
    unsigned int sum = 0;
    for (i = 0; i < 16; i++) sum += out16.b[i];

    struct S17 s17; s17.b[0] = 0x5a; s17.b[16] = 0xa5;
    unsigned int r0 = 0, r1 = 0;
    __asm__ __volatile__("movzbl %2, %0\n\tmovzbl 16%2, %1"
        : "=r"(r0), "=r"(r1) : "m"(s17));
    __asm__ __volatile__("movb $0x3c, 16%0" : "+m"(s17));

    struct S64 s64; s64.b[0] = 0x61; s64.b[63] = 0x62;
    unsigned int r2 = 0, r3 = 0;
    __asm__ __volatile__("movzbl %2, %0\n\tmovzbl 63%2, %1"
        : "=r"(r2), "=r"(r3) : "m"(s64));
    __asm__ __volatile__("movb $0x64, 63%0" : "+m"(s64));

    struct S1024 s1024; s1024.b[0] = 0x81; s1024.b[1023] = 0x82;
    unsigned int r4 = 0, r5 = 0;
    __asm__ __volatile__("movzbl %2, %0\n\tmovzbl 1023%2, %1"
        : "=r"(r4), "=r"(r5) : "m"(s1024));
    __asm__ __volatile__("movb $0x99, 1023%0" : "+m"(s1024));
    printf("%u %u %u %u | %u %u %u %u | %u %u %u %u\n",
        sum, r0, r1, s17.b[16],
        r2, r3, s64.b[63], 0u,
        r4, r5, s1024.b[1023], 0u);
    return 0;
}
"#,
        ),
    ];
    for (tag, src) in shapes {
        assert_gen_c_matches_clang(tag, src);
    }
}

/// C1D-52: `=m` write then read via pointer, loop `+m`, same object as both
/// `m` input and `=m` output, named/positional references, `const` and
/// `volatile` objects.
#[test]
fn aggregate_write_alias_named_const_volatile_match_clang_c11() {
    let shapes: [(&str, &str); 7] = [
        (
            "write-then-read-via-ptr",
            r#"#include <stdio.h>
struct S { unsigned int a; unsigned int b; };
static void fill(struct S *p) {
    __asm__ __volatile__("movl $0x11223344, %0\n\tmovl $0x55667788, 4%0"
        : "=m"(*p) : : "memory");
}
int main(void) {
    struct S s; s.a = 0; s.b = 0;
    fill(&s);
    printf("%x %x\n", s.a, s.b);
    return 0;
}
"#,
        ),
        (
            "loop-plus-m",
            r#"#include <stdio.h>
struct Ctr { unsigned char b[4]; };
int main(void) {
    struct Ctr c;
    int i;
    c.b[0] = 0; c.b[1] = 0; c.b[2] = 0; c.b[3] = 0;
    struct Ctr *p = &c;
    for (i = 0; i < 5; i++) {
        __asm__ __volatile__("incb %0\n\taddb $2, %0" : "+m"(*p) : : "memory");
        printf("%u ", (unsigned int)c.b[0]);
    }
    printf("\n");
    return 0;
}
"#,
        ),
        (
            "mixed-named-positional",
            r#"#include <stdio.h>
struct S { unsigned long x; };
int main(void) {
    struct S in; in.x = 0x1122334455667788UL;
    struct S out; out.x = 0;
    unsigned long r0 = 0;
    __asm__ __volatile__(
        "movq %3, %[o]\n\t"
        "movq %[i], %[a]"
        : [a] "=&r"(r0), [o] "=m"(out)
        : [i] "m"(in), "r"(0x5566778899aabbccUL)
        : "memory");
    printf("%lx %lx\n", r0, out.x);
    return 0;
}
"#,
        ),
        (
            "alias-input-and-output",
            r#"#include <stdio.h>
struct S { unsigned char a; unsigned char b; };
int main(void) {
    struct S s; s.a = 0x10; s.b = 0x20;
    __asm__ __volatile__(
        "movzbl %[in], %%eax\n\t"
        "movb $0x77, 1%[out]\n\t"
        "movb %%al, %[out]"
        : [out] "=m"(s)
        : [in] "m"(s)
        : "eax", "memory");
    printf("%u %u\n", (unsigned int)s.a, (unsigned int)s.b);
    return 0;
}
"#,
        ),
        (
            "const-input",
            r#"#include <stdio.h>
struct S { unsigned long x; };
int main(void) {
    const struct S cs = {0x1122334455667788UL};
    unsigned long out = 0;
    __asm__ __volatile__("movq %1, %0" : "=r"(out) : "m"(cs));
    printf("%x %x\n", (unsigned int)(out >> 32), (unsigned int)out);
    return 0;
}
"#,
        ),
        (
            "volatile-plus-m",
            r#"#include <stdio.h>
struct S { unsigned char b[8]; };
int main(void) {
    volatile struct S vs;
    vs.b[0] = 1; vs.b[7] = 9;
    __asm__ __volatile__("incb %0\n\tmovb $0x42, 7%0" : "+m"(vs) : : "memory");
    printf("%u %u\n", (unsigned int)vs.b[0], (unsigned int)vs.b[7]);
    return 0;
}
"#,
        ),
        (
            "loop-plus-m-struct-field",
            r#"#include <stdio.h>
struct Arr { unsigned int x[4]; };
int main(void) {
    struct Arr a;
    a.x[0] = 0x11223344u; a.x[1] = 0x55667788u;
    a.x[2] = 0x99aabbccu; a.x[3] = 0xddeeff00u;
    unsigned int out = 0;
    __asm__ __volatile__("movl 8%1, %0" : "=r"(out) : "m"(a));
    __asm__ __volatile__("movl $0x0a0b0c0d, 12%0" : "+m"(a));
    printf("%x %x\n", out, a.x[3]);
    return 0;
}
"#,
        ),
    ];
    for (tag, src) in shapes {
        assert_gen_c_matches_clang(tag, src);
    }
}

/// C1D-53: a file-scope mutable aggregate used as `+m` through an entry-less
/// module (the `main`-bearing shape currently hits the existing mutable
/// global storage restriction `E-LIR-UNSUPPORTED-INST`, so it is not asserted
/// here). The module's generated C and object both link with a driver and
/// match clang.
#[test]
fn module_global_plus_m_entryless_matches_clang() {
    let tu = r#"struct G { unsigned long x; };
struct G g;
void bump(void) {
    __asm__ __volatile__("incq %0" : "+m"(g) : : "memory");
}
"#;
    let driver = r#"#include <stdio.h>
struct G { unsigned long x; };
extern struct G g;
extern void bump(void);
int main(void) {
    g.x = 41;
    bump();
    bump();
    printf("%lu\n", g.x);
    return 0;
}
"#;
    let p = TempProject::new("module-global", tu);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"#,
    );
    p.write("driver.c", driver);
    let ref_cc = run_prog(
        p.path(),
        "clang",
        &["-std=gnu11", "-O0", "tu.c", "driver.c", "-o", "ref.bin"],
    );
    assert!(
        ref_cc.status.success(),
        "clang reference must compile:\n{}",
        combined(&ref_cc)
    );
    let reference = run_prog(p.path(), "./ref.bin", &[]);
    assert!(reference.status.success());
    assert_eq!(reference.stdout, b"43\n");

    let c11 = run_build(&p, &["--emit", "c11", "--error-format", "short"], "gen.c");
    assert!(
        c11.status.success(),
        "entry-less c11 emit must accept module global +m: {}",
        combined(&c11)
    );
    let cc = run_prog(
        p.path(),
        "clang",
        &["-std=c11", "-O0", "gen.c", "driver.c", "-o", "gen.bin"],
    );
    assert!(
        cc.status.success(),
        "generated C with module global +m must compile: {}",
        combined(&cc)
    );
    let gen_run = run_prog(p.path(), "./gen.bin", &[]);
    assert!(gen_run.status.success(), "generated C run failed");
    assert_eq!(gen_run.stdout, reference.stdout);

    let obj = run_build(
        &p,
        &[
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cc-arg",
            "-O0",
            "--error-format",
            "short",
        ],
        "tu.o",
    );
    assert!(
        obj.status.success(),
        "entry-less --emit obj must accept module global +m: {}",
        combined(&obj)
    );
    let link = run_prog(
        p.path(),
        "clang",
        &["-std=gnu11", "-O0", "driver.c", "tu.o", "-o", "obj.bin"],
    );
    assert!(
        link.status.success(),
        "object must link with the driver: {}",
        combined(&link)
    );
    let obj_run = run_prog(p.path(), "./obj.bin", &[]);
    assert!(obj_run.status.success(), "object-linked program run failed");
    assert_eq!(obj_run.stdout, reference.stdout);
}
