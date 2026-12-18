//! W5-L: `typeof(<GNU builtin call>)` synthesizes the builtin's fixed result
//! type and never evaluates the call (GNU dialect, `c11-native/0.5`).
//! Kernel blocker: mm/slab.h:148 `static_assert(IS_ALIGNED(offsetof(struct
//! slab, freelist), sizeof(struct freelist_counters)))` expands
//! `IS_ALIGNED(x, a)` to `(((x) & ((typeof(x))(a) - 1)) == 0)` with
//! `offsetof(T, M)` = `__builtin_offsetof(T, M)`, so the typeof operand is a
//! builtin call. Baseline r7 rejected it with `E-C11-DECLARATION: unknown
//! identifier __builtin_offsetof` (RP9 first error on 6 TUs:
//! mm/slab_common.o, mm/list_lru.o, mm/mempool.o, mm/slub.o, mm/mm_init.o,
//! mm/oom_kill.o; probe snip/s6.c, 2026-12-18).
//! Expected values measured with Ubuntu clang 21.1.8 `-std=gnu11 -O0` x86_64
//! (probe clangchk.c, 2026-12-18): s6 form compiles, t == 4, sizeof == 8;
//! IS_ALIGNED form == 1 and `((typeof(offsetof(...)))(sizeof(...)) - 1)`
//! == 7; `(typeof(__builtin_strlen("abc")))-1 > 0` == 1, sizeof == 8;
//! `(typeof(__builtin_clz(4u)))-1 < 0` == 1, sizeof == 4.
//! Anti-cheat: the sizeof assertions pin the synthesized type width (a
//! "treat every typeof(expr) as int" shortcut passes the value checks but
//! fails sizeof 8), the strlen signedness check pins unsignedness, and the
//! variable-argument form pins "infer the type without constant-folding the
//! call" (a const-eval shortcut would reject the variable operand).
//! The VM stdio shim accepts at most one variadic printf argument per call,
//! so the expected stdout lists one value per line.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-typeof-builtin-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn run_cli(&self, args: &[&str]) -> std::process::Output {
        Command::new(utiny_bin())
            .current_dir(&self.0)
            .args(args)
            .output()
            .expect("spawn utiny binary")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn utiny_bin() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let current = std::env::current_exe().expect("locate current test executable");
        let target_profile_dir = current
            .parent()
            .and_then(|p| {
                if p.file_name().is_some_and(|n| n == "deps") {
                    p.parent()
                } else {
                    Some(p)
                }
            })
            .expect("locate target profile directory");
        let candidate = target_profile_dir.join("utiny");
        assert!(
            candidate.is_file(),
            "utiny binary missing at {}; run cargo build --locked --workspace first",
            candidate.display()
        );
        candidate
    })
}

fn manifest(p: &TempProject, profile: &str) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest")
}

fn build(tag: &str, profile: &str, src: &str) -> utiny_compiler::BuildOutcome {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let session = Session::new();
    let input = manifest(&p, profile);
    session.build(&input).unwrap_or_else(|e| {
        panic!(
            "build failed for {tag}:\n{}",
            e.diagnostics
                .iter()
                .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                .collect::<Vec<_>>()
                .join("\n")
        )
    })
}

fn run_stdout(tag: &str, profile: &str, src: &str) -> String {
    let outcome = build(tag, profile, src);
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program for {tag}");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    String::from_utf8(exec.stdout).expect("stdout must be utf-8")
}

/// Runs the CLI `check` on a source expected to be rejected and returns the
/// combined stderr+stdout text; assertions match on the diagnostic code
/// substring, which is stable across the NDJSON field layout.
fn reject_text(tag: &str, src: &str, profile: &str) -> String {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    let out = p.run_cli(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "json",
    ]);
    assert!(
        !out.status.success(),
        "check must reject {tag}, stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let mut text = String::from_utf8_lossy(&out.stderr).to_string();
    text.push_str(&String::from_utf8_lossy(&out.stdout));
    text
}

