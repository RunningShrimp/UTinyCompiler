//! Bit-operation GNU builtins folded in integer constant expressions
//! (`c11-native/0.5`): the kernel `mm/vmalloc.c` `VMAP_BBMAP_BITS` shape
//! (`roundup_pow_of_two` -> `ilog2` -> `63 - __builtin_clzll(n)`) enters
//! `DECLARE_BITMAP` array lengths and first broke the TU at
//! `mm/vmalloc.c:2624` with `E-TYPE-ARRAY-LENGTH ... found __builtin_clzll`.
//! Reference values are pinned against `clang -std=gnu11 -O0` host runs
//! (2026-12-18; the clang differential program also lives in the fix log).
//! Strict TDD (R2): every C11Native case below failed on baseline.
//!
//! TEST-C-BUILTIN-BITOPS-01 — k70: `__builtin_clzll` in a file-scope array
//! length (run: 61 * 8 = 488 bytes).
//! TEST-C-BUILTIN-BITOPS-02 — k71: `BITS_TO_LONGS(__builtin_clzll(256UL)+1)`.
//! TEST-C-BUILTIN-BITOPS-03 — the real `include/linux/log2.h` macro shapes
//! (`ilog2`, `roundup_pow_of_two`, `order_base_2`) used as file-scope array
//! lengths and as in-body `_Static_assert`s; values equal clang host runs.
//! TEST-C-BUILTIN-BITOPS-04 — per-builtin numeric table in `_Static_assert`.
//! TEST-C-BUILTIN-BITOPS-05 — file-scope array lengths (+1 form); the
//! block-scope array-size channel boundary (runtime path) is pinned by 05b.
//! TEST-C-BUILTIN-BITOPS-06 — the static-initializer channel boundary (the
//! synthetic init function is the K-11 runtime path).
//! TEST-C-BUILTIN-BITOPS-07 — enum values.
//! TEST-C-BUILTIN-BITOPS-08 — the case-label channel boundary (labels parse
//! through the body expression parser, not the const folder).
//! TEST-C-BUILTIN-BITOPS-09 — bit-field widths (width+1 <= 31 keeps the
//! neighbour bit-field in the same unit; a width of 32 would spill to 8).
//! TEST-C-BUILTIN-BITOPS-10 — width/conversion pins from the kernel shapes
//! (`_l`/`_ll` are 64-bit operands, negative operands convert to unsigned).
//! TEST-C-BUILTIN-BITOPS-11 — `__builtin_choose_expr` condition and
//! `__attribute__((aligned(...)))` argument.
//! TEST-C-BUILTIN-BITOPS-12 — negative controls: non-constant argument,
//! wrong arities, and `clz(0)`/`ctz(0)` rejected like clang does (clang
//! treats them as not-an-integer-constant-expression in constant contexts;
//! probed 2026-12-18), never panicking.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-builtin-bitops-{tag}-{}", std::process::id()));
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
/// `__builtin_clzll(16UL) == 59` is the k70 element count minus two.
const CASES: &[(&str, i128)] = &[
    ("__builtin_clz(16u)", 27),
    ("__builtin_clzl(1UL << 40)", 23),
    ("__builtin_clzll(16UL)", 59),
    ("__builtin_clzll(1ULL << 63)", 0),
    ("__builtin_ctz(16u)", 4),
    ("__builtin_ctzl(1UL << 40)", 40),
    ("__builtin_ctzll(1ULL << 63)", 63),
    ("__builtin_ctzll(0x100000000ULL)", 32),
    ("__builtin_clz(1u << 31)", 0),
    ("__builtin_clz(-1)", 0),
    ("__builtin_ffs(0)", 0),
    ("__builtin_ffs(8)", 4),
    ("__builtin_ffsl(1UL << 40)", 41),
    ("__builtin_ffsll(1ULL << 63)", 64),
    ("__builtin_popcount(0xF0Fu)", 8),
    ("__builtin_popcountl(1UL << 40)", 1),
    ("__builtin_popcountll(0xFFFFFFFFFFFFFFFFULL)", 64),
    ("__builtin_parity(7u)", 1),
    ("__builtin_parityl(0xF0F0F0F0FUL)", 0),
    ("__builtin_parityll(0xFFFFFFFFFFFFFFFFULL)", 0),
    ("__builtin_clrsb(0)", 31),
    ("__builtin_clrsb(1)", 30),
    ("__builtin_clrsb(-1)", 31),
    ("__builtin_clrsb(-2147483647 - 1)", 0),
    ("__builtin_clrsbl(-1L)", 63),
    ("__builtin_clrsbll(0x4000000000000000LL)", 0),
    ("__builtin_bswap16(0x1234u)", 13330),
    ("__builtin_bswap32(0x12345678u)", 2018915346),
    (
        "__builtin_bswap64(0x123456789abcdef0ULL)",
        17356517385562371090,
    ),
    ("__builtin_abs(-5)", 5),
    ("__builtin_abs(7)", 7),
];

