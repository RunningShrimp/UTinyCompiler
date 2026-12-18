//! K-11 (2026-12-18): runtime lowering of the GNU bit-count builtins for the
//! `c11-native/0.5` profile. When the operand is not an integer constant,
//! `__builtin_{clz,ctz,ffs,popcount,parity,clrsb}{,_l,_ll}` and
//! `__builtin_abs` must type-check in function bodies and lower to
//! branchless SWAR integer arithmetic whose values are per-value equal to
//! `clang -std=gnu11 -O0` (x86_64, LP64). Constant contexts keep the W5-F
//! folding (tests/c_builtin_bitops_const.rs, unchanged). Strict TDD (R2):
//! before the fix every runtime case fails with `E-C11-DECLARATION`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-k11-{tag}-{}", std::process::id()));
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

fn build_outcome(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn build(p: &TempProject, profile: &str, src: &str) -> Result<String, String> {
    build_outcome(p, profile, src).map(|_| "built".to_owned())
}

fn run_vm_stdout(p: &TempProject, src: &str) -> String {
    let outcome =
        build_outcome(p, "c11-native/0.5", src).unwrap_or_else(|e| panic!("must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    String::from_utf8(exec.stdout).expect("stdout must be utf-8")
}

fn run_vm_expect_stdout(p: &TempProject, src: &str, expected: &str) {
    let stdout = run_vm_stdout(p, src);
    assert_eq!(stdout, expected);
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

/// TEST-K11-01 C source: 19 wrappers, each taking its operand through a
/// parameter (never a compile-time constant), over the 11-value set
/// {1, 2, 3, 5, 0x40, 1<<(W-1), 1<<(W-2), 0x0055..55, 0x7FFF..FF,
/// 0xFFFF..FF, MSB|LSB}; one printf per value.
const TABLE_SRC: &[&str] = &[
    "#include <stdio.h>",
    "static int f_clz(unsigned int x) { return __builtin_clz(x); }",
    "static int f_clzl(unsigned long x) { return __builtin_clzl(x); }",
    "static int f_clzll(unsigned long long x) { return __builtin_clzll(x); }",
    "static int f_ctz(unsigned int x) { return __builtin_ctz(x); }",
    "static int f_ctzl(unsigned long x) { return __builtin_ctzl(x); }",
    "static int f_ctzll(unsigned long long x) { return __builtin_ctzll(x); }",
    "static int f_ffs(int x) { return __builtin_ffs(x); }",
    "static int f_ffsl(long x) { return __builtin_ffsl(x); }",
    "static int f_ffsll(long long x) { return __builtin_ffsll(x); }",
    "static int f_popcount(unsigned int x) { return __builtin_popcount(x); }",
    "static int f_popcountl(unsigned long x) { return __builtin_popcountl(x); }",
    "static int f_popcountll(unsigned long long x) { return __builtin_popcountll(x); }",
    "static int f_parity(unsigned int x) { return __builtin_parity(x); }",
    "static int f_parityl(unsigned long x) { return __builtin_parityl(x); }",
    "static int f_parityll(unsigned long long x) { return __builtin_parityll(x); }",
    "static int f_clrsb(int x) { return __builtin_clrsb(x); }",
    "static int f_clrsbl(long x) { return __builtin_clrsbl(x); }",
    "static int f_clrsbll(long long x) { return __builtin_clrsbll(x); }",
    "static int f_abs(int x) { return __builtin_abs(x); }",
    "int main(void) {",
    "    unsigned int u32[11];",
    "    unsigned long u64[11];",
    "    int s32[11];",
    "    long s64[11];",
    "    int i;",
    "    u32[0] = 1u; u32[1] = 2u; u32[2] = 3u; u32[3] = 5u; u32[4] = 0x40u;",
    "    u32[5] = 0x80000000u; u32[6] = 0x40000000u; u32[7] = 0x55555555u;",
    "    u32[8] = 0x7fffffffu; u32[9] = 0xffffffffu; u32[10] = 0x80000001u;",
    "    u64[0] = 1ul; u64[1] = 2ul; u64[2] = 3ul; u64[3] = 5ul; u64[4] = 0x40ul;",
    "    u64[5] = 0x8000000000000000ul; u64[6] = 0x4000000000000000ul;",
    "    u64[7] = 0x5555555555555555ul; u64[8] = 0x7ffffffffffffffful;",
    "    u64[9] = 0xfffffffffffffffful; u64[10] = 0x8000000000000001ul;",
    "    s32[0] = 1; s32[1] = 2; s32[2] = 3; s32[3] = 5; s32[4] = 0x40;",
    "    s32[5] = -2147483647 - 1; s32[6] = 1073741824; s32[7] = 1431655765;",
    "    s32[8] = 2147483647; s32[9] = -1; s32[10] = -2147483647;",
    "    s64[0] = 1l; s64[1] = 2l; s64[2] = 3l; s64[3] = 5l; s64[4] = 0x40l;",
    "    s64[5] = -9223372036854775807l - 1l; s64[6] = 4611686018427387904l;",
    "    s64[7] = 6148914691236517205l; s64[8] = 9223372036854775807l;",
    "    s64[9] = -1l; s64[10] = -9223372036854775807l;",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_clz(u32[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_clzl(u64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_clzll(u64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_ctz(u32[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_ctzl(u64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_ctzll(u64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_ffs(s32[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_ffsl(s64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_ffsll(s64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_popcount(u32[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_popcountl(u64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_popcountll(u64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_parity(u32[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_parityl(u64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_parityll(u64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_clrsb(s32[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_clrsbl(s64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_clrsbll(s64[i]));",
    "    for (i = 0; i < 11; i++) printf(\"%d\\n\", f_abs(s32[i]));",
    "    return 0;",
    "}",
];

/// clang -std=gnu11 -O0 (x86_64) host output of TABLE_SRC, 19 sections of 11
/// lines in the order clz,clzl,clzll,ctz,ctzl,ctzll,ffs,ffsl,ffsll,popcount,
/// popcountl,popcountll,parity,parityl,parityll,clrsb,clrsbl,clrsbll,abs.
const TABLE_EXPECTED: &str = r#"31
30
30
29
25
0
1
1
1
0
0
63
62
62
61
57
0
1
1
1
0
0
63
62
62
61
57
0
1
1
1
0
0
0
1
0
0
6
31
30
0
0
0
0
0
1
0
0
6
63
62
0
0
0
0
0
1
0
0
6
63
62
0
0
0
0
1
2
1
1
7
32
31
1
1
1
1
1
2
1
1
7
64
63
1
1
1
1
1
2
1
1
7
64
63
1
1
1
1
1
1
2
2
1
1
1
16
31
32
2
1
1
2
2
1
1
1
32
63
64
2
1
1
2
2
1
1
1
32
63
64
2
1
1
0
0
1
1
1
0
1
0
0
1
1
0
0
1
1
1
0
1
0
0
1
1
0
0
1
1
1
0
1
0
0
30
29
29
28
24
0
0
0
0
31
0
62
61
61
60
56
0
0
0
0
63
0
62
61
61
60
56
0
0
0
0
63
0
1
2
3
5
64
-2147483648
1073741824
1431655765
2147483647
1
2147483647
"#;

/// TEST-K11-02 C source: the zero operand. ffs/popcount/parity/clrsb/abs
/// zeros are defined behavior and pinned; clz(0)/ctz(0) are UB in C — they
/// must still compile, run and print ints (utiny currently yields W).
const ZEROS_SRC: &[&str] = &[
    "#include <stdio.h>",
    "static int f_clz(unsigned int x) { return __builtin_clz(x); }",
    "static int f_clzl(unsigned long x) { return __builtin_clzl(x); }",
    "static int f_ctz(unsigned int x) { return __builtin_ctz(x); }",
    "static int f_ctzl(unsigned long x) { return __builtin_ctzl(x); }",
    "static int f_ffs(int x) { return __builtin_ffs(x); }",
    "static int f_popcount(unsigned int x) { return __builtin_popcount(x); }",
    "static int f_popcountll(unsigned long long x) { return __builtin_popcountll(x); }",
    "static int f_parity(unsigned int x) { return __builtin_parity(x); }",
    "static int f_clrsb(int x) { return __builtin_clrsb(x); }",
    "static int f_clrsbll(long long x) { return __builtin_clrsbll(x); }",
    "static int f_abs(int x) { return __builtin_abs(x); }",
    "int main(void) {",
    "    unsigned int z = 0;",
    "    unsigned long zl = 0;",
    "    unsigned long long zll = 0;",
    "    int iz = 0;",
    "    long long llz = 0;",
    "    printf(\"%d\\n\", f_ffs(iz));",
    "    printf(\"%d\\n\", f_popcount(z));",
    "    printf(\"%d\\n\", f_popcountll(zll));",
    "    printf(\"%d\\n\", f_parity(z));",
    "    printf(\"%d\\n\", f_clrsb(iz));",
    "    printf(\"%d\\n\", f_clrsbll(llz));",
    "    printf(\"%d\\n\", f_abs(iz));",
    "    printf(\"%d\\n\", f_clz(z));",
    "    printf(\"%d\\n\", f_clzl(zl));",
    "    printf(\"%d\\n\", f_ctz(z));",
    "    printf(\"%d\\n\", f_ctzl(zl));",
    "    return 0;",
    "}",
];

/// TEST-K11-03 C source: usual conversions — int -1 into __builtin_clz
/// (unsigned int 0xFFFFFFFF -> 0), long long -1 into popcountll (all-ones
/// -> 64), ffsl result assigned to char (0x1000000l -> bit 24 -> 25).
const CONV_SRC: &[&str] = &[
    "#include <stdio.h>",
    "static int g_clz(int s) { return __builtin_clz(s); }",
    "static int g_pcll(long long s) { return __builtin_popcountll(s); }",
    "static int g_ffsl(long s) { return __builtin_ffsl(s); }",
    "int main(void) {",
    "    long long b = -1;",
    "    long d = 0x1000000l;",
    "    char c;",
    "    printf(\"%d\\n\", g_clz(-1));",
    "    printf(\"%d\\n\", g_pcll(b));",
    "    c = (char)g_ffsl(d);",
    "    printf(\"%d\\n\", c);",
    "    return 0;",
    "}",
];

/// TEST-K11-04 C source: an unreferenced `static inline` holding these calls
/// must check/build; a referenced one must compute ctz(0xf0u)=4,
/// parity(0xf0u)=0.
const INLINE_UNUSED_SRC: &[&str] = &[
    "static inline int unused_helper(unsigned int x) { return __builtin_popcount(x) + __builtin_clz(x); }",
    "int main(void) { return 0; }",
];

const INLINE_USED_SRC: &[&str] = &[
    "#include <stdio.h>",
    "static inline int unused_helper(unsigned int x) { return __builtin_popcount(x) + __builtin_clz(x); }",
    "static inline int used_helper(unsigned int x) { return __builtin_ctz(x) + __builtin_parity(x); }",
    "int main(void) {",
    "    printf(\"%d\\n\", used_helper(0xf0u));",
    "    return 0;",
    "}",
];

/// TEST-K11-05 TU: entry-less object channel — runtime bitop calls inside a
/// non-static function must produce a defined symbol in `--emit obj`.
const OBJ_TU: &str = "int bitops_probe(unsigned int x, unsigned long y) {\n    return __builtin_clz(x) + __builtin_popcount(x)\n        + __builtin_parityl(y) + __builtin_ctzl(y);\n}\n";

/// TEST-K11-01 (value tables): 19 builtins x 11 operands, byte-equal to the
/// clang table. Catches: an all-zero stub (every row), a 64-bit-only
/// implementation (the 32-bit rows), missing usual conversions (the sign
/// rows of ffs/clrsb/abs) and a broken ffs(0)-style guard (the MSB rows).
#[test]
fn k11_runtime_value_tables_match_clang() {
    let p = TempProject::new("k11-table");
    run_vm_expect_stdout(&p, &TABLE_SRC.join("\n"), TABLE_EXPECTED);
}

/// TEST-K11-02 (defined zeros + UB zeros): ffs(0)==0, popcount(0)==0,
/// parity(0)==0, clrsb(0)==W-1, abs(0)==0 are defined and pinned exactly;
/// clz(0)/ctz(0) are UB in C — they must still compile, run and print ints
/// (utiny currently yields W; recorded in SPEC-STD-001 AC-STD-NATIVE-15).
#[test]
fn k11_defined_zeros_and_ub_zeros_terminate() {
    let p = TempProject::new("k11-zeros");
    let stdout = run_vm_stdout(&p, &ZEROS_SRC.join("\n"));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 11, "11 lines expected: {stdout:?}");
    assert_eq!(
        &lines[0..7],
        &["0", "0", "0", "0", "31", "63", "0"],
        "defined zeros drifted: {stdout:?}"
    );
    for line in &lines[7..11] {
        let v: i32 = line
            .parse()
            .unwrap_or_else(|_| panic!("clz(0)/ctz(0) lines must print ints, got {stdout:?}"));
        println!("k11 UB-zero recorded value: {v}");
    }
    println!("k11 clz(0)/clzl(0)/ctz(0)/ctzl(0): {:?}", &lines[7..11]);
}

/// TEST-K11-03 (usual conversions): clang -O0 values 0, 64, 25.
#[test]
fn k11_argument_conversions_match_clang() {
    let p = TempProject::new("k11-conv");
    run_vm_expect_stdout(&p, &CONV_SRC.join("\n"), "0\n64\n25\n");
}

/// TEST-K11-04 (static inline): the unreferenced helper must check; the
/// referenced helper must run correctly.
#[test]
fn k11_unused_static_inline_checks_and_used_helper_runs() {
    let unused = TempProject::new("k11-inline-unused");
    build(&unused, "c11-native/0.5", &INLINE_UNUSED_SRC.join("\n"))
        .unwrap_or_else(|e| panic!("unused static inline with bitop calls must check: {e}"));
    let used = TempProject::new("k11-inline-used");
    run_vm_expect_stdout(&used, &INLINE_USED_SRC.join("\n"), "4\n");
}

/// TEST-K11-05 (entry-less object channel): `build --backend c11-emit
/// --emit obj` on a TU whose function calls runtime bit-count builtins must
/// produce an object defining the function symbol.
#[test]
fn k11_entryless_obj_channel_emits_bitops_symbols() {
    let p = TempProject::new("k11-obj");
    p.write("tu.c", OBJ_TU);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#,
    );
    let out = run_cli(
        &p.0,
        &[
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
        ],
    );
    assert!(
        out.status.success(),
        "obj emit must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let nm = Command::new("nm")
        .current_dir(&p.0)
        .arg("utiny.o")
        .output()
        .expect("spawn nm");
    let syms = String::from_utf8_lossy(&nm.stdout).into_owned();
    assert!(
        syms.contains("bitops_probe"),
        "object must define bitops_probe: {syms}"
    );
}
