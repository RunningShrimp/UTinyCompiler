//! Function-body constant contexts for the bit-count GNU builtins
//! (`c11-native/0.5`, W5-I): case labels, block-scope array sizes and
//! static initializers fold through the same shared
//! `(name -> parameter type -> fold)` table that W5-F wired into the
//! top-level constant parser (`bitops_const_fn`), so kernel shapes like
//! `arch/x86/include/asm/bitops.h:287`
//! (`if (__builtin_constant_p(word)) return BITS_PER_LONG - 1 - __builtin_clzl(word);`)
//! stop failing with `E-C11-DECLARATION "function __builtin_clzl is not
//! declared at this point"` (the first error on 9 r5 TUs).
//! Reference values re-measured with `clang -std=gnu11 -O0` host runs
//! (2026-12-18; probes saved as fix/w5i/stage1.txt + stage2.txt): every
//! case/array/static triple is accepted by clang and prints the value
//! below; the case channel additionally dispatches (hit 7 / miss 9).
//! Strict TDD (R2): every fold case below failed on baseline with
//! `E-C11-DECLARATION` (red log: fix/w5i/red.txt).
//!
//! TEST-C-BITOPS-BODY-01 — case labels: `case (__builtin_*)` dispatches on
//!   the clang value and misses one past it.
//! TEST-C-BITOPS-BODY-02 — block-scope array sizes (the kernel k70 shape
//!   `__builtin_clzll(16UL) + 2` -> sizeof == 488, plus the full table).
//! TEST-C-BITOPS-BODY-03 — static initializers (the kernel-shape
//!   `__builtin_popcountll(0xFF00FF00FF00FF00ULL)` == 32, plus the table).
//! TEST-C-BITOPS-BODY-04 — the verbatim `__fls` shape: the constant arm
//!   folds behind `__builtin_constant_p`; the asm tail is kept out verbatim
//!   (no VM execution model for `bsr`; its arm only runs for non-constant
//!   calls, which the K-11 runtime path owns) and the macro-expanded
//!   constant form runs to the clang values.
//! TEST-C-BITOPS-BODY-05 — negative controls: a non-constant argument keeps
//!   the pre-existing undeclared diagnostic (clang instead accepts it with
//!   runtime code — recorded divergence, K-11 scope), `clz(0)` stays
//!   rejected like clang, and no fold may panic.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-bitops-body-{tag}-{}", std::process::id()));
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

fn manifest_src(p: &TempProject, profile: &str, src: &str) -> ProjectInput {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
    );
    p.write("project.json", &manifest);
    ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest")
}

fn build_outcome(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    Session::new()
        .build(&manifest_src(p, profile, src))
        .map_err(|e| format!("{e:?}"))
}

fn check_error_diagnostics(p: &TempProject, profile: &str, src: &str) -> Vec<Diagnostic> {
    Session::new()
        .build(&manifest_src(p, profile, src))
        .expect_err("must fail")
        .diagnostics
}