/// Renders a non-negative C literal; values above `long long` need the ULL
/// suffix (the bswap64 row).
fn lit(v: i128) -> String {
    if v > i64::MAX as i128 {
        format!("{v}ULL")
    } else {
        format!("{v}")
    }
}

fn int_range_cases() -> Vec<(usize, &'static str, i128)> {
    CASES
        .iter()
        .enumerate()
        .filter(|(_, (_, e))| *e >= 0 && *e <= i32::MAX as i128)
        .map(|(i, (c, e))| (i, *c, *e))
        .collect()
}

/// TEST-C-BUILTIN-BITOPS-01 — the k70 shape, run on the VM: 61 elements.
#[test]
fn k70_clzll_array_length_matches_clang() {
    let p = TempProject::new("k70");
    let src = "unsigned long a[__builtin_clzll(16UL) + 2];\n\
               int main(void) { return (int)(sizeof(a) / sizeof(a[0])); }\n";
    assert_eq!(run_main(&p, "c11-native/0.5", src), 61);
}

/// TEST-C-BUILTIN-BITOPS-02 — the k71 shape: sizeof(m) == 8.
#[test]
fn k71_bits_to_longs_shape_matches_clang() {
    let p = TempProject::new("k71");
    let src = "#define BITS_TO_LONGS(nr) (((nr) + 64 - 1) / 64)\n\
               unsigned long m[BITS_TO_LONGS(__builtin_clzll(256UL) + 1)];\n\
               int main(void) { return (int)(sizeof(m) / sizeof(m[0])); }\n";
    assert_eq!(run_main(&p, "c11-native/0.5", src), 1);
}

/// The verbatim `include/linux/log2.h` macros (kernel 7.3.8) plus the
/// non-constant helpers as declarations only: the constant arm never calls
/// them and their inline bodies need the runtime `fls` family, which is not
/// this card's scope.
const LOG2_HEADER: &str = r#"
typedef unsigned int u32;
typedef unsigned long long u64;
#define ilog2(n) \
( \
	__builtin_constant_p(n) ?	\
	((n) < 2 ? 0 :			\
	 63 - __builtin_clzll(n)) :	\
	(sizeof(n) <= 4) ?		\
	__ilog2_u32(n) :		\
	__ilog2_u64(n)			\
 )
#define roundup_pow_of_two(n)			\
(						\
	__builtin_constant_p(n) ? (		\
		((n) == 1) ? 1 :		\
		(1UL << (ilog2((n) - 1) + 1))	\
					   ) :		\
	__roundup_pow_of_two(n)			\
 )
#define order_base_2(n)				\
(						\
	__builtin_constant_p(n) ? (		\
		((n) == 0 || (n) == 1) ? 0 :	\
		ilog2((n) - 1) + 1) :		\
	__order_base_2(n)			\
 )
int __ilog2_u32(u32 n);
int __ilog2_u64(u64 n);
unsigned long __roundup_pow_of_two(unsigned long n);
int __order_base_2(unsigned long n);
"#;

const ILOG2_CASES: [(i128, i128); 7] = [(1, 0), (2, 1), (3, 1), (4, 2), (5, 2), (8, 3), (1024, 10)];
const ROUNDUP_CASES: [(i128, i128); 5] = [(1, 1), (2, 2), (3, 4), (5, 8), (1000, 1024)];
const ORDER_BASE_2_CASES: [(i128, i128); 5] = [(1, 0), (2, 1), (3, 2), (5, 3), (1000, 10)];

