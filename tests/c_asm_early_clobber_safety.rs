//! r19-c1e: `c11-emit` prints asm memory operands as dereferenced pointer
//! lvalues (`*(T *)vN`), so the downstream compiler materializes their address
//! in a register that is live across the asm block. A plain `"=r"` output is
//! allowed by GNU rules to overlap an input register, including that hidden
//! address register: the a15 shape (`"=r"(got)`, `"=m"(s)`, `"m"(s)`) then
//! overwrites the address before the template uses it (SIGSEGV). `emit_asm`
//! adds an early-clobber `&` to every unbound `=` output alternative whenever
//! the asm has a dereferencing operand (any output, or an aggregate input);
//! bound outputs (`"0"`, fixed `a`/`d`) keep their text unchanged.
//! Test IDs: C1E-01..12.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{CompiledProgram, ProjectInput, Session};
use utiny_ir::v2::InstructionV2;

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
            "utiny-c-asm-early-clobber-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp project dir");
        let p = TempProject(dir);
        p.write("tu.c", src);
        p.write(
            "project.json",
            r##"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":true}"##,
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

fn run_cli(p: &TempProject, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(p.path())
        .args(args)
        .output()
        .expect("spawn utiny")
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
    run_cli(p, &args)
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

/// Runs the clang `-std=gnu11` reference and the utiny `--emit exe` lane at
/// both ends of the optimization/safety axes, comparing stdout bytes and exit
/// code byte for byte.
fn assert_runtime_matches_clang(tag: &str, src: &str) {
    let p = TempProject::new(tag, src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    for (safety, cc_arg, opt) in [("off", "-O0", 0u8), ("on", "-O2", 2u8)] {
        let (code, stdout) = utiny_exe(&p, tag, safety, cc_arg, opt);
        assert_eq!(
            stdout,
            ref_stdout,
            "{tag}: utiny stdout (safety={safety}, cc={cc_arg}, opt={opt}) differs from clang -std=gnu11\nref={:?}\nutiny={:?}",
            String::from_utf8_lossy(&ref_stdout),
            String::from_utf8_lossy(&stdout)
        );
        assert_eq!(
            code, ref_code,
            "{tag}: exit code differs (safety={safety}, cc={cc_arg}, opt={opt})"
        );
    }
}

fn nm_has_symbol(obj: &Path, name: &str) -> bool {
    let obj_str = obj.to_string_lossy().into_owned();
    let out = run_prog(
        obj.parent().expect("obj parent"),
        "nm",
        &["--defined-only", &obj_str],
    );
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

fn asm_line<'a>(text: &'a str, marker: &str) -> &'a str {
    text.lines()
        .find(|line| line.contains(marker))
        .unwrap_or_else(|| panic!("generated C has no asm line containing {marker}:\n{text}"))
}

/// C1E-01: the confirmed a15 miscompilation, source verbatim without `&`:
/// `[t] "=r"(got)` must not reuse the address registers of `[out] "=m"(s)` /
/// `[in] "m"(s)`. Covered across `--safety-checks off/on` x `--cc-arg
/// -O0/-O2` x `--opt-level 0..3` and matched against clang byte for byte.
#[test]
fn c1e_01_a15_main_shape_matches_clang_matrix() {
    let src = r##"#include <stdio.h>
struct S { unsigned char a; unsigned char b; };
int main(void) {
    struct S s; s.a = 0x10; s.b = 0x20;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl %[in], %[t]\n\tmovb $0x77, 1%[out]"
        : [t] "=r"(got), [out] "=m"(s) : [in] "m"(s) : "memory");
    printf("%u %u %u\n", got, s.a, s.b);
    return 0;
}
"##;
    let p = TempProject::new("a15-matrix", src);
    let (ref_code, ref_stdout) = clang_reference(&p, src);
    assert_eq!(ref_code, 0, "clang reference exit code");
    assert_eq!(ref_stdout, b"16 16 119\n", "clang reference output");
    for safety in ["off", "on"] {
        for cc_arg in ["-O0", "-O2"] {
            for opt in 0u8..=3 {
                let (code, stdout) = utiny_exe(&p, "a15", safety, cc_arg, opt);
                assert_eq!(
                    stdout, ref_stdout,
                    "a15: stdout differs (safety={safety}, cc={cc_arg}, opt={opt})"
                );
                assert_eq!(
                    code, ref_code,
                    "a15: exit code differs (safety={safety}, cc={cc_arg}, opt={opt})"
                );
            }
        }
    }
}

/// C1E-02 shape (a): scalar `=m` output used after a register output is
/// written; the register output must not clobber the address register.
#[test]
fn c1e_02_scalar_m_output_after_register_output_matches_clang() {
    let src = r##"#include <stdio.h>
int main(void) {
    unsigned int slot = 0x11223344u;
    unsigned int got = 0;
    __asm__ __volatile__(
        "movl $0x55aa55aa, %[t]\n\t"
        "movl $0x0badf00d, %[o]"
        : [t] "=r"(got), [o] "=m"(slot));
    printf("%x %x\n", got, slot);
    return 0;
}
"##;
    assert_runtime_matches_clang("scalar-m-out", src);
}

/// C1E-03 shape (b): aggregate `m` input read after a register output is
/// written.
#[test]
fn c1e_03_aggregate_m_input_after_register_output_matches_clang() {
    let src = r##"#include <stdio.h>
struct S { unsigned char a; unsigned char b; };
int main(void) {
    struct S s; s.a = 0x10; s.b = 0x20;
    unsigned int first = 0, second = 0;
    __asm__ __volatile__(
        "movl $0x1234, %[f]\n\t"
        "movzbl %[in], %[g]"
        : [f] "=r"(first), [g] "=r"(second) : [in] "m"(s));
    printf("%x %u\n", first, second);
    return 0;
}
"##;
    assert_runtime_matches_clang("agg-m-in", src);
}

/// C1E-04 shape (c): array `m` input read after a register output is written.
#[test]
fn c1e_04_array_m_input_after_register_output_matches_clang() {
    let src = r##"#include <stdio.h>
int main(void) {
    unsigned char a[4] = {0x11, 0x22, 0x33, 0x44};
    unsigned int first = 0, second = 0;
    __asm__ __volatile__(
        "movl $0x5678, %[f]\n\t"
        "movzbl %[in], %[g]"
        : [f] "=r"(first), [g] "=r"(second) : [in] "m"(a));
    printf("%x %u\n", first, second);
    return 0;
}
"##;
    assert_runtime_matches_clang("array-m-in", src);
}

/// C1E-05 shape (d): struct `=m` output plus two register outputs.
#[test]
fn c1e_05_struct_m_output_with_two_register_outputs_matches_clang() {
    let src = r##"#include <stdio.h>
struct Pair { unsigned int a; unsigned int b; };
int main(void) {
    struct Pair p; p.a = 0; p.b = 0;
    unsigned int x = 0, y = 0;
    __asm__ __volatile__(
        "movl $0x11111111, %[x]\n\t"
        "movl $0x22222222, %[y]\n\t"
        "movl $0x33333333, %[s]"
        : [x] "=r"(x), [y] "=r"(y), [s] "=m"(p));
    printf("%x %x %x %x\n", x, y, p.a, p.b);
    return 0;
}
"##;
    assert_runtime_matches_clang("struct-m-out", src);
}

/// C1E-06 shape (e): `+m` scalar output with an unbound `"=r"` output.
#[test]
fn c1e_06_plus_m_scalar_with_register_output_matches_clang() {
    let src = r##"#include <stdio.h>
int main(void) {
    unsigned int m = 0x10;
    unsigned int got = 0;
    __asm__ __volatile__(
        "movl $0x7777, %[t]\n\t"
        "addl $1, %[m]"
        : [t] "=r"(got), [m] "+m"(m));
    printf("%x %x\n", got, m);
    return 0;
}
"##;
    assert_runtime_matches_clang("plus-m-out", src);
}

/// C1E-07 shape (f): `"=rm"` output alternative stays correct with a memory
/// operand, and emits as `"=&rm"`.
#[test]
fn c1e_07_rm_output_alternative_matches_clang() {
    let src = r##"#include <stdio.h>
int main(void) {
    unsigned int in = 0x99;
    unsigned int out = 0x1234;
    unsigned int got = 0;
    __asm__ __volatile__(
        "movl %[i], %[o]\n\t"
        "movl $0x8888, %[t]"
        : [t] "=r"(got), [o] "=rm"(out)
        : [i] "r"(in));
    printf("%x %x %x\n", got, out, in);
    return 0;
}
"##;
    assert_runtime_matches_clang("rm-out", src);
}

/// C1E-08: generated constraint text. Unbound `=` register alternatives get
/// `&` (including `"=rm"` and comma alternatives), bound (`"0"`, fixed
/// `a`/`d`), `+`, and already-`&` outputs stay verbatim; an `"r"` input-only
/// asm stays byte-identical, while a scalar `"m"` input is a typed deref
/// since r19-c1i (input-only asm still has no output to rewrite).
#[test]
fn c1e_08_generated_constraint_text_rewrites_only_unbound_outputs() {
    let src = r##"unsigned int c1e_unbound_r(unsigned int *p) {
    unsigned int out = 0;
    __asm__ __volatile__("# C1E-UNBOUND-R\n\tmovl %[i], %[o]"
        : [o] "=r"(out) : [i] "m"(*p));
    return out;
}

unsigned int c1e_unbound_rm(unsigned int *p) {
    unsigned int out = 0;
    __asm__ __volatile__("# C1E-UNBOUND-RM\n\tmovl %[i], %[o]"
        : [o] "=rm"(out) : [i] "m"(*p));
    return out;
}

unsigned int c1e_unbound_alts(unsigned int *p) {
    unsigned int out = 0;
    __asm__ __volatile__("# C1E-UNBOUND-ALTS\n\tmovl %[i], %[o]"
        : [o] "=r,=m"(out) : [i] "r,r"(*p));
    return out;
}

unsigned int c1e_already(unsigned int *p) {
    unsigned int out = 0;
    __asm__ __volatile__("# C1E-ALREADY\n\tmovl %[i], %[o]"
        : [o] "=&r"(out) : [i] "m"(*p));
    return out;
}

unsigned int c1e_plus_r(unsigned int v, unsigned int *p) {
    __asm__ __volatile__("# C1E-PLUS-R\n\taddl %[i], %[o]"
        : [o] "+r"(v) : [i] "m"(*p));
    return v;
}

unsigned int c1e_bound_zero(unsigned int v, unsigned int *p) {
    unsigned int out = 0;
    __asm__ __volatile__("# C1E-BOUND-ZERO\n\tmovl %[i], %[o]"
        : [o] "=r"(out) : "0"(v), [i] "m"(*p));
    return out;
}

unsigned int c1e_bound_div(unsigned int n, unsigned int d, unsigned int *p) {
    unsigned int q = 0, r = 0;
    __asm__ __volatile__("# C1E-BOUND-DIV\n\tdivl %[div]"
        : "=a"(q), "=d"(r)
        : "a"(n), "d"(0u), [div] "r"(d), [g] "m"(*p));
    return q ^ r;
}

void c1e_no_deref_r(unsigned int v) {
    __asm__ __volatile__("# C1E-NO-DEREF-R\n\tnop" : : "r"(v));
}

void c1e_no_deref_m(unsigned int v) {
    __asm__ __volatile__("# C1E-NO-DEREF-M\n\tnop" : : "m"(v));
}

void c1e_clobber_only(void) {
    __asm__ __volatile__("# C1E-CLOBBER-ONLY\n\tnop" : : : "memory");
}
"##;
    let p = TempProject::new("text-shapes", src);
    let out = run_build(&p, &["--emit", "c11", "--error-format", "short"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11 emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");

    let unbound_r = asm_line(&text, "C1E-UNBOUND-R");
    assert!(unbound_r.contains(r##"[o] "=&r"(*"##), "{unbound_r}");
    assert!(!unbound_r.contains(r##""=r"(*"##), "{unbound_r}");

    let unbound_rm = asm_line(&text, "C1E-UNBOUND-RM");
    assert!(unbound_rm.contains(r##"[o] "=&rm"(*"##), "{unbound_rm}");

    let unbound_alts = asm_line(&text, "C1E-UNBOUND-ALTS");
    assert!(
        unbound_alts.contains(r##"[o] "=&r,=&m"(*"##),
        "{unbound_alts}"
    );

    let already = asm_line(&text, "C1E-ALREADY");
    assert!(already.contains(r##"[o] "=&r"(*"##), "{already}");
    assert!(!already.contains("=&&r"), "{already}");

    let plus_r = asm_line(&text, "C1E-PLUS-R");
    assert!(plus_r.contains(r##"[o] "+r"(*"##), "{plus_r}");
    assert!(
        !plus_r.contains("=&r") && !plus_r.contains("+&r"),
        "{plus_r}"
    );

    let bound_zero = asm_line(&text, "C1E-BOUND-ZERO");
    assert!(bound_zero.contains(r##"[o] "=r"(*"##), "{bound_zero}");
    assert!(!bound_zero.contains("=&r"), "{bound_zero}");

    let bound_div = asm_line(&text, "C1E-BOUND-DIV");
    assert!(bound_div.contains(r##""=a"(*"##), "{bound_div}");
    assert!(bound_div.contains(r##""=d"(*"##), "{bound_div}");
    assert!(
        !bound_div.contains("=&a") && !bound_div.contains("=&d"),
        "{bound_div}"
    );

    let no_deref_r = asm_line(&text, "C1E-NO-DEREF-R");
    assert!(no_deref_r.contains(r##":  : "r"(v"##), "{no_deref_r}");
    assert!(!no_deref_r.contains('&'), "{no_deref_r}");

    let no_deref_m = asm_line(&text, "C1E-NO-DEREF-M");
    assert!(
        no_deref_m.contains(r##":  : "m"(*(uint32_t *)v"##),
        "{no_deref_m}"
    );
    assert!(!no_deref_m.contains('&'), "{no_deref_m}");

    let clobber_only = asm_line(&text, "C1E-CLOBBER-ONLY");
    assert!(
        clobber_only.contains(r##":  :  : "memory""##),
        "{clobber_only}"
    );
}

/// C1E-09: the division idiom (`"=a"`/`"=d"` tied to `"a"`/`"d"` inputs) in
/// an asm that also carries an `m` operand keeps working at runtime.
#[test]
fn c1e_09_bound_division_idiom_with_memory_operand_matches_clang() {
    let src = r##"#include <stdio.h>
static void divmod(unsigned int n, unsigned int d, unsigned int guard,
                   unsigned int *q_out, unsigned int *r_out)
{
    unsigned int q = 0, r = 0;
    __asm__ __volatile__(
        "divl %[div]"
        : "=a"(q), "=d"(r)
        : "a"(n), "d"(0u), [div] "r"(d), [g] "m"(guard));
    *q_out = q;
    *r_out = r;
}
int main(void)
{
    unsigned int q = 0, r = 0;
    divmod(1000u, 7u, 0x1234u, &q, &r);
    printf("%u %u\n", q, r);
    return 0;
}
"##;
    assert_runtime_matches_clang("bound-div", src);
}

/// C1E-10: a `"0"` match-bound `"=r"` output in an asm with an `m` operand
/// keeps its register tie and works at runtime.
#[test]
fn c1e_10_bound_zero_match_with_memory_operand_matches_clang() {
    let src = r##"#include <stdio.h>
static unsigned int add_guard(unsigned int v, unsigned int guard)
{
    unsigned int out = 0;
    __asm__ __volatile__(
        "addl $1, %[o]\n\t"
        "addl %[g], %[o]"
        : [o] "=r"(out)
        : "0"(v), [g] "m"(guard));
    return out;
}
int main(void)
{
    printf("%u\n", add_guard(41u, 9u));
    return 0;
}
"##;
    assert_runtime_matches_clang("bound-zero", src);
}

/// C1E-11: several early-clobber `"=r"` outputs plus two aggregate memory
/// operands must still compile at `-O0` and `-O2` (no "more registers than
/// available").
#[test]
fn c1e_11_register_pressure_multiple_outputs_two_memory_operands_compile() {
    let src = r##"struct P { unsigned int a; unsigned int b; };
void c1e_pressure(struct P *pin, struct P *pout, unsigned int *r)
{
    unsigned int a0 = 0, a1 = 0, a2 = 0, a3 = 0;
    __asm__ __volatile__(
        "movl %5, %0\n\t"
        "movl 4%5, %1\n\t"
        "movl $0x11, %2\n\t"
        "movl $0x22, %3\n\t"
        "movl $0x3333, %4\n\t"
        "movl $0x4444, 4%4"
        : "=r"(a0), "=r"(a1), "=r"(a2), "=r"(a3), "=m"(*pout)
        : "m"(*pin));
    r[0] = a0; r[1] = a1; r[2] = a2; r[3] = a3;
}
"##;
    let p = TempProject::new("pressure", src);
    p.write(
        "project.json",
        r##"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"##,
    );
    for (tag, opt) in [("o0", "-O0"), ("o2", "-O2")] {
        let out_name = format!("pressure-{tag}.o");
        let out = run_build(
            &p,
            &["--emit", "obj", "--safety-checks", "off", "--cc-arg", opt],
            &out_name,
        );
        assert!(
            out.status.success(),
            "register pressure must compile at {opt}: {}",
            combined(&out)
        );
        assert!(
            nm_has_symbol(&p.path().join(&out_name), "c1e_pressure"),
            "object must define c1e_pressure ({opt})"
        );
    }
}

/// C1E-12: an entry-less module builds an object, and `--jobs 4` is
/// byte-identical to `--full --jobs 1`.
#[test]
fn c1e_12_entryless_object_parallel_matches_full_serial() {
    let src = r##"struct S { unsigned char a; unsigned char b; };
unsigned int c1e_entryless(struct S *p, struct S *out)
{
    unsigned int got = 0;
    __asm__ __volatile__("movzbl %[in], %[t]\n\tmovb $0x77, 1%[o]"
        : [t] "=r"(got), [o] "=m"(*out) : [in] "m"(*p) : "memory");
    return got;
}
"##;
    let p = TempProject::new("entryless-obj", src);
    p.write(
        "project.json",
        r##"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"##,
    );
    let parallel = run_cli(
        &p,
        &[
            "--cache-dir",
            "cache-j4",
            "--jobs",
            "4",
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            TRIPLE,
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cc-arg",
            "-O0",
            "--out",
            "tu-j4.o",
        ],
    );
    assert!(
        parallel.status.success(),
        "--jobs 4 object build failed:\n{}",
        combined(&parallel)
    );
    let serial = run_cli(
        &p,
        &[
            "--cache-dir",
            "cache-j1",
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            TRIPLE,
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--safety-checks",
            "off",
            "--cc-arg",
            "-O0",
            "--full",
            "--jobs",
            "1",
            "--out",
            "tu-j1.o",
        ],
    );
    assert!(
        serial.status.success(),
        "--full --jobs 1 object build failed:\n{}",
        combined(&serial)
    );
    let j4 = fs::read(p.path().join("tu-j4.o")).expect("read j4 object");
    let j1 = fs::read(p.path().join("tu-j1.o")).expect("read j1 object");
    assert_eq!(j4, j1, "--jobs 4 and --full --jobs 1 objects must match");
    assert!(
        nm_has_symbol(&p.path().join("tu-j4.o"), "c1e_entryless"),
        "object must define c1e_entryless"
    );
}

// ============================================================================
// r19-c1h: early-clobber `&` is only emitted for multi-instruction templates.
// On x86 a single instruction reads every source operand (including the base
// registers of memory operands) before writing its destination, so it has no
// early-clobber hazard; adding `&` there made legal single-instruction
// programs with many register outputs fail register allocation. Test IDs
// C1H-01..06.
// ============================================================================

const C1H_PRESSURE_SRC: &str = r##"#include <stdio.h>
struct S { unsigned int a, b; };
int main(void) {
    struct S m0 = {0, 0}, m1 = {0, 0};
    unsigned int i0 = 0x10, i1 = 0x20;
    unsigned int o0=0,o1=0,o2=0,o3=0,o4=0,o5=0,o6=0,o7=0,o8=0,o9=0,o10=0;
    __asm__ __volatile__("movl %13, %0"
        : "=r"(o0), "=r"(o1), "=r"(o2), "=r"(o3), "=r"(o4), "=r"(o5), "=r"(o6),
          "=r"(o7), "=r"(o8), "=r"(o9), "=r"(o10),
          "=m"(m0), "=m"(m1)
        : "r"(i0), "r"(i1)
        : "memory");
    printf("%u\n", o0);
    return 0;
}
"##;

/// C1H-01: a single-instruction template with 11 `"=r"` outputs, two `"=m"`
/// outputs and two `"r"` inputs compiles at `-O0` and `-O2` and runs
/// (clang 21 accepts the source; c1e's unconditional `&` exhausted
/// registers and failed with "inline assembly requires more registers than
/// available").
#[test]
fn c1h_01_single_instruction_eleven_outputs_compile_and_run() {
    assert_runtime_matches_clang("c1h-pressure", C1H_PRESSURE_SRC);
}

/// C1H-02: the single-instruction pressure shape emits no `&` on its
/// unbound outputs.
#[test]
fn c1h_02_single_instruction_generated_text_has_no_early_clobber() {
    let p = TempProject::new("c1h-pressure-text", C1H_PRESSURE_SRC);
    let out = run_build(&p, &["--emit", "c11", "--error-format", "short"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11 emit must accept the single-instruction shape: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    let line = asm_line(&text, "movl %13, %0");
    assert!(line.contains(r##""=r"(*"##), "{line}");
    assert!(
        !line.contains('&'),
        "single instruction must not add `&`: {line}"
    );
}

/// C1H-03: multi-instruction templates separated by a newline, a semicolon
/// or CRLF still get the early-clobber `&`.
#[test]
fn c1h_03_multi_instruction_templates_keep_early_clobber() {
    let src = r##"unsigned int c1h_nl(unsigned int *p) {
    unsigned int out = 0;
    __asm__ __volatile__("nop\n\t# C1H-NL"
        : "=r"(out) : "m"(*p));
    return out;
}

unsigned int c1h_semi(unsigned int *p) {
    unsigned int out = 0;
    __asm__ __volatile__("nop; # C1H-SEMI"
        : "=r"(out) : "m"(*p));
    return out;
}

unsigned int c1h_crlf(unsigned int *p) {
    unsigned int out = 0;
    __asm__ __volatile__("nop\r\n# C1H-CRLF"
        : "=r"(out) : "m"(*p));
    return out;
}
"##;
    let p = TempProject::new("c1h-multi-sep", src);
    p.write(
        "project.json",
        r##"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"##,
    );
    let out = run_build(&p, &["--emit", "c11", "--error-format", "short"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11 emit must accept multi-instruction separators: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    for marker in ["C1H-NL", "C1H-SEMI", "C1H-CRLF"] {
        let line = asm_line(&text, marker);
        assert!(
            line.contains(r##""=&r"(*"##),
            "{marker}: missing `&`: {line}"
        );
        assert!(
            !line.contains(r##""=r"(*"##),
            "{marker}: `&` missing: {line}"
        );
    }
}

/// C1H-04: the LIR `template` string holds the decoded newline and tab (not
/// a backslash followed by `n`); the multi-instruction detection relies on
/// this representation.
#[test]
fn c1h_04_lir_template_keeps_real_newline() {
    let src = r##"unsigned int c1h_nl_ir(unsigned int v) {
    unsigned int out = 0;
    __asm__ __volatile__("movl $1, %0\n\tnop" : "=r"(out) : "0"(v));
    return out;
}
int main(void) { return (int)c1h_nl_ir(1); }
"##;
    let p = TempProject::new("c1h-ir-newline", src);
    p.write(
        "project.json",
        r##"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"##,
    );
    let input = ProjectInput::from_manifest_file(p.path().join("project.json")).expect("manifest");
    let built = Session::new().build(&input).expect("IR build must succeed");
    let program = match &built.program {
        CompiledProgram::V2(v) => v.program(),
        _ => panic!("expected V2"),
    };
    let mut templates = Vec::new();
    for f in program
        .functions
        .iter()
        .chain(program.lazy_functions.values())
    {
        for block in &f.blocks {
            for inst in &block.instructions {
                if let InstructionV2::AsmAt { template, .. } = inst {
                    templates.push(template.clone());
                }
            }
        }
    }
    assert_eq!(
        templates,
        vec!["movl $1, %0\n\tnop".to_string()],
        "LIR template must hold a real newline and tab"
    );
    assert!(templates[0].contains('\n'));
    assert!(!templates[0].contains("\\n"));
}

/// C1H-05: the a15 multi-instruction main shape (the reason `&` exists) is
/// still correct.
#[test]
fn c1h_05_a15_main_shape_still_correct() {
    let src = r##"#include <stdio.h>
struct S { unsigned char a; unsigned char b; };
int main(void) {
    struct S s; s.a = 0x10; s.b = 0x20;
    unsigned int got = 0;
    __asm__ __volatile__("movzbl %[in], %[t]\n\tmovb $0x77, 1%[out]"
        : [t] "=r"(got), [out] "=m"(s) : [in] "m"(s) : "memory");
    printf("%u %u %u\n", got, s.a, s.b);
    return 0;
}
"##;
    assert_runtime_matches_clang("c1h-a15", src);
}

/// C1H-06: single-instruction `cpuid`/`rdmsr`/numeric-bound shapes emit the
/// same text as r18 (no `&` on any output). The expected lines were captured
/// from `utiny-r18` on the exact fixture below; the scalar `m` input shape
/// changed in r19-c1i to a typed deref of the pointer (`*(uint32_t *)v14`),
/// matching the r19-c1i contract instead of r18's value copy.
#[test]
fn c1h_06_single_instruction_text_matches_r18_byte_for_byte() {
    let src = r##"unsigned int c1h_cpuid(unsigned int leaf) {
    unsigned int a = 0, b = 0, c = 0, d = 0;
    __asm__ __volatile__("cpuid"
        : "=a"(a), "=b"(b), "=c"(c), "=d"(d)
        : "a"(leaf), "c"(0u));
    return a ^ b ^ c ^ d;
}
unsigned int c1h_rdmsr(unsigned int msr) {
    unsigned int lo = 0, hi = 0;
    __asm__ __volatile__("rdmsr"
        : "=a"(lo), "=d"(hi)
        : "c"(msr));
    return lo ^ hi;
}
unsigned int c1h_bound(unsigned int v) {
    unsigned int out = 0;
    __asm__ __volatile__("addl %1, %0"
        : "=r"(out) : "0"(v));
    return out;
}
unsigned int c1h_unbound(unsigned int *p) {
    unsigned int out = 0;
    __asm__ __volatile__("xorl %1, %0"
        : "=r"(out) : "m"(*p));
    return out;
}
"##;
    let p = TempProject::new("c1h-r18-text", src);
    p.write(
        "project.json",
        r##"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["tu.c"],"stdlib":false}"##,
    );
    let out = run_build(&p, &["--emit", "c11", "--error-format", "short"], "gen.c");
    assert!(
        out.status.success(),
        "entry-less c11 emit must succeed: {}",
        combined(&out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert_eq!(
        asm_line(&text, "\"cpuid\""),
        r#"    __asm__ __volatile__("cpuid" : "=a"(*(uint32_t *)v49), "=b"(*(uint32_t *)v50), "=c"(*(uint32_t *)v51), "=d"(*(uint32_t *)v52) : "a"(v54), "c"(v55));"#,
    );
    assert_eq!(
        asm_line(&text, "\"rdmsr\""),
        r#"    __asm__ __volatile__("rdmsr" : "=a"(*(uint32_t *)v29), "=d"(*(uint32_t *)v30) : "c"(v32));"#,
    );
    assert_eq!(
        asm_line(&text, "\"addl %1, %0\""),
        r#"    __asm__ __volatile__("addl %1, %0" : "=r"(*(uint32_t *)v19) : "0"(v21));"#,
    );
    assert_eq!(
        asm_line(&text, "\"xorl %1, %0\""),
        r#"    __asm__ __volatile__("xorl %1, %0" : "=r"(*(uint32_t *)v13) : "m"(*(uint32_t *)v14));"#,
    );
}