/// Builds for the VM and returns `main`'s i32 return value.
fn run_main(p: &TempProject, profile: &str, src: &str) -> i32 {
    let outcome = build_outcome(p, profile, src).unwrap_or_else(|e| panic!("must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    exec.values
        .first()
        .expect("i32 return value")
        .display_cli()
        .trim()
        .parse::<i32>()
        .unwrap_or_else(|_| panic!("expected an i32 return value"))
}

/// `(builtin call, clang value)` — every value from the
/// `clang -std=gnu11 -O0` host differential program (2026-12-18).
const CASES: &[(&str, i128)] = &[
    ("__builtin_clz(16u)", 27),
    ("__builtin_clzl(1UL << 40)", 23),
    ("__builtin_clzll(16UL)", 59),
    ("__builtin_ctz(16u)", 4),
    ("__builtin_ctzl(1UL << 40)", 40),
    ("__builtin_ctzll(1ULL << 63)", 63),
    ("__builtin_ffs(8)", 4),
    ("__builtin_ffsl(1UL << 40)", 41),
    ("__builtin_ffsll(1ULL << 63)", 64),
    ("__builtin_popcount(0xF0Fu)", 8),
    ("__builtin_popcountl(1UL << 40)", 1),
    ("__builtin_popcountll(0xFF00FF00FF00FF00ULL)", 32),
    ("__builtin_parity(7u)", 1),
    ("__builtin_parityl(0xF0F0F0F0FUL)", 0),
    ("__builtin_parityll(0xFFFFFFFFFFFFFFFFULL)", 0),
    ("__builtin_clrsb(1)", 30),
    ("__builtin_clrsbl(-1L)", 63),
    ("__builtin_clrsbll(0x4000000000000000LL)", 0),
    ("__builtin_abs(-5)", 5),
];

/// TEST-C-BITOPS-BODY-01 — case labels fold and dispatch like clang: the
/// label value hits, one past it misses (clang probes: hit 7 / miss 9).
#[test]
fn case_labels_fold_to_clang_values() {
    for (i, (call, expect)) in CASES.iter().enumerate() {
        let p = TempProject::new(&format!("case-{i}"));
        let src = format!(
            "int pick(int x) {{ switch (x) {{ case ({call}): return 7; \
             default: return 9; }} }}\n\
             int main(void) {{ return (pick({expect}) == 7) && (pick({expect} + 1) == 9); }}\n"
        );
        assert_eq!(run_main(&p, "c11-native/0.5", &src), 1, "case label {call}");
    }
}

/// TEST-C-BITOPS-BODY-02a — the kernel k70 shape inside a function body:
/// `unsigned long a[__builtin_clzll(16UL) + 2]` has sizeof == 488.
#[test]
fn k70_block_scope_array_size_matches_clang() {
    let p = TempProject::new("k70-block");
    let src = "int main(void) {\n\
               \x20   unsigned long a[__builtin_clzll(16UL) + 2];\n\
               \x20   return (int)sizeof(a);\n\
               }\n";
    assert_eq!(run_main(&p, "c11-native/0.5", src), 488);
}

/// TEST-C-BITOPS-BODY-02b — every builtin as a block-scope array size
/// (clang probe: accepted with -Werror=vla and prints the same value).
#[test]
fn block_scope_array_sizes_match_clang() {
    for (i, (call, expect)) in CASES.iter().enumerate() {
        let p = TempProject::new(&format!("arr-{i}"));
        let src = format!(
            "int main(void) {{\n\
             \x20   unsigned long a[({call})];\n\
             \x20   return (int)(sizeof(a) / sizeof(a[0]));\n\
             }}\n"
        );
        assert_eq!(
            run_main(&p, "c11-native/0.5", &src),
            *expect as i32,
            "block array {call}"
        );
    }
}

/// TEST-C-BITOPS-BODY-03a — the static-initializer channel with the
/// kernel-shaped popcount: `static unsigned long g =
/// __builtin_popcountll(0xFF00FF00FF00FF00ULL)` reads back 32.
#[test]
fn static_initializer_popcountll_matches_clang() {
    let p = TempProject::new("static-32");
    let src = "static unsigned long g = __builtin_popcountll(0xFF00FF00FF00FF00ULL);\n\
               int main(void) { return (int)g; }\n";
    assert_eq!(run_main(&p, "c11-native/0.5", src), 32);
}

/// TEST-C-BITOPS-BODY-03b — every builtin as a static initializer
/// (clang probe: accepted and prints the same value).
#[test]
fn static_initializers_match_clang() {
    for (i, (call, expect)) in CASES.iter().enumerate() {
        let p = TempProject::new(&format!("static-{i}"));
        let src = format!(
            "static long g = ({call});\n\
             int main(void) {{ return (int)g; }}\n"
        );
        assert_eq!(
            run_main(&p, "c11-native/0.5", &src),
            *expect as i32,
            "static init {call}"
        );
    }
}

/// TEST-C-BITOPS-BODY-04a — the verbatim `__fls` shape
/// (arch/x86/include/asm/bitops.h:284-291): the constant arm folds behind
/// `__builtin_constant_p` and the `bsr` asm tail is kept out verbatim (no
/// VM execution model for that instruction; its arm only executes for
/// non-constant calls, which the K-11 runtime-builtin branch owns — clang
/// accepts the original shape, probe fix/w5i/stage2.txt `fls-rc=0`).
/// Baseline first error: `E-C11-DECLARATION ... __builtin_clzl ...` at
/// bitops.h:287.
#[test]
fn fls_shape_constant_arm_is_accepted() {
    let p = TempProject::new("fls-shape");
    let src = "#define BITS_PER_LONG 64\n\
               static inline unsigned long __fls(unsigned long word)\n\
               {\n\
               \x20   if (__builtin_constant_p(word))\n\
               \x20       return BITS_PER_LONG - 1 - __builtin_clzl(word);\n\
               \x20   /* arch/x86 tail verbatim is __asm__(\"bsr %1,%0\" : \"=r\" (word) :\n\
               \x20    * \"rm\" (word)); kept out: no VM execution model for bsr, and\n\
               \x20    * this arm only runs for non-constant calls (K-11 scope). */\n\
               \x20   return word;\n\
               }\n\
               unsigned long fls_sink(unsigned long v) { return __fls(v); }\n\
               int main(void) { return 0; }\n";
    build_outcome(&p, "c11-native/0.5", src)
        .unwrap_or_else(|e| panic!("__fls shape must build: {e}"));
}

/// TEST-C-BITOPS-BODY-04b — the macro-expanded constant form of the same
/// kernel idiom runs to the clang values (`__fls(1UL << 40)` inlines to the
/// constant arm: 63 - 23 = 40; `__fls(1UL)` = 0).
#[test]
fn fls_macro_form_matches_clang_values() {
    let p = TempProject::new("fls-macro");
    let src = "#define BITS_PER_LONG 64\n\
               #define fls_const(word) (__builtin_constant_p(word) ? \
               (int)(BITS_PER_LONG - 1 - __builtin_clzl(word)) : -(int)(word))\n\
               int main(void) {\n\
               \x20   return (fls_const(1UL << 40) == 40) && (fls_const(1UL) == 0);\n\
               }\n";
    assert_eq!(run_main(&p, "c11-native/0.5", src), 1);
}

/// TEST-C-BITOPS-BODY-05a — a non-constant argument keeps the pre-existing
/// undeclared diagnostic: folding it would be wrong (clang instead accepts
/// this with runtime bsr code, probe `reverse-rc=0`; the runtime builtin
/// branch is K-11's scope, so utiny keeps the baseline rejection here and
/// must not panic).
#[test]
fn non_constant_argument_keeps_existing_diagnostic() {
    let p = TempProject::new("nonconst-body");
    let diags = check_error_diagnostics(
        &p,
        "c11-native/0.5",
        "unsigned long f(unsigned long w) { return __builtin_clzl(w); }\n\
         int main(void) { return 0; }\n",
    );
    assert!(
        diags
            .iter()
            .any(|d| d.code == "E-C11-DECLARATION" && d.message.contains("__builtin_clzl")),
        "non-constant argument must keep the baseline diagnostic: {diags:?}"
    );
}

/// TEST-C-BITOPS-BODY-05b — `clz(0)` is undefined and clang rejects it in
/// constant contexts; the body channel must reject it too instead of
/// inventing a value (and must not panic).
#[test]
fn clz_zero_stays_rejected_like_clang() {
    let p = TempProject::new("clz0-body");
    let diags = check_error_diagnostics(
        &p,
        "c11-native/0.5",
        "int main(void) { int a[__builtin_clz(0)]; return 0; }\n",
    );
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("__builtin_clz") && d.code.starts_with('E')),
        "clz(0) in a body array size must be rejected like clang: {diags:?}"
    );
}
