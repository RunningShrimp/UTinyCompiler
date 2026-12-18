//! W9-F (2026-12-19): `(T *)(e)->arr` — an array member reached through `->`
//! whose base expression is not syntactically resolvable (`(&obj)->cap` as in
//! the kernel `boot_cpu_has` macro chain, `(call())->cap`, `(p + 0)->cap`)
//! must decay to a pointer to its first element in every value context
//! (C11 6.3.2.1p3), instead of flowing to the conversion checks as an array
//! type and being rejected with `E-TYPE-ASSIGN`.
//!
//! Measured facts on the baseline (r8 = 2cd3f65, utiny check
//! c11-native/0.5, Ubuntu clang 21.1.8 `-std=gnu11 -fsyntax-only`, 2026-12-19):
//! - `snip/w9m_12.c` f2 `(unsigned long *)(&bc)->cap`: r8 rejects with
//!   `E-TYPE-ASSIGN: cannot convert unsigned int[24] to unsigned long*`,
//!   clang accepts; f1/f3/f4/f5/f6 pass on both.
//! - `(c)->cap` passes on r8 (parentheses are transparent in this parser),
//!   so the trigger is the base shape, not the parentheses themselves.
//! - r8 rejects `(unsigned long *)(c + 0)->cap`, `(unsigned long *)
//!   (getp())->cap`, `(unsigned long *)(&bc)->inner.cap`,
//!   `(unsigned long)((c)->cap)`, `*(&bc)->cap`; clang accepts all.
//! - `sizeof((&bc)->cap)` / `sizeof((getp())->cap)` /
//!   `sizeof(((struct C *)getp())->cap)` compile on r8 but must evaluate to
//!   the whole-array size 96 like clang (they do not decay inside sizeof).
//! - A TU with an earlier error keeps rejecting but must not gain an extra
//!   error for this construct; the same construct in unreachable code and a
//!   fully valid TU must be accepted like clang (rc=0) without a panic.
//!
//! Value semantics are pinned against `clang -std=gnu11 -O0` on both the VM
//! and the native (`--backend c11-emit --emit exe`) channel.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use utiny_compiler::ir::v2::RunLimitsV2;
use utiny_compiler::{ProjectInput, RunOutput, Session};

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
        let path = std::env::temp_dir().join(format!("utiny-w9f-{tag}-{}", std::process::id()));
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

fn write_project(p: &TempProject, src: &str) {
    p.write("main.c", src);
    let manifest = r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#;
    p.write("project.json", manifest);
}

