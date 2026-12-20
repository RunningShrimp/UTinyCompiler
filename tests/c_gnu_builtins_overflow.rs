//! GNU checked-arithmetic builtins for the `c11-native/0.5` profile:
//! `__builtin_{add,sub,mul}_overflow(a, b, d)`. Semantics pinned against the
//! clang/gcc differential truth table (K-11 S1c, 2026-12-17, both compilers
//! agree): the operation wraps to the type pointed to by the third argument
//! and the return value reports the wrap (`ov=1`). This is the
//! include/linux/overflow.h `check_{add,sub,mul}_overflow` wall (19 kernel
//! TUs) plus its `E-CHECK-UNINIT-READ` cascade (`size_t bytes;` at
//! overflow.h:330/349/374).
//! Strict TDD (R2): the C11Native cases must FAIL before the fix.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

/// The clang/gcc-agreed truth table (18 rows, S1c differential output).
const TRUTH_TABLE: &str = "\
sadd.ok   ov=0 v=7
sadd.ov   ov=1 v=-2147483648
sadd.nego ov=1 v=2147483647
uadd.ok   ov=0 v=7
uadd.ov   ov=1 v=0
ssub.ok   ov=0 v=1
ssub.ov   ov=1 v=2147483647
usub.ok   ov=0 v=1
usub.ov   ov=1 v=4294967295
smul.ok   ov=0 v=42
smul.ov   ov=1 v=0
smul.neg  ov=1 v=0
umul.ok   ov=0 v=42
umul.ov   ov=1 v=0
mix64     ov=0 v=10000000000
narrow.s  ov=0 v=600
narrow.us ov=0 v=600
u64.mul.ov ov=1 v=0
";

/// The standalone C source whose printf output must equal `TRUTH_TABLE`.
/// Each row uses two printf calls (the stdio shim caps a printf at the
/// format string plus one value; the pieces concatenate to the same text).
const TABLE_SRC: &str = r#"#include <stdio.h>
int main(void) {
    int r; unsigned int u; long long l; unsigned long long ul; short s; unsigned short us;
    int ov;
    ov = __builtin_add_overflow(3, 4, &r);            printf("sadd.ok   ov=%d", ov); printf(" v=%lld\n", (long long)r);
    ov = __builtin_add_overflow(2147483647, 1, &r);   printf("sadd.ov   ov=%d", ov); printf(" v=%lld\n", (long long)r);
    ov = __builtin_add_overflow(-2147483647-1, -1, &r); printf("sadd.nego ov=%d", ov); printf(" v=%lld\n", (long long)r);
    ov = __builtin_add_overflow(3u, 4u, &u);          printf("uadd.ok   ov=%d", ov); printf(" v=%lld\n", (long long)u);
    ov = __builtin_add_overflow(4294967295u, 1u, &u); printf("uadd.ov   ov=%d", ov); printf(" v=%lld\n", (long long)u);
    ov = __builtin_sub_overflow(4, 3, &r);            printf("ssub.ok   ov=%d", ov); printf(" v=%lld\n", (long long)r);
    ov = __builtin_sub_overflow(-2147483647-1, 1, &r); printf("ssub.ov   ov=%d", ov); printf(" v=%lld\n", (long long)r);
    ov = __builtin_sub_overflow(4u, 3u, &u);          printf("usub.ok   ov=%d", ov); printf(" v=%lld\n", (long long)u);
    ov = __builtin_sub_overflow(3u, 4u, &u);          printf("usub.ov   ov=%d", ov); printf(" v=%lld\n", (long long)u);
    ov = __builtin_mul_overflow(6, 7, &r);            printf("smul.ok   ov=%d", ov); printf(" v=%lld\n", (long long)r);
    ov = __builtin_mul_overflow(65536, 65536, &r);    printf("smul.ov   ov=%d", ov); printf(" v=%lld\n", (long long)r);
    ov = __builtin_mul_overflow(-65536, 65536, &r);   printf("smul.neg  ov=%d", ov); printf(" v=%lld\n", (long long)r);
    ov = __builtin_mul_overflow(6u, 7u, &u);          printf("umul.ok   ov=%d", ov); printf(" v=%lld\n", (long long)u);
    ov = __builtin_mul_overflow(65536u, 65536u, &u);  printf("umul.ov   ov=%d", ov); printf(" v=%lld\n", (long long)u);
    ov = __builtin_mul_overflow(100000, 100000, &l);  printf("mix64     ov=%d", ov); printf(" v=%lld\n", l);
    ov = __builtin_add_overflow(300, 300, &s);        printf("narrow.s  ov=%d", ov); printf(" v=%lld\n", (long long)s);
    ov = __builtin_add_overflow(300, 300, &us);       printf("narrow.us ov=%d", ov); printf(" v=%lld\n", (long long)us);
    ov = __builtin_mul_overflow(0x100000000ull, 0x100000000ull, &ul); printf("u64.mul.ov ov=%d", ov); printf(" v=%llx\n", ul);
    return 0;
}
"#;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-gnu-builtin-ov-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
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

fn write_table_project(p: &TempProject) {
    p.write("main.c", TABLE_SRC);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#,
    );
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

fn check_error_diagnostics(p: &TempProject, profile: &str, src: &str) -> Vec<Diagnostic> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect_err("must fail")
        .diagnostics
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
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("build utiny");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