/// TEST-C-BUILTIN-BITOPS-03a — log2.h shapes as file-scope array lengths.
#[test]
fn log2_header_shapes_in_file_scope_array_lengths() {
    for (n, expect) in ILOG2_CASES {
        let p = TempProject::new("log2-arr-ilog2");
        let src = format!(
            "{LOG2_HEADER}unsigned long t[ilog2({n}) + 1];\n\
             int main(void) {{ return (int)(sizeof(t) / sizeof(t[0])); }}\n"
        );
        assert_eq!(
            run_main(&p, "c11-native/0.5", &src),
            expect as i32 + 1,
            "ilog2({n})"
        );
    }
    for (n, expect) in ROUNDUP_CASES {
        let p = TempProject::new("log2-arr-roundup");
        let src = format!(
            "{LOG2_HEADER}unsigned long t[roundup_pow_of_two({n})];\n\
             int main(void) {{ return (int)(sizeof(t) / sizeof(t[0])); }}\n"
        );
        assert_eq!(
            run_main(&p, "c11-native/0.5", &src),
            expect as i32,
            "roundup({n})"
        );
    }
    for (n, expect) in ORDER_BASE_2_CASES {
        let p = TempProject::new("log2-arr-ob2");
        let src = format!(
            "{LOG2_HEADER}unsigned long t[order_base_2({n}) + 1];\n\
             int main(void) {{ return (int)(sizeof(t) / sizeof(t[0])); }}\n"
        );
        assert_eq!(
            run_main(&p, "c11-native/0.5", &src),
            expect as i32 + 1,
            "order_base_2({n})"
        );
    }
}

/// TEST-C-BUILTIN-BITOPS-03b — the same macros inside a function body's
/// `_Static_assert`s (a wrong fold cannot hide behind file-scope scoping).
#[test]
fn log2_header_shapes_in_body_static_asserts() {
    let mut body = String::from("int main(void) {\n");
    for (n, expect) in ILOG2_CASES {
        body += &format!("    _Static_assert(ilog2({n}) == {expect}, \"ilog2 {n}\");\n");
    }
    for (n, expect) in ROUNDUP_CASES {
        body +=
            &format!("    _Static_assert(roundup_pow_of_two({n}) == {expect}, \"roundup {n}\");\n");
    }
    for (n, expect) in ORDER_BASE_2_CASES {
        body += &format!("    _Static_assert(order_base_2({n}) == {expect}, \"ob2 {n}\");\n");
    }
    body += "    return 0;\n}\n";
    let src = format!("{LOG2_HEADER}{body}");
    let p = TempProject::new("log2-body");
    build_outcome(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("log2.h-shaped body asserts must build: {e}"));
}

/// TEST-C-BUILTIN-BITOPS-04 — the full numeric table against clang in one TU.
#[test]
fn builtin_values_match_clang_in_static_asserts() {
    let mut src = String::new();
    for (i, (call, expect)) in CASES.iter().enumerate() {
        src += &format!(
            "_Static_assert(({call}) == {}, \"case {i}\");\n",
            lit(*expect)
        );
    }
    src += "int main(void) { return 0; }\n";
    let p = TempProject::new("table");
    build_outcome(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("clang-pinned table must build: {e}"));
}

/// TEST-C-BUILTIN-BITOPS-05 — file-scope array lengths for every builtin
/// whose `value + 1` stays a sane array size. Block-scope array sizes are
/// evaluated through the runtime declaration path in this baseline (the
/// const folder is not consulted there), which is the K-11 runtime-builtin
/// branch's scope; that channel boundary is pinned by
/// `block_array_size_channel_is_runtime`.
#[test]
fn builtin_values_in_file_scope_array_lengths() {
    for (i, (call, expect)) in CASES
        .iter()
        .enumerate()
        .filter(|(_, (_, e))| *e >= 0 && *e + 1 <= 4096)
    {
        let p = TempProject::new(&format!("arr-file-{i}"));
        let src = format!(
            "unsigned long a[({call}) + 1];\n\
             int main(void) {{ return (int)(sizeof(a) / sizeof(a[0])); }}\n"
        );
        assert_eq!(
            run_main(&p, "c11-native/0.5", &src),
            *expect as i32 + 1,
            "file scope {call}"
        );
    }
}

