//! W5-A: GNU conditional expression with omitted middle operand `a ?: b`
//! (GCC manual "Conditionals — Omitted Operands"; semantics confirmed with
//! Ubuntu clang 21.1.8 `-std=gnu11 -O0` x86_64 probes p1/p2/p3/p4 on
//! 2026-12-18: `a ?: b` behaves as `({ typeof(a) _t = (a); _t ? _t : b; })`
//! — a non-zero `a` yields its own value, `a` is evaluated exactly once,
//! `b` is only evaluated when `a == 0`, the result is not an lvalue).
//! Kernel blocker: include/linux/cache.h:130-134
//! `__cacheline_group_begin_aligned(GROUP, ...)` expands
//! `__aligned((__VA_ARGS__ + 0) ?: SMP_CACHE_BYTES)`
//! (include/net/netns/ipv4.h:93 `__cacheline_group_begin_aligned(icmp);`).
//! Baseline failures (utiny @30eebdb, probes k83/k84 2026-12-18):
//! `int arr[(0 + 0) ?: (1 << 6)]` -> E-TYPE-ARRAY-LENGTH
//! "expected integer constant expression"; the aligned() member attribute
//! with the same constant -> E-C11-ATTR-UNSUPPORTED
//! "aligned(...) needs a constant power-of-two argument".
//! The VM stdio shim accepts at most one variadic printf argument per call
//! (lower_stdio_call_fn), so every test prints one value per line.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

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
        let path = std::env::temp_dir().join(format!("utiny-w5a-{tag}-{}", std::process::id()));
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