/// TEST-C-TYPEOF-BUILTIN-01: the s6 shape — `typeof(__builtin_offsetof(
/// struct slab, freelist)) t = 4;` compiles, t keeps the value 4 and the
/// synthesized type is unsigned long (sizeof 8, clang probe 2026-12-18).
#[test]
fn w5l_s6_typeof_offsetof_decl_value_and_size() {
    let src = "\
#include <stdio.h>
struct slab { unsigned long freelist; int cpu; };
int main(void) {
    typeof(__builtin_offsetof(struct slab, freelist)) t = 4;
    printf(\"%d\\n\", (int)t);
    printf(\"%lu\\n\", (unsigned long)sizeof(typeof(__builtin_offsetof(struct slab, freelist))));
    return 0;
}
";
    assert_eq!(run_stdout("s6", "c11-native/0.5", src), "4\n8\n");
}

/// TEST-C-TYPEOF-BUILTIN-02: the kernel IS_ALIGNED shape — `typeof(x)`
/// inside `(((x) & ((typeof(x))(a) - 1)) == 0)` with x a builtin call, plus
/// the direct `(typeof(offsetof(...)))(sizeof(...)) - 1` cast form
/// (clang probe 2026-12-18: IS_ALIGNED == 1, cast-1 == 7).
#[test]
fn w5l_is_aligned_kernel_macro_form() {
    let src = "\
#include <stdio.h>
struct slab { unsigned long freelist; int cpu; };
struct freelist_counters { unsigned long cnt; };
#define offsetof(T, M) __builtin_offsetof(T, M)
#define IS_ALIGNED(x, a) (((x) & ((typeof(x))(a) - 1)) == 0)
int main(void) {
    printf(\"%d\\n\", IS_ALIGNED(offsetof(struct slab, freelist), sizeof(struct freelist_counters)));
    printf(\"%d\\n\", (int)((typeof(__builtin_offsetof(struct slab, freelist)))(sizeof(struct freelist_counters)) - 1));
    return 0;
}
";
    assert_eq!(run_stdout("isalign", "c11-native/0.5", src), "1\n7\n");
}

/// TEST-C-TYPEOF-BUILTIN-03: `typeof(__builtin_strlen("abc"))` is unsigned
/// long — `(ty)-1 > 0` is 1 and sizeof is 8 (clang probe 2026-12-18).
#[test]
fn w5l_typeof_strlen_is_unsigned_long() {
    let src = "\
#include <stdio.h>
int main(void) {
    printf(\"%d\\n\", (typeof(__builtin_strlen(\"abc\")))-1 > 0);
    printf(\"%lu\\n\", (unsigned long)sizeof(typeof(__builtin_strlen(\"abc\"))));
    return 0;
}
";
    assert_eq!(run_stdout("strlenu", "c11-native/0.5", src), "1\n8\n");
}

/// TEST-C-TYPEOF-BUILTIN-04: `typeof(__builtin_clz(4u))` is signed int —
/// `(ty)-1 < 0` is 1 and sizeof is 4 (clang probe 2026-12-18).
#[test]
fn w5l_typeof_clz_is_signed_int() {
    let src = "\
#include <stdio.h>
int main(void) {
    printf(\"%d\\n\", (typeof(__builtin_clz(4u)))-1 < 0);
    printf(\"%d\\n\", (int)sizeof(typeof(__builtin_clz(4u))));
    return 0;
}
";
    assert_eq!(run_stdout("clzint", "c11-native/0.5", src), "1\n4\n");
}

/// TEST-C-TYPEOF-BUILTIN-05: the operand is unevaluated — a variable
/// argument is accepted (clang gnu11 accepts `typeof(__builtin_clz(x))` with
/// a variable x; __builtin_clzl's result type is int, so sizeof(n) == 4).
/// Pins "infer the type without requiring constant arguments".
#[test]
fn w5l_typeof_builtin_with_variable_argument() {
    let src = "\
#include <stdio.h>
int main(void) {
    unsigned long v = 40;
    typeof(__builtin_clzl(v)) n = 1;
    printf(\"%d\\n\", (int)sizeof(n));
    return 0;
}
";
    assert_eq!(run_stdout("vararg", "c11-native/0.5", src), "4\n");
}

/// TEST-C-TYPEOF-BUILTIN-06 (negative): `typeof(unknown_fn(1))` still fails
/// name resolution with E-C11-DECLARATION (baseline diagnostic unchanged).
#[test]
fn w5l_typeof_unknown_fn_still_rejected() {
    let text = reject_text(
        "unkfn",
        "int main(void) { typeof(unknown_fn(1)) t = 0; return (int)t; }\n",
        "c11-native/0.5",
    );
    assert!(
        text.contains("E-C11-DECLARATION"),
        "expected E-C11-DECLARATION, got: {text}"
    );
}

/// TEST-C-TYPEOF-BUILTIN-07 (negative): `typeof(__builtin_offsetof(struct
/// slab, nosuch))` is still rejected, and the first diagnostic matches the
/// constant-context contract E-TYPE-STRUCT-FIELD anchored at the member
/// token (measured 2026-12-19; the constant channel `enum { E = ... }`
/// reports the same code; clang: "no member named 'nosuch'" rc=1). Known
/// difference: the declaration-fallback recovery additionally emits a
/// secondary E-C11-DECLARATION "unknown identifier t" that clang does not
/// have.
#[test]
fn w5l_typeof_offsetof_unknown_member_still_rejected() {
    let text = reject_text(
        "nosuch",
        "struct slab { unsigned long freelist; int cpu; };\n\
         int main(void) { typeof(__builtin_offsetof(struct slab, nosuch)) t = 0; return (int)t; }\n",
        "c11-native/0.5",
    );
    assert!(
        text.contains("E-TYPE-STRUCT-FIELD"),
        "expected E-TYPE-STRUCT-FIELD, got: {text}"
    );
}

/// TEST-C-TYPEOF-BUILTIN-08 (negative): a builtin name that is neither
/// listed nor declared still reports E-C11-DECLARATION.
#[test]
fn w5l_typeof_unlisted_builtin_still_rejected() {
    let text = reject_text(
        "unlisted",
        "int main(void) { typeof(__builtin_frobnicate(1)) t = 0; return (int)t; }\n",
        "c11-native/0.5",
    );
    assert!(
        text.contains("E-C11-DECLARATION"),
        "expected E-C11-DECLARATION, got: {text}"
    );
}

/// TEST-C-TYPEOF-BUILTIN-09: the bit-count family keeps int regardless of
/// the argument width — popcount/parityl/abs synthesize sizeof 4 and ctzll
/// stays signed (clang result types: all int; probe 2026-12-18 covers
/// clz(4u); the family shares one result-type rule in clang).
#[test]
fn w5l_typeof_bitops_family_int() {
    let src = "\
#include <stdio.h>
int main(void) {
    printf(\"%d\\n\", (int)sizeof(typeof(__builtin_popcount(15u))));
    printf(\"%d\\n\", (int)sizeof(typeof(__builtin_parityl(7UL))));
    printf(\"%d\\n\", (int)sizeof(typeof(__builtin_abs(-5))));
    printf(\"%d\\n\", (typeof(__builtin_ctzll(16ULL)))-1 < 0);
    return 0;
}
";
    assert_eq!(run_stdout("bitfam", "c11-native/0.5", src), "4\n4\n4\n1\n");
}