/// TEST-C-BUILTIN-BITOPS-05b — the block-scope array-size channel: sizes of
/// function-body arrays are runtime-evaluated declarations in this baseline,
/// so a GNU builtin call there reports the undeclared-function diagnostic
/// (probed 2026-12-18; the same call folds in file-scope array lengths).
#[test]
fn block_array_size_channel_is_runtime() {
    let p = TempProject::new("arr-block-channel");
    let diags = check_error_diagnostics(
        &p,
        "c11-native/0.5",
        "int main(void) { unsigned long a[__builtin_clz(16u) + 1]; return 0; }\n",
    );
    assert!(
        diags
            .iter()
            .any(|d| d.code == "E-C11-DECLARATION" && d.message.contains("__builtin_clz")),
        "block array size must go through the runtime channel: {diags:?}"
    );
}

/// TEST-C-BUILTIN-BITOPS-06 — the static-initializer channel: file-scope
/// globals initialize through the synthetic init function (body-expression
/// lowering, global_var_decl.rs N-01d), which in this baseline has no GNU
/// builtins — the const folder is not consulted there, so a builtin call
/// reports the undeclared-function diagnostic. Constant-init folding for
/// globals lands with the K-11 runtime-builtin branch (out of this card's
/// scope by contract); the in-body `_Static_assert` context covers the same
/// fold values on the const path.
#[test]
fn static_initializer_channel_is_the_runtime_init_function() {
    let p = TempProject::new("init-channel");
    let diags = check_error_diagnostics(
        &p,
        "c11-native/0.5",
        "static int gv = __builtin_ffs(8);\nint main(void) { return gv; }\n",
    );
    assert!(
        diags
            .iter()
            .any(|d| d.code == "E-C11-DECLARATION" && d.message.contains("__builtin_ffs")),
        "static init must go through the runtime init function: {diags:?}"
    );
}

/// TEST-C-BUILTIN-BITOPS-07 — enum members in int range, value-pinned through
/// a `_Static_assert` that reads the enumerator back.
#[test]
fn builtin_values_in_enum_members() {
    let mut src = String::new();
    for (i, call, expect) in int_range_cases() {
        src += &format!("enum {{ e{i} = ({call}) }};\n");
        src += &format!("_Static_assert(e{i} == {}, \"enum {i}\");\n", lit(expect));
    }
    src += "int main(void) { return 0; }\n";
    let p = TempProject::new("enum");
    build_outcome(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("enum contexts must build: {e}"));
}

/// TEST-C-BUILTIN-BITOPS-08 — the case-label channel: labels parse through
/// the body expression parser (`body/parse_statement/switch.rs` calls
/// `parse_expr`, then extracts via `const_int_value`), which in this baseline
/// has no GNU builtins — the shared const folder is not consulted, so a
/// builtin label is rejected at parse (probed 2026-12-18, with and without
/// parentheses). Constant builtin labels land with the K-11 runtime-builtin
/// branch; the enum context pins the same values on the const path.
#[test]
fn case_label_channel_is_the_body_expression_parser() {
    let p = TempProject::new("case-channel");
    let diags = check_error_diagnostics(
        &p,
        "c11-native/0.5",
        "int pick(void) { switch (27) { case __builtin_clz(16u): return 1; \
         default: return 0; } }\n\
         int main(void) { return pick(); }\n",
    );
    assert!(
        diags.iter().any(|d| d.code == "E-C11-SYNTAX"),
        "builtin case label must be rejected on the baseline body channel: {diags:?}"
    );
}

/// TEST-C-BUILTIN-BITOPS-09 — bit-field widths: `width+1 <= 31` keeps the
/// neighbour in the same storage unit (sizeof == 4); an off-by-one at the
/// 32-bit boundary spills it to 8.
#[test]
fn builtin_values_as_bitfield_widths() {
    for (i, call, _) in CASES
        .iter()
        .enumerate()
        .filter(|(_, (_, e))| *e >= 0 && *e + 1 <= 31)
        .map(|(i, (c, e))| (i, *c, *e))
    {
        let p = TempProject::new(&format!("bitfield-{i}"));
        let src = format!(
            "struct S{i} {{ unsigned f: ({call}) + 1; unsigned g: 1; }};\n\
             int main(void) {{ return (int)sizeof(struct S{i}); }}\n"
        );
        assert_eq!(run_main(&p, "c11-native/0.5", &src), 4, "{call}");
    }
}

