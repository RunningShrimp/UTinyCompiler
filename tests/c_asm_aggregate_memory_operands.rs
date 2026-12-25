//! r19-c1b (wall A in the r18 L2 analysis): aggregate asm operands are
//! accepted only as strict GNU memory operands.
//!
//! The kernel passes packed structs and fixed-size arrays/structs to inline
//! assembly through `"m"`, `"=m"` and `"+m"` (`lgdt`, `sgdt`, `clwb`,
//! `invpcid`). LIR has no aggregate type (aggregates are pointers to stack
//! memory), so each accepted operand carries its byte size and `c11-emit`
//! prints `*(unsigned char (*)[n])vR`, giving clang the whole object and its
//! exact size. Lvalue input operands and outputs/read-write operands all use
//! the original lvalue address; only a non-lvalue aggregate input uses a
//! copy. Every other shape -
//! non-memory constraints (`r`/`rm`/`=r`/`+r`/`i`/`g`...), zero-sized or
//! incomplete aggregates stay rejected; `asm goto` with aggregate operands is
//! lowered and emitted since r19-c5b.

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
        let dir =
            std::env::temp_dir().join(format!("utiny-c-asm-agg-{tag}-{}-{n}", std::process::id()));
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

fn run_prog(cwd: &Path, prog: &str, args: &[&str]) -> Output {
    Command::new(prog)
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn program")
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

/// `lgdt`/`clwb`/`invpcid` plus a union and an array output: each aggregate
/// operand is emitted as `*(unsigned char (*)[n])vR` with its exact byte size,
/// the C text keeps the operand names, and the object lane defines every
/// function.
#[test]
fn aggregate_memory_shapes_emit_array_casts_and_build_object() {
    let src = r#"struct desc_ptr {
    unsigned short size;
    unsigned long address;
} __attribute__((packed));
struct cacheline { char x[64]; };
struct inv_desc { unsigned long d[2]; };
union small_u { unsigned char b[4]; unsigned int w; };

void red_load_gdt(const struct desc_ptr *dtr)
{
    __asm__ __volatile__("lgdt %0" : : "m"(*dtr));
}

void red_clwb(struct cacheline *p)
{
    __asm__ __volatile__("clwb %[x]" : [x] "+m"(*p) : : "memory");
}

void red_invpcid(struct inv_desc *p, unsigned long type)
{
    __asm__ __volatile__("invpcid %[d], %[t]" : : [d] "m"(*p), [t] "r"(type) : "memory");
}

void red_union_m(const union small_u *p)
{
    __asm__ __volatile__("nop" : : "m"(*p));
}

void red_array_out(void)
{
    unsigned char a[8];
    __asm__ __volatile__("nop" : "=m"(a));
}
"#;
    let p = TempProject::new("shapes", src);
    let text_out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        text_out.status.success(),
        "entry-less c11 emit must accept aggregate memory operands: {}",
        combined(&text_out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    for needle in [
        "*(unsigned char (*)[10])v",
        "*(unsigned char (*)[64])v",
        "*(unsigned char (*)[16])v",
        "*(unsigned char (*)[4])v",
        "*(unsigned char (*)[8])v",
        "[x] \"+m\"(*(unsigned char (*)[64])v",
        "[d] \"m\"(*(unsigned char (*)[16])v",
        "lgdt %0",
        "clwb %[x]",
        "invpcid %[d], %[t]",
    ] {
        assert!(
            text.contains(needle),
            "generated C must contain {needle:?}:\n{text}"
        );
    }
    let obj = run_build(
        &p,
        &["--emit", "obj", "--safety-checks", "off", "--cc-arg", "-O0"],
        "tu.o",
    );
    assert!(
        obj.status.success(),
        "aggregate memory shapes must build an object: {}",
        combined(&obj)
    );
    for sym in [
        "red_load_gdt",
        "red_clwb",
        "red_invpcid",
        "red_union_m",
        "red_array_out",
    ] {
        assert!(
            nm_has_symbol(&p.path().join("tu.o"), sym),
            "object must define {sym}"
        );
    }
}

/// Runtime semantics via the emitted C text and a clang-built driver: a
/// lvalue input `m` aggregate reads the source object (the template's store
/// reaches it), `=m` writes the original lvalue, and `+m` reads and writes it.
#[test]
fn aggregate_memory_runtime_semantics() {
    let src = r#"struct pair { unsigned char a; unsigned char b; };

unsigned int red_input_read(unsigned int seed)
{
    struct pair s;
    s.a = (unsigned char)seed;
    s.b = 7;
    unsigned int out = 0;
    __asm__ __volatile__("movzbl %[x], %[o]"
        : [o] "=r"(out) : [x] "m"(s) : "memory");
    return out;
}

unsigned int red_out_write(struct pair *p)
{
    __asm__ __volatile__("movb $0x2a, %[o]" : [o] "=m"(*p) : : "memory");
    return (unsigned int)p->a;
}

unsigned int red_plus_rw(struct pair *p)
{
    __asm__ __volatile__("incb %[v]" : [v] "+m"(*p) : : "memory");
    return (unsigned int)p->a;
}
"#;
    let driver = r#"struct pair { unsigned char a; unsigned char b; };
extern unsigned int red_input_read(unsigned int seed);
extern unsigned int red_out_write(struct pair *p);
extern unsigned int red_plus_rw(struct pair *p);
int main(void)
{
    struct pair p;
    if (red_input_read(5) != 5 || red_input_read(9) != 9) return 11;
    p.a = 0; p.b = 7;
    if (red_out_write(&p) != 0x2a) return 12;
    if (p.a != 0x2a || p.b != 7) return 13;
    p.a = 9; p.b = 3;
    if (red_plus_rw(&p) != 10) return 14;
    if (p.a != 10 || p.b != 3) return 15;
    return 0;
}
"#;
    let p = TempProject::new("runtime", src);
    let text_out = run_build(&p, &["--emit", "c11"], "gen.c");
    assert!(
        text_out.status.success(),
        "entry-less c11 emit must accept aggregate memory operands: {}",
        combined(&text_out)
    );
    let text = fs::read_to_string(p.path().join("gen.c")).expect("read gen.c");
    assert!(
        text.contains("*(unsigned char (*)[2])v"),
        "2-byte pair operands must use the array cast lvalue:\n{text}"
    );
    p.write("driver.c", driver);
    let cc = run_prog(
        p.path(),
        "clang",
        &[
            "-std=gnu11",
            "-O0",
            "-fno-strict-aliasing",
            "-fwrapv",
            "gen.c",
            "driver.c",
            "-o",
            "driver.bin",
        ],
    );
    assert!(
        cc.status.success(),
        "clang must build the generated C with the driver: {}",
        combined(&cc)
    );
    let driver_bin = p.path().join("driver.bin");
    let driver_arg = driver_bin.to_string_lossy().into_owned();
    let run = run_prog(p.path(), &driver_arg, &[]);
    assert!(
        run.status.success(),
        "runtime semantics failed (exit {:?}): {}",
        run.status.code(),
        combined(&run)
    );
}

/// Non-memory constraints are not representable by a pointer + byte count;
/// every one of them stays rejected at LIR time.
#[test]
fn non_memory_constraints_remain_rejected() {
    let inputs = ["r", "rm", "i", "g"];
    for constraint in inputs {
        let src = format!(
            "struct S {{ long x; }};\nvoid neg(struct S *p)\n{{\n    __asm__ __volatile__(\"\" : : \"{constraint}\"(*p));\n}}\n"
        );
        expect_rejected(
            &format!("in-{}", constraint.replace('-', "_")),
            &src,
            "E-LIR-UNSUPPORTED-TYPE",
        );
    }
    for constraint in ["=r", "+r"] {
        let src = format!(
            "struct S {{ long x; }};\nvoid neg(struct S *p)\n{{\n    __asm__ __volatile__(\"\" : \"{constraint}\"(*p));\n}}\n"
        );
        expect_rejected(
            &format!("out-{}", constraint.replace(['=', '+'], "o")),
            &src,
            "E-LIR-UNSUPPORTED-TYPE",
        );
    }
}

/// Zero-sized records and incomplete records stay rejected.
#[test]
fn zero_sized_and_incomplete_aggregates_remain_rejected() {
    expect_rejected(
        "empty-struct",
        "struct Empty {};\nvoid zero(struct Empty *p)\n{\n    __asm__ __volatile__(\"\" : : \"m\"(*p));\n}\n",
        "E-LIR-UNSUPPORTED-TYPE",
    );
    expect_rejected(
        "zero-array",
        "struct Z { char x[0]; };\nvoid zero(struct Z *p)\n{\n    __asm__ __volatile__(\"\" : : \"m\"(*p));\n}\n",
        "E-LIR-UNSUPPORTED-TYPE",
    );
    expect_rejected(
        "incomplete",
        "struct Inc;\nvoid inc(struct Inc *p)\n{\n    __asm__ __volatile__(\"\" : : \"m\"(*p));\n}\n",
        "E-TYPE-INCOMPLETE",
    );
}

/// An aggregate memory operand in `asm goto` is accepted since r19-c5b: the
/// label table becomes the fifth GNU section and the object defines `f`.
#[test]
fn asm_goto_with_aggregate_operand_builds() {
    let src = "struct S { long x; };\nint f(struct S *p)\n{\n    __asm__ __volatile__ goto(\"jmp %l[l_out]\" : : \"m\"(*p) : : l_out);\n    return 1;\nl_out:\n    return 2;\n}\n";
    let p = TempProject::new("goto-agg", src);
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
    assert!(out.status.success(), "goto-agg must build: {msg}");
    let obj = p.path().join("tu.o");
    assert!(obj.exists(), "an accepted build must publish an object");
    assert!(
        nm_has_symbol(&obj, "f"),
        "the object must define f: {}",
        combined(&out)
    );
}

// ============================================================================
// r19-c1d: LIR matches aggregate memory constraints exactly (no trim) and
// the remaining invalid shapes stay rejected. Test IDs C1D-30..35.
// ============================================================================

/// C1D-30: constraints with surrounding whitespace are rejected instead of
/// being trimmed for the LIR check and emitted verbatim (clang rejects any
/// whitespace inside a constraint string).
#[test]
fn whitespace_padded_memory_constraints_are_rejected() {
    let cases = [
        ("out-lead-space", " =m", true),
        ("out-trail-space", "+m ", true),
        ("in-padded", " m ", false),
    ];
    for (tag, constraint, is_output) in cases {
        let src = if is_output {
            format!(
                "struct S {{ long x; }};\nvoid neg(struct S *p)\n{{\n    __asm__ __volatile__(\"\" : \"{constraint}\"(*p));\n}}\n"
            )
        } else {
            format!(
                "struct S {{ long x; }};\nvoid neg(struct S *p)\n{{\n    __asm__ __volatile__(\"\" : : \"{constraint}\"(*p));\n}}\n"
            )
        };
        expect_rejected(tag, &src, "E-LIR-UNSUPPORTED-TYPE");
    }
}

/// C1D-31: empty/combined/non-memory constraints and `_Complex` operands stay
/// rejected.
#[test]
fn other_aggregate_constraint_shapes_are_rejected() {
    for (tag, constraint) in [("empty", ""), ("mr", "mr")] {
        let src = format!(
            "struct S {{ long x; }};\nvoid neg(struct S *p)\n{{\n    __asm__ __volatile__(\"\" : : \"{constraint}\"(*p));\n}}\n"
        );
        expect_rejected(&format!("in-{tag}"), &src, "E-LIR-UNSUPPORTED-TYPE");
    }
    for (tag, constraint) in [("eqg", "=g"), ("eqplusm", "=+m")] {
        let src = format!(
            "struct S {{ long x; }};\nvoid neg(struct S *p)\n{{\n    __asm__ __volatile__(\"\" : \"{constraint}\"(*p));\n}}\n"
        );
        expect_rejected(&format!("out-{tag}"), &src, "E-LIR-UNSUPPORTED-TYPE");
    }
    expect_rejected(
        "complex-m",
        "void neg(_Complex double *p)\n{\n    __asm__ __volatile__(\"\" : : \"m\"(*p));\n}\n",
        "E-LIR-UNSUPPORTED-TYPE",
    );
}

/// C1D-32: duplicate symbolic operand names fail at least on the object lane
/// (clang rejects the emitted asm) and publish no object.
#[test]
fn duplicate_symbolic_operand_names_fail_object_lane() {
    let src = r#"void dup(void)
{
    unsigned char a[4] = {1, 2, 3, 4};
    unsigned char b[4] = {5, 6, 7, 8};
    __asm__ __volatile__("" : [x] "+m"(a) : [x] "m"(b));
}
"#;
    let p = TempProject::new("dup-name", src);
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
        "duplicate symbolic operand name must fail the object lane: {msg}"
    );
    assert!(
        !p.path().join("tu.o").exists(),
        "a failed build must not publish an object"
    );
}