fn check_out(p: &TempProject) -> (i32, String) {
    let out = Command::new(utiny_bin())
        .current_dir(&p.0)
        .args([
            "check",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache",
            "--error-format",
            "short",
        ])
        .output()
        .expect("spawn utiny check");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

fn vm_exit(p: &TempProject) -> i32 {
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let build = Session::new().build(&input).unwrap_or_else(|e| {
        panic!(
            "VM build must succeed:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    });
    let out = build
        .program
        .execute_entry(RunLimitsV2::default())
        .expect("VM must run");
    let RunOutput::V2(v2) = out else {
        panic!("expected V2 output");
    };
    v2.values
        .first()
        .map(|v| v.display_cli().parse::<i32>().unwrap_or(-1))
        .unwrap_or(-1)
}

fn native_exit(p: &TempProject) -> i32 {
    let out = Command::new(utiny_bin())
        .current_dir(&p.0)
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
            "exe",
            "--cc-arg",
            "-O0",
            "--safety-checks",
            "off",
            "--out",
            "prog",
        ])
        .output()
        .expect("spawn utiny build");
    assert!(
        out.status.success(),
        "native build must succeed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = Command::new(p.0.join("prog"))
        .output()
        .expect("run native exe");
    run.status.code().unwrap_or(-1)
}

fn clang_exit(p: &TempProject, src: &str) -> i32 {
    p.write("ref.c", src);
    let cc = Command::new("clang")
        .args(["-std=gnu11", "-O0", "-o"])
        .arg(p.0.join("ref"))
        .arg(p.0.join("ref.c"))
        .output()
        .expect("spawn clang");
    assert!(
        cc.status.success(),
        "clang must compile the oracle program:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = Command::new(p.0.join("ref"))
        .output()
        .expect("run clang bin");
    run.status.code().unwrap_or(-1)
}

fn clang_syntax_ok(p: &TempProject, src: &str) {
    p.write("ref.c", src);
    let out = Command::new("clang")
        .args(["-std=gnu11", "-fsyntax-only"])
        .arg(p.0.join("ref.c"))
        .output()
        .expect("spawn clang");
    assert!(
        out.status.success(),
        "clang must accept the shape TU:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

const W9M12: &str = r#"struct C { unsigned int cap[24]; };
static struct C bc;
unsigned long *f1(void) { return (unsigned long *)bc.cap; }
unsigned long *f2(void) { return (unsigned long *)(&bc)->cap; }
unsigned long *f3(struct C *c) { return (unsigned long *)c->cap; }
void *f4(struct C *c) { return (void *)c->cap; }
const unsigned int *f5(struct C *c) { return c->cap; }
unsigned long *f6(struct C *c) { unsigned int *a = c->cap; return (unsigned long *)a; }
"#;

const W9_32: &str = r#"struct C { unsigned int cap[24]; };
static struct C bc;
unsigned long *f1(void) { return (unsigned long *)bc.cap; }
unsigned long *f2(void) { return (unsigned long *)(&bc)->cap; }
"#;

const W9_31: &str = r#"#define BITS_PER_LONG 64
struct cpuinfo_x86 { unsigned int x86_capability[24]; };
static struct cpuinfo_x86 boot_cpu_data;
static inline int constant_test_bit(long nr, const volatile unsigned long *addr)
{
	return ((1UL << (nr & (BITS_PER_LONG-1))) & (addr[nr >> 6])) != 0;
}
static inline int arch_test_bit(unsigned long nr, const volatile unsigned long *addr)
{
	return __builtin_constant_p(nr) ? constant_test_bit(nr, addr) : 0;
}
#define test_cpu_cap(c, bit) arch_test_bit(bit, (unsigned long *)((c)->x86_capability))
#define cpu_has(c, bit) test_cpu_cap(c, bit)
#define boot_cpu_has(bit) cpu_has(&boot_cpu_data, bit)
int fsgsbase_check(void) { return boot_cpu_has(23); }
"#;

const W9_43: &str = r#"static unsigned int a[24];
unsigned long *g(void) { return (unsigned long *)a; }
"#;

/// The shapes r8 rejected on the baseline while clang accepts them (element
/// types deliberately mismatched like the kernel evidence, so only the decay
/// decision can make them pass).
const NEIGHBORS: &str = r#"struct Inner { unsigned int cap[24]; };
struct C { unsigned int cap[24]; unsigned int m[2][4]; struct Inner inner; };
static struct C bc;
struct C *getp(void);
struct C *idp(struct C *p);
void sink2(unsigned int *);
unsigned long *g1(struct C *c) { return (unsigned long *)(c + 0)->cap; }
unsigned long *g2(struct C *c) { return (unsigned long *)(getp())->cap; }
unsigned long *g3(struct C *c) { return (unsigned long *)(idp(c))->cap; }
unsigned long *g4(void) { return (unsigned long *)(&bc)->inner.cap; }
unsigned long g5(struct C *c) { return (unsigned long)((c)->cap); }
unsigned long g6(void) { return (unsigned long)((&bc)->cap); }
unsigned int *g7(void) { unsigned int *q = (&bc)->cap; return q; }
unsigned int *g8(struct C *c) { unsigned int *q = (c)->cap; return q; }
void g9(void) { sink2((&bc)->cap); }
void g10(struct C *c) { sink2((c)->cap); }
unsigned int *g11(void) { return (&bc)->cap; }
unsigned int g12(void) { return *(&bc)->cap; }
unsigned long *g13(struct C *c) { return (unsigned long *)(c)->cap + 1; }
void *g14(struct C *c) { return (void *)(c)->cap; }
void *g15(void) { return (void *)(&bc)->cap; }
unsigned int *h1(struct C *c) { return &(c)->cap[0]; }
unsigned int h2(struct C *c) { return ((c)->cap)[3]; }
unsigned int h3(void) { return ((&bc)->cap)[3]; }
unsigned int h4(struct C *c) { return *(c)->cap; }
unsigned int *h5(void) { return &(&bc)->cap[0]; }
unsigned long *h6(void) { return (unsigned long *)(bc).cap; }
const unsigned int *h7(struct C *c) { return c->cap; }
"#;

/// clang -O0 rc=0: pointer identity through every base shape plus the
/// little-endian read-back through the cast pointer. The objects are locals
/// because the native channel rejects mutable file-scope globals outright
/// (E-LIR-UNSUPPORTED-INST, same on the r8 baseline); every tested base shape
/// is preserved (`(idp(&bc))->cap` is the call base, `(&bc)->cap` the
/// address-of base, `(gp + 0)->cap` the arithmetic base).
const VAL1: &str = r#"struct C { unsigned int cap[24]; };
struct C *idp(struct C *p) { return p; }
int main(void) {
    struct C bc;
    for (int i = 0; i < 24; i++) bc.cap[i] = i + 1;
    struct C *gp = &bc;
    unsigned long *p1 = (unsigned long *)((idp(&bc))->cap);
    unsigned long *p2 = (unsigned long *)(&bc)->cap;
    unsigned long *p3 = (unsigned long *)bc.cap;
    unsigned long *p4 = (unsigned long *)(gp + 0)->cap;
    if (p1 != p2 || p2 != p3 || p3 != p4) return 1;
    if (p1[0] != 0x0000000200000001UL) return 2;
    if (p1[5] != 0x0000000C0000000BUL) return 3;
    if ((unsigned long)p1 != (unsigned long)(unsigned long *)bc.cap) return 4;
    return 0;
}
"#;

/// The `boot_cpu_has` macro chain of arch/x86/include/asm/fsgsbase.h with the
/// `__builtin_constant_p` fold removed: at -O0 clang folds
/// `__builtin_constant_p(param)` to 0 (measured rc=7 for the exact chain), so
/// the value oracle would pin the builtin instead of the decay. The exact
/// chain stays covered by the compile-acceptance test above. The object is a
/// local of `main` (the native channel rejects mutable file-scope globals;
/// same on the r8 baseline) and the macro expands inside `main`, so
/// `(&boot_cpu_data)->x86_capability` keeps the address-of base shape.
const VAL2B: &str = r#"#define BITS_PER_LONG 64
struct cpuinfo_x86 { unsigned int x86_capability[24]; };
static inline int constant_test_bit(long nr, const volatile unsigned long *addr)
{
	return ((1UL << (nr & (BITS_PER_LONG-1))) & (addr[nr >> 6])) != 0;
}
static inline int arch_test_bit(unsigned long nr, const volatile unsigned long *addr)
{
	return constant_test_bit(nr, addr);
}
#define test_cpu_cap(c, bit) arch_test_bit(bit, (unsigned long *)((c)->x86_capability))
#define cpu_has(c, bit) test_cpu_cap(c, bit)
#define boot_cpu_has(bit) cpu_has(&boot_cpu_data, bit)
int main(void) {
    struct cpuinfo_x86 boot_cpu_data;
    boot_cpu_data.x86_capability[0] = 1u << 23;
    if (!boot_cpu_has(23)) return 1;
    if (boot_cpu_has(24)) return 2;
    boot_cpu_data.x86_capability[0] = 0;
    if (boot_cpu_has(23)) return 3;
    return 0;
}
"#;

/// sizeof never decays: every member-array access keeps the whole-array size
/// (cap: 6*16 == 96 bytes, m: 2*4*4 == 32 bytes), clang rc=0 measured. The
/// call base uses a declared-only `getp` (sizeof never evaluates it, so no
/// definition is needed) and the cast base uses the null pointer of the
/// struct type, keeping both statically resolved shapes without a mutable
/// file-scope global (the native channel rejects those; same on r8).
const SZ2: &str = r#"struct Inner { unsigned int cap[24]; };
struct C { unsigned int cap[24]; unsigned int m[2][4]; struct Inner inner; };
struct C *getp(void);
int main(void) {
    struct C bc;
    int bad = 0;
    if (sizeof((bc).cap) != 96) bad |= 1;
    if (sizeof((&bc)->cap) != 96) bad |= 2;
    if (sizeof((bc).m) != 32) bad |= 4;
    if (sizeof((&bc)->m) != 32) bad |= 8;
    if (sizeof((getp())->cap) != 96) bad |= 16;
    if (sizeof(((struct C *)0)->cap) != 96) bad |= 32;
    return bad;
}
"#;

/// Earlier error in the same TU: the first diagnostic must survive, the
/// member-array construct must not add a second one, no panic.
const EARLY: &str = r#"struct C { unsigned int cap[24]; };
static struct C bc;
int bad(void) { return undefined_var; }
unsigned long *f2(void) { return (unsigned long *)(&bc)->cap; }
int main(void) { return 0; }
"#;

/// The same construct in unreachable code must not misreport and the valid
/// TU must be accepted like clang (clang rc=0 measured).
const UNREACH: &str = r#"struct C { unsigned int cap[24]; };
static struct C bc;
unsigned long *f(int x) {
    if (x) { return (unsigned long *)bc.cap; }
    return (unsigned long *)(&bc)->cap;
    return (unsigned long *)(&bc)->cap;
}
int main(void) { return 0; }
"#;

#[test]
fn kernel_snippet_shapes_are_accepted() {
    for (tag, src) in [
        ("w9m12", W9M12),
        ("w932", W9_32),
        ("w931", W9_31),
        ("w943", W9_43),
    ] {
        let p = TempProject::new(tag);
        write_project(&p, src);
        let (rc, text) = check_out(&p);
        assert_eq!(rc, 0, "utiny check must accept {tag}:\n{text}");
        assert!(
            !text.contains("error["),
            "{tag} must have no error diagnostics:\n{text}"
        );
    }
}

#[test]
fn neighbor_shapes_match_clang_acceptance() {
    let p = TempProject::new("nb");
    write_project(&p, NEIGHBORS);
    clang_syntax_ok(&p, NEIGHBORS);
    let (rc, text) = check_out(&p);
    assert_eq!(rc, 0, "utiny check must accept the neighbor TU:\n{text}");
    assert!(
        !text.contains("error["),
        "neighbor TU must have no error diagnostics:\n{text}"
    );
}

#[test]
fn member_array_cast_values_match_clang() {
    assert_eq!(
        clang_exit(&TempProject::new("v1c"), VAL1),
        0,
        "clang oracle"
    );
    let p = TempProject::new("v1vm");
    write_project(&p, VAL1);
    assert_eq!(vm_exit(&p), 0, "VM channel value checks failed");
    let p2 = TempProject::new("v1nat");
    write_project(&p2, VAL1);
    assert_eq!(native_exit(&p2), 0, "native channel value checks failed");
}

#[test]
fn boot_cpu_has_chain_values_match_clang() {
    assert_eq!(
        clang_exit(&TempProject::new("v2c"), VAL2B),
        0,
        "clang oracle"
    );
    let p = TempProject::new("v2vm");
    write_project(&p, VAL2B);
    assert_eq!(vm_exit(&p), 0, "VM channel boot_cpu_has checks failed");
    let p2 = TempProject::new("v2nat");
    write_project(&p2, VAL2B);
    assert_eq!(
        native_exit(&p2),
        0,
        "native channel boot_cpu_has checks failed"
    );
}

#[test]
fn sizeof_member_array_stays_whole_array() {
    assert_eq!(clang_exit(&TempProject::new("szc"), SZ2), 0, "clang oracle");
    let p = TempProject::new("szvm");
    write_project(&p, SZ2);
    assert_eq!(
        vm_exit(&p),
        0,
        "VM sizeof checks failed: a set bit names the sizeof shape that decayed"
    );
    let p2 = TempProject::new("sznat");
    write_project(&p2, SZ2);
    assert_eq!(
        native_exit(&p2),
        0,
        "native sizeof checks failed: a nonzero code names the wrong sizeof shape"
    );
}

#[test]
fn earlier_error_has_no_extra_misreport() {
    let p = TempProject::new("early");
    write_project(&p, EARLY);
    let (rc, text) = check_out(&p);
    assert_ne!(rc, 0, "the first error must keep the TU rejected:\n{text}");
    assert!(
        text.contains("E-C11-DECLARATION"),
        "the first diagnostic must survive:\n{text}"
    );
    assert!(
        !text.contains("E-TYPE-ASSIGN"),
        "the member-array construct must not add an error:\n{text}"
    );
    let errors = text.lines().filter(|l| l.contains("error[")).count();
    assert_eq!(errors, 1, "exactly one diagnostic expected:\n{text}");
    assert!(!text.contains("panicked"), "no panic expected:\n{text}");
}

#[test]
fn unreachable_construct_no_misreport() {
    let p = TempProject::new("unreach");
    write_project(&p, UNREACH);
    clang_syntax_ok(&p, UNREACH);
    let (rc, text) = check_out(&p);
    assert_eq!(rc, 0, "clang accepts this TU, utiny must too:\n{text}");
    assert!(
        !text.contains("error["),
        "unreachable code must not misreport:\n{text}"
    );
    assert!(!text.contains("panicked"), "no panic expected:\n{text}");
}