/// TEST-C-BUILTIN-BITOPS-10 — width/conversion pins from the card: `_l`/`_ll`
/// take 64-bit operands, negative operands convert to unsigned parameters.
#[test]
fn width_and_conversion_pins() {
    let p = TempProject::new("widths");
    let src = [
        "_Static_assert(__builtin_clzl(1UL << 40) == 23, \"l40\");",
        "_Static_assert(__builtin_clzll(1ULL << 63) == 0, \"ll63\");",
        "_Static_assert(__builtin_ctzll(1ULL << 63) == 63, \"ctz63\");",
        "_Static_assert(__builtin_ctzll(0x100000000ULL) == 32, \"ctz32\");",
        "_Static_assert(__builtin_clz(1u << 31) == 0, \"clz31\");",
        "_Static_assert(__builtin_ffs(0) == 0, \"ffs0\");",
        "_Static_assert(__builtin_ffs(8) == 4, \"ffs8\");",
        "_Static_assert(__builtin_clz(-1) == 0, \"neg\");",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    build_outcome(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("width/conversion pins must build: {e}"));
}

/// TEST-C-BUILTIN-BITOPS-11 — `__builtin_choose_expr` condition and
/// `aligned(...)` argument (both fold to constants clang agrees with).
#[test]
fn builtin_in_choose_expr_condition_and_aligned_argument() {
    let p = TempProject::new("ce-aligned");
    let src = "unsigned long ce[__builtin_choose_expr(__builtin_clzll(16UL) == 59, 3, 5)];\n\
               struct __attribute__((aligned(__builtin_ffs(8)))) A { char c; };\n\
               int main(void) {\n\
                   _Static_assert(sizeof(struct A) == 4, \"aligned(4)\");\n\
                   return (int)(sizeof(ce) / sizeof(ce[0]));\n\
               }\n";
    assert_eq!(run_main(&p, "c11-native/0.5", src), 3);
}

/// TEST-C-BUILTIN-BITOPS-12a — a non-constant argument stays rejected with a
/// "not a constant" diagnostic at the identifier.
#[test]
fn non_constant_argument_stays_rejected() {
    let p = TempProject::new("nonconst");
    let src = "unsigned g;\nunsigned long a[__builtin_clzll(g)];\n\
               int main(void) { return 0; }\n";
    let diags = check_error_diagnostics(&p, "c11-native/0.5", src);
    assert!(
        diags
            .iter()
            .any(|d| d.code == "E-TYPE-ARRAY-LENGTH" && d.message.contains("constant")),
        "non-constant argument must be rejected: {diags:?}"
    );
}

/// TEST-C-BUILTIN-BITOPS-12b — wrong arities are rejected, never panicking.
#[test]
fn wrong_arities_are_rejected() {
    let p = TempProject::new("arity0");
    let diags = check_error_diagnostics(
        &p,
        "c11-native/0.5",
        "unsigned long a[__builtin_clzll()];\nint main(void) { return 0; }\n",
    );
    assert!(!diags.is_empty(), "zero-argument call must be rejected");

    let p = TempProject::new("arity2");
    let diags = check_error_diagnostics(
        &p,
        "c11-native/0.5",
        "unsigned long a[__builtin_clzll(16UL, 2)];\nint main(void) { return 0; }\n",
    );
    assert!(
        diags.iter().any(|d| d.code == "E-C11-SYNTAX"),
        "two-argument call must be rejected: {diags:?}"
    );
}

/// TEST-C-BUILTIN-BITOPS-12c — `clz(0)`/`ctz(0)` are undefined; clang treats
/// them as not-an-integer-constant-expression (file-scope array length lands
/// in the VLA error, `_Static_assert` says non-constant). utiny must reject
/// them the same way instead of inventing a value.
#[test]
fn clz_zero_and_ctz_zero_match_clang_rejection() {
    let p = TempProject::new("clz0");
    let diags = check_error_diagnostics(
        &p,
        "c11-native/0.5",
        "int a[__builtin_clz(0)];\nint b[__builtin_ctz(0)];\nint main(void) { return 0; }\n",
    );
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("__builtin_clz") || d.message.contains("__builtin_ctz")),
        "clz(0)/ctz(0) must be rejected like clang: {diags:?}"
    );

    let p = TempProject::new("clz0-sa");
    let diags = check_error_diagnostics(
        &p,
        "c11-native/0.5",
        "_Static_assert(__builtin_clz(0) != -1, \"a\");\nint main(void) { return 0; }\n",
    );
    assert!(
        !diags.is_empty(),
        "clz(0) in _Static_assert must be rejected like clang: {diags:?}"
    );
}