fn build(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn run_expect_stdout(p: &TempProject, src: &str, expected: &str) {
    let outcome = build(p, "c11-native/0.5", src)
        .unwrap_or_else(|e| panic!("omitted-conditional TU must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// Probe k84 (verbatim): an omitted-middle conditional inside an array
/// length is an integer constant expression folding to 64, so the array
/// holds 64 ints and `sizeof(arr)` is 256 bytes (clang -std=gnu11 -O0
/// p1-verified shape: aligned((0+0) ?: (1<<6)) behaves as aligned(64)).
#[test]
fn k84_array_length_const_folds() {
    let p = TempProject::new("k84");
    let src = "\
#include <stdio.h>
int arr[(0 + 0) ? : (1 << 6)];
int main(void) {
    printf(\"%d\\n\", (int)sizeof(arr));
    return 0;
}
";
    run_expect_stdout(&p, src, "256\n");
}

/// Probe k83 (verbatim shape) plus both cache.h:130-134 expansions of
/// `__cacheline_group_begin_aligned` (`__VA_ARGS__` empty -> aligned(64);
/// `__VA_ARGS__` = 16 -> aligned(16)). Layout values measured with clang
/// (probe p1, 2026-12-18): sizeof/_Alignof 64/64 and 16/16, offsetof
/// credit 0 in both structs.
#[test]
fn k83_aligned_member_layout_matches_clang() {
    let p = TempProject::new("k83");
    let src = "\
#include <stdio.h>
struct S0 {
\tstruct {} __cacheline_group_begin__icmp __attribute__((aligned((0 + 0) ?: (1 << 6))));
\tunsigned int icmp_global_credit;
};
struct S16 {
\tstruct {} __cacheline_group_begin__icmp __attribute__((aligned((16 + 0) ?: (1 << 6))));
\tunsigned int icmp_global_credit;
};
int main(void) {
    printf(\"%d\\n\", (int)sizeof(struct S0));
    printf(\"%d\\n\", (int)_Alignof(struct S0));
    printf(\"%d\\n\", (int)__builtin_offsetof(struct S0, icmp_global_credit));
    printf(\"%d\\n\", (int)sizeof(struct S16));
    printf(\"%d\\n\", (int)_Alignof(struct S16));
    return 0;
}
";
    run_expect_stdout(&p, src, "64\n64\n0\n16\n16\n");
}

/// A non-zero constant takes its own value, not 1 (folds `a ?: b` into
/// `a ? 1 : b` fails here); zero takes the right operand. clang probe p2:
/// `1 1 1 1 9`.
#[test]
fn nonzero_constant_takes_own_value() {
    let p = TempProject::new("nonzero");
    let src = "\
#include <stdio.h>
int main(void) {
    printf(\"%d\\n\", (8 ?: 64) == 8);
    printf(\"%d\\n\", (1 ?: 64) == 1);
    printf(\"%d\\n\", (-3 ?: 7) == -3);
    printf(\"%d\\n\", (0 ?: 7) == 7);
    printf(\"%d\\n\", 0 ?: 9);
    return 0;
}
";
    run_expect_stdout(&p, src, "1\n1\n1\n1\n9\n");
}

/// Runtime evaluation happens exactly once for `a` and lazily for `b`
/// (rendering as `a ? a : b` re-evaluates and fails the call counters).
/// clang probe p2: f(3)?:7 -> 3 with calls=1; f(0)?:7 -> 7 with calls=2;
/// f(1)?:g() -> 1 with gcalls=0 and calls=3.
#[test]
fn runtime_single_evaluation() {
    let p = TempProject::new("once");
    let src = "\
#include <stdio.h>
int calls = 0;
int gcalls = 0;
int f(int x) { calls++; return x; }
int g(void) { gcalls++; return 5; }
int main(void) {
    printf(\"%d\\n\", f(3) ?: 7);
    printf(\"%d\\n\", calls);
    printf(\"%d\\n\", f(0) ?: 7);
    printf(\"%d\\n\", calls);
    printf(\"%d\\n\", f(1) ?: g());
    printf(\"%d\\n\", gcalls);
    printf(\"%d\\n\", calls);
    return 0;
}
";
    run_expect_stdout(&p, src, "3\n1\n7\n2\n1\n0\n3\n");
}

/// Type rules match the equivalent `a ? a : b`: usual arithmetic
/// conversions between the operands (long wins over int, clang probe p2
/// `sizeof(l ?: i) == sizeof(long)` and the same under typeof), pointer
/// with null pointer constant, decayed right operand. clang probe p2:
/// `1 1 1 120`.
#[test]
fn type_rules_match_ternary() {
    let p = TempProject::new("types");
    let src = "\
#include <stdio.h>
int main(void) {
    long l = 5;
    int i = 0;
    printf(\"%d\\n\", (int)(sizeof(l ?: i) == sizeof(long)));
    typeof(l ?: i) t = 0;
    printf(\"%d\\n\", (int)(sizeof(t) == sizeof(long)));
    int a[2];
    int *p = a ?: 0;
    printf(\"%d\\n\", p == &a[0]);
    char *r = (char *)0 ?: \"x\";
    printf(\"%d\\n\", r[0]);
    return 0;
}
";
    run_expect_stdout(&p, src, "1\n1\n1\n120\n");
}

/// Every integer-constant context accepts `0 ?: k`: case label (clang
/// probe p4 2026-12-18: `case 0 ?: 5:` folds to the single label 5, so
/// pick(0)=44 pick(5)=42 pick(7)=43), enum value E=7, bitfield width 3
/// (holds 7), _Static_assert passes, static initializer 9.
#[test]
fn constant_contexts_all_fold() {
    let p = TempProject::new("consts");
    let src = "\
#include <stdio.h>
_Static_assert((0 ?: 5) == 5, \"omitted condition folds\");
enum { E = 0 ?: 7 };
struct BF { unsigned b : (0 ?: 3); };
static int sg = 0 ?: 9;
int pick(int v) { switch (v) { case 0 ?: 5: return 42; case 7: return 43; } return 44; }
int main(void) {
    printf(\"%d\\n\", pick(0));
    printf(\"%d\\n\", pick(5));
    printf(\"%d\\n\", pick(7));
    printf(\"%d\\n\", E);
    struct BF x;
    x.b = 7;
    printf(\"%d\\n\", (int)x.b);
    printf(\"%d\\n\", sg);
    return 0;
}
";
    run_expect_stdout(&p, src, "44\n42\n43\n7\n7\n9\n");
}

/// File-scope `int g = 0 ?: 9;` through the entry-less c11-emit obj
/// channel must produce the same data bytes as clang -O0 (int 9,
/// little-endian, 4 bytes in .data).
#[test]
fn file_scope_data_bytes_match_clang() {
    let p = TempProject::new("obj");
    p.write("tu.c", "int g = 0 ?: 9;\n");
    p.write(
        "project.json",
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"tu.c\"],\"stdlib\":false}",
    );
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
        "utiny --emit obj must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let clang = Command::new("clang")
        .current_dir(&p.0)
        .args([
            "--target=x86_64-unknown-linux-gnu",
            "-O0",
            "-c",
            "-o",
            "ref.o",
            "tu.c",
        ])
        .output()
        .expect("spawn clang");
    assert!(
        clang.status.success(),
        "clang reference compile must succeed: {}",
        String::from_utf8_lossy(&clang.stderr)
    );
    let utiny_data = dump_section(&p.0, "utiny.o", ".data");
    let ref_data = dump_section(&p.0, "ref.o", ".data");
    assert_eq!(
        utiny_data, ref_data,
        "file-scope `int g = 0 ?: 9;` data bytes must match clang"
    );
    assert_eq!(utiny_data, [9u8, 0, 0, 0], "g must hold int 9 (LE)");
}

/// Malformed / ill-typed forms are rejected like clang (all rejected with
/// rc=1 by clang -std=gnu11, probe p3 2026-12-18):
/// (a) missing third operand "expected expression";
/// (b) `(void)0 ?: 1` "used type 'void' where arithmetic or pointer type
///     is required";
/// (c) `int a[n ?: 4]` is a VLA for clang (rc=0) and must behave exactly
///     like plain `int a[n]` in utiny (same accept/reject outcome, never
///     a panic).
#[test]
fn error_forms_rejected_like_clang() {
    let p = TempProject::new("err");
    let missing = build(
        &p,
        "c11-native/0.5",
        "int main(void){int x; return (int)(x ?:);}\n",
    );
    assert!(
        missing.is_err(),
        "`x ?:` without a third operand must be rejected (clang: expected expression)"
    );
    let void_cond = build(
        &p,
        "c11-native/0.5",
        "int main(void){return (int)((void)0 ?: 1);}\n",
    );
    match void_cond {
        Err(e) => assert!(
            e.contains("E-TYPE-OPERATOR"),
            "void omitted operand must fail type check, got: {e}"
        ),
        Ok(_) => panic!("(void)0 ?: 1 must be rejected (clang: void where arithmetic required)"),
    }
    let vla_omitted = build(
        &p,
        "c11-native/0.5",
        "int f(int n){int a[n ?: 4]; return (int)sizeof(a);}\nint main(void){return f(3);}\n",
    );
    let vla_plain = build(
        &p,
        "c11-native/0.5",
        "int f(int n){int a[n]; return (int)sizeof(a);}\nint main(void){return f(3);}\n",
    );
    assert_eq!(
        vla_omitted.is_err(),
        vla_plain.is_err(),
        "`n ?: 4` array length must behave like plain `n` (VLA); omitted={:?} plain={:?}",
        vla_omitted.as_ref().err(),
        vla_plain.as_ref().err()
    );
}

fn dump_section(dir: &Path, obj: &str, section: &str) -> Vec<u8> {
    let raw = dir.join(format!("dump{obj}{}", section.replace('.', "_")));
    let out = Command::new("objcopy")
        .current_dir(dir)
        .args([
            "--dump-section",
            &format!(
                "{section}={}",
                raw.file_name().expect("file name").to_string_lossy()
            ),
            obj,
        ])
        .output()
        .expect("spawn objcopy");
    assert!(
        out.status.success(),
        "objcopy --dump-section {section} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    fs::read(&raw).expect("read dumped section bytes")
}