fn run_native_table(p: &TempProject, backend: &str) {
    write_table_project(p);
    let out = Command::new(utiny_bin())
        .current_dir(p.path())
        .args([
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            backend,
            "--emit",
            "exe",
            "--opt-level",
            "0",
            "--out",
            "ovf_app.bin",
        ])
        .output()
        .expect("spawn utiny build");
    assert!(
        out.status.success(),
        "native build ({backend}) failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let app = p.path().join("ovf_app.bin");
    assert!(app.is_file(), "native exe must exist");
    let run = Command::new(&app).output().expect("run native exe");
    assert_eq!(run.status.code(), Some(0), "truth table app must exit 0");
    let stdout = String::from_utf8(run.stdout).expect("stdout utf-8");
    assert_eq!(stdout, TRUTH_TABLE, "overflow truth table ({backend})");
}

/// TEST-C-BUILTIN-10: the three builtins are accepted in the native profile
/// and type-check (result type comes from the third argument's pointee).
#[test]
fn overflow_builtins_are_accepted_and_typecheck() {
    let p = TempProject::new("accept");
    let src = [
        "#include <stdio.h>",
        "static __inline int checked(unsigned long a, unsigned long b) {",
        "    unsigned long d;",
        "    if (__builtin_mul_overflow(a, b, &d)) return -1;",
        "    return d == a * b;",
        "}",
        "int main(void) { printf(\"%d\\n\", checked(6, 7)); return 0; }",
    ]
    .join("\n");
    let outcome = build_outcome(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("overflow builtins must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout utf-8");
    assert_eq!(stdout, "1\n");
}

/// TEST-C-BUILTIN-11: the 18-row wrap/overflow truth table matches clang and
/// gcc exactly through the VM channel (default IR backend).
#[test]
fn overflow_truth_table_matches_clang_through_vm() {
    let p = TempProject::new("vm-table");
    write_table_project(&p);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let build = Session::new().build(&input).expect("VM build must succeed");
    let verified = match &build.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout utf-8");
    assert_eq!(stdout, TRUTH_TABLE, "overflow truth table (VM)");
}

/// TEST-C-BUILTIN-12: the same truth table through the native `llvm-ir`
/// backend (default) — clang as the downstream native compiler.
#[test]
fn overflow_truth_table_matches_clang_native_llvm_ir() {
    let p = TempProject::new("llvm-table");
    run_native_table(&p, "llvm-ir");
}

/// TEST-C-BUILTIN-13: the same truth table through the native `c11-emit`
/// backend (re-emitted C text compiled by clang downstream).
#[test]
fn overflow_truth_table_matches_clang_native_c11_emit() {
    let p = TempProject::new("emit-table");
    run_native_table(&p, "c11-emit");
}

/// TEST-C-BUILTIN-14: the size_mul shape (overflow.h:330) no longer cascades
/// into `E-CHECK-UNINIT-READ`: taking `&bytes` initializes the out-param and
/// the wrapped store keeps it initialized.
#[test]
fn size_mul_shape_does_not_report_uninit_read() {
    let p = TempProject::new("size-mul");
    let src = [
        "#include <stdio.h>",
        "static unsigned long size_mul_shaped(unsigned long f1, unsigned long f2) {",
        "    unsigned long bytes;",
        "    if (__builtin_mul_overflow(f1, f2, &bytes)) return ~0ul;",
        "    return bytes;",
        "}",
        "int main(void) { printf(\"%lu\\n\", size_mul_shaped(6, 7)); return 0; }",
    ]
    .join("\n");
    let outcome = build_outcome(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("size_mul shape must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout utf-8");
    assert_eq!(stdout, "42\n");
}

/// TEST-C-BUILTIN-16: an operand containing a branchy GNU statement
/// expression (the kernel `max()` in `bprm_stack_limits`, overflow.h) must
/// not leave the third-argument pointer pending across the branch. r16 card 1:
/// before the fix `__builtin_add_overflow(max(a,1), b, &r)` tripped
/// E-IR-SHAPE in the IR verifier (bprm_stack_limits block #17, 5 kernel TUs).
#[test]
fn overflow_builtin_operand_statement_expr_keeps_operand_stack_clean() {
    let p = TempProject::new("stmt-expr-arg");
    let src = [
        "#include <stdio.h>",
        "int main(void) {",
        "    int r = 0, ov;",
        "    ov = __builtin_add_overflow(({ int a = 3; int b = 4; a > b ? a : b; }), 5, &r);",
        "    printf(\"%d\", ov); printf(\" %d\\n\", r);",
        "    ov = __builtin_mul_overflow(5, ({ int a = 2; int b = 4; a > b ? a : b; }), &r);",
        "    printf(\"%d\", ov); printf(\" %d\\n\", r);",
        "    return 0;",
        "}",
    ]
    .join("\n");
    let outcome = build_outcome(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("statement-expr overflow operand must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout utf-8");
    assert_eq!(stdout, "0 9\n0 20\n");
}

/// TEST-C-BUILTIN-15: strict ISO profiles keep rejecting the overflow
/// builtins (baseline 2026-12-17: E-C11-DECLARATION on c11/0.3).
#[test]
fn strict_c11_profile_still_rejects_overflow_builtins() {
    let p = TempProject::new("strict-ov");
    let src = "int main(void){ int r; return __builtin_add_overflow(1, 2, &r) ? 1 : 0; }";
    let diags = check_error_diagnostics(&p, "c11/0.3", src);
    assert!(
        diags
            .iter()
            .any(|d| d.code == "E-C11-DECLARATION" && d.message.contains("__builtin_add_overflow")),
        "overflow builtins must stay rejected on c11/0.3: {diags:?}"
    );
}
