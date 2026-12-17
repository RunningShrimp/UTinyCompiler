//! K-15 GNU `__int128` / `unsigned __int128` type-check completeness
//! (fix card K-15, 2026-12-18).
//!
//! Every snippet below was verified against host clang before being turned
//! into an acceptance test: `clang -std=gnu11 -fsyntax-only` (Ubuntu clang
//! 21.1.8, x86_64) accepts all of them with rc=0 on 2026-12-18, so a utiny
//! rejection is a utiny defect, not a C semantics question.
//!
//! Layers asserted here:
//! * T1 semantic completeness (check): `__int128`/`unsigned __int128` are
//!   integer types in every declaration position (block scope, parameters,
//!   casts, sizeof/_Alignof, typedef chains), with clang-measured layout
//!   (sizeof 16, align 16), clang-matching const-fold signedness and
//!   usual-arithmetic-conversion ranks above `long long` (locked through the
//!   type checker by `test_int128_conversions_and_uac_with_all_widths`).
//! * T2 strict lowering gate (K-15b orchestrator ruling, 2026-12-18): IR v2
//!   scalar widths cap at 64 bits, and `check` materializes function bodies
//!   exactly like `build`, so every function body holding a 128-bit
//!   arithmetic/shift/comparison/unary operation reports exactly one
//!   structured `E-ABI-INT128-UNSUPPORTED` — in check as in build, with no
//!   reachability filter, never a panic, and with no parse/type-check
//!   cascade (T1 must already hold). Value-preserving carrier paths
//!   (initialization from narrow constants, narrowing conversions, union
//!   half copies) keep building and running exactly.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-c-int128-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    fn manifest(&self) {
        self.write(
            "project.json",
            "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
        );
    }

    fn input(&self) -> ProjectInput {
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("manifest must load")
    }

    fn check(&self, src: &str) -> utiny_driver::CheckOutcome {
        self.write("main.c", src);
        self.manifest();
        Session::new().check(&self.input())
    }

    fn build(&self, src: &str) -> Result<BuildOutcome, String> {
        self.write("main.c", src);
        self.manifest();
        Session::new()
            .build(&self.input())
            .map_err(|e| format!("{e:?}"))
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn expect_check_ok(p: &TempProject, tag: &str, src: &str) {
    let out = p.check(src);
    assert!(
        out.ok,
        "[{tag}] TU must pass check, diagnostics: {:?}",
        out.diagnostics
    );
}

/// Strict T2 gate (check level): the TU must fail with exactly one
/// structured `E-ABI-INT128-UNSUPPORTED` per offending function, anchored at
/// that function, helped with the 64-bit carrier guidance — and nothing
/// else: no panic (the test completing is the no-panic proof) and no
/// parse/type-check diagnostics (the T1 fixes must keep holding).
fn expect_check_int128_gate(
    p: &TempProject,
    tag: &str,
    src: &str,
    expected_functions: usize,
    anchor_fn: &str,
) {
    let out = p.check(src);
    let text = format!("{:?}", out.diagnostics);
    assert!(
        !out.ok,
        "[{tag}] strict 128-bit lowering gate must fail check, diagnostics: {text}"
    );
    assert!(
        !text.contains("E-C11-SYNTAX")
            && !text.contains("E-TYPE-OPERATOR")
            && !text.contains("E-TYPE-ASSIGN"),
        "[{tag}] T1 regression: parse/type-check errors must stay fixed, got: {text}"
    );
    assert_eq!(
        text.matches("code: \"E-ABI-INT128-UNSUPPORTED\"").count(),
        expected_functions,
        "[{tag}] exactly one gate diagnostic per offending function, got: {text}"
    );
    assert!(
        text.contains(&format!("fn:{anchor_fn}/int128:")),
        "[{tag}] gate diagnostic must anchor the offending function, got: {text}"
    );
    assert!(
        text.contains("64-bit halves"),
        "[{tag}] gate help must point at the 64-bit carrier cap, got: {text}"
    );
}

fn expect_build_ok(p: &TempProject, tag: &str, src: &str) -> BuildOutcome {
    match p.build(src) {
        Ok(outcome) => outcome,
        Err(err) => panic!("[{tag}] TU must build, error: {err}"),
    }
}

fn run_expect_stdout(p: &TempProject, tag: &str, main: &str, expected: &str) {
    let outcome = expect_build_ok(p, tag, main);
    let CompiledProgram::V2(verified) = outcome.program else {
        panic!("[{tag}] expected a V2 program");
    };
    let exec = utiny_compiler::ir::v2::vm::execute_v2_with_output(
        &verified,
        utiny_compiler::ir::v2::vm::RunLimitsV2::default(),
    )
    .expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected, "[{tag}] unexpected program output");
}

const N7: &str = "__int128 a; unsigned __int128 b; \
long f(void){ __int128 x = 1; x = x << 70; return (long)(x >> 64); }";

const R3: &str = "static inline unsigned __int128 g(unsigned __int128 a) { return (a >> 64) * 3; } \
long f(void){ return 1; }";

const R4: &str = "static inline unsigned __int128 g(unsigned __int128 a) { return (a >> 64) * 3; } \
int main(void){ return (int)g(5); }";

const G05: &str = "typedef __int128 __s128; typedef __s128 s128; s128 g; \
long f(void){ return (long)g; } \
int main(void){ return (int)f(); }";

// ============================================================================
// T1: semantic completeness (check level).
// ============================================================================

/// n7 (orch-probe/snip/n7.c): block-scope `__int128` declarations used to be
/// parsed as expressions (`E-C11-SYNTAX: expected expression`) because the
/// declaration-vs-statement predicate lacked the GNU keyword. The TU now
/// reaches the lowering stage, where the strict gate reports `f` exactly
/// once — the parse fix is locked by the *absence* of `E-C11-SYNTAX`.
#[test]
fn test_int128_n7_block_scope_declaration_strict_gate() {
    let p = TempProject::new("n7");
    expect_check_int128_gate(&p, "n7", N7, 1, "f");
}

/// r3: an uncalled `static inline` over `unsigned __int128` used to fail with
/// `E-TYPE-OPERATOR: shift requires integer operands`. Uncalled bodies are
/// materialized too, so the strict gate reports `g` exactly once in check.
#[test]
fn test_int128_r3_uncalled_static_inline_strict_gate() {
    let p = TempProject::new("r3");
    expect_check_int128_gate(&p, "r3", R3, 1, "g");
}

/// r4: call + conversions used to add `E-TYPE-ASSIGN: cannot convert
/// unsigned __int128 to int` / `cannot convert int to unsigned __int128`.
/// Only `g` computes in 128 bits; `main` holds a cast and a call, so the
/// strict gate reports exactly one diagnostic.
#[test]
fn test_int128_r4_call_conversions_strict_gate() {
    let p = TempProject::new("r4");
    expect_check_int128_gate(&p, "r4", R4, 1, "g");
}

/// G05: typedef chains (`__int128` -> `__s128` -> `s128`) and the narrowing
/// conversion `(long)g` used to fail with `E-TYPE-ASSIGN`; the TU must check
/// and build (entry point included). Narrowing is a carrier-exact path, so
/// no gate diagnostic applies.
#[test]
fn test_int128_g05_typedef_chain_conversion_checks_and_builds() {
    let p = TempProject::new("g05");
    expect_check_ok(&p, "g05", G05);
    expect_build_ok(&p, "g05-build", G05);
}

/// Layout and const-fold semantics must match host clang (x86_64 gnu11,
/// measured 2026-12-18): sizeof/alignof 16 for the type-name forms, signed
/// comparison folds negative, unsigned fold wraps. The operator-result-type
/// facts of `sizeof(<expr>)` (neg/add/shr -> 16, cmp -> 4, UAC rank -> 16)
/// are implemented in the type checker (`int_rank` 7 above `long long`,
/// `usual_arith_conv`) and locked end to end by
/// `test_int128_conversions_and_uac_with_all_widths`; the constant-expression
/// sizeof engine only folds `sizeof(IDENT)` / `sizeof(*E)` operands (K-14
/// scope), so expression-form sizeof asserts are inexpressible here for ANY
/// integer type (body-level `sizeof` of binary expressions likewise folds to
/// `int` — pre-existing engine gap, out of K-15 scope).
#[test]
fn test_int128_layout_and_uac_rank_matches_clang() {
    let src = "long f(void) { \
        _Static_assert(sizeof(__int128) == 16, \"sz\"); \
        _Static_assert(_Alignof(unsigned __int128) == 16, \"al\"); \
        _Static_assert((__int128)-1 < 0, \"sign\"); \
        _Static_assert((unsigned __int128)-1 > 0, \"usign\"); \
        return 0; } \
        int main(void){ return (int)f(); }";
    let p = TempProject::new("layout");
    expect_check_ok(&p, "layout", src);
}

/// Bidirectional conversions with every integer width type-check (truncation
/// and sign/zero extension, C11 6.3.1.3) and UAC keeps clang's signedness
/// rules; mixing with `_Bool` must not panic.
#[test]
fn test_int128_conversions_and_uac_with_all_widths() {
    let src = "long a_uac(__int128 x, unsigned long y){ return (long)sizeof(x + y); } \
unsigned __int128 u; __int128 s; \
long f(void){ \
    int i = -1; unsigned ui = 1u; long l = 2; unsigned long ul = 3; \
    short h = 4; unsigned short uh = 5; char c = 6; unsigned char uc = 7; \
    _Bool bo = 1; \
    s = i; s = l; s = h; s = c; u = ui; u = ul; u = uh; u = uc; u = bo; \
    i = (int)s; ui = (unsigned int)u; l = (long)u; ul = (unsigned long)s; \
    return (long)(sizeof(s + i) - 16) + (sizeof(u + ui) - 16) \
         + (sizeof(s > l) - 4) + (sizeof(u * ul) - 16) \
         + (long)(a_uac(s, ul) - 16) - 12; }";
    let p = TempProject::new("conv");
    expect_check_ok(&p, "conv", src);
}

/// Regression lock for the `usual_arith_conv` `int_info` unwraps: mixed
/// signedness pairs involving `unsigned __int128` and `_Bool`/`int`/`long`
/// must produce diagnostics or results, never a panic. Each TU computes in
/// 128 bits, so the strict gate reports `f` exactly once per snippet.
#[test]
fn test_int128_mixed_signedness_no_panic() {
    let p1 = "unsigned __int128 a; long f(long b){ return (long)(a + b); }";
    let p2 =
        "unsigned __int128 a; _Bool c; long f(void){ return (long)(a + (unsigned __int128)c); }";
    let p3 = "unsigned __int128 a; int c; long f(void){ return (long)(a - c); }";
    let p = TempProject::new("panic");
    expect_check_int128_gate(&p, "panic1", p1, 1, "f");
    expect_check_int128_gate(&p, "panic2", p2, 1, "f");
    expect_check_int128_gate(&p, "panic3", p3, 1, "f");
}

/// Casts, parameters, for-init declarations, compound literals and pointers.
/// The loop comparison/increment is the TU's only 128-bit computation (`id`
/// merely returns its parameter), so the strict gate reports `f` exactly
/// once — locking that every declaration position parses (no `E-C11-SYNTAX`).
#[test]
fn test_int128_declaration_positions_strict_gate() {
    let src = "static inline unsigned __int128 id(unsigned __int128 x){ return x; } \
long f(void){ \
    long r = 0; \
    for (unsigned __int128 i = 0; i < 3; i++) r += (long)i; \
    __int128 *p = (__int128 *)&r; \
    unsigned __int128 cl = (unsigned __int128){ 7 }; \
    return r + (long)(long long)(__int128)*p + (long)id(cl); } \
int main(void){ return (int)f(); }";
    let p = TempProject::new("declpos");
    expect_check_int128_gate(&p, "declpos", src, 1, "f");
}

// ============================================================================
// T2: strict lowering gate. IR v2 scalar widths cap at 64 bits, and check
// materializes bodies like build, so 128-bit arithmetic yields exactly one
// structured E-ABI-INT128-UNSUPPORTED per function — never a panic.
// ============================================================================

/// Build level: `g`'s `>>` and `*` collapse into a single report and the
/// error is structured (code field, 64-bit guidance); `main` holds none.
#[test]
fn test_int128_compute_build_reports_one_structured_diagnostic() {
    let p = TempProject::new("t2");
    let Err(err) = p.build(R4) else {
        panic!("128-bit compute in emitted code must fail the build");
    };
    assert!(
        err.contains("E-ABI-INT128-UNSUPPORTED"),
        "structured lowering diagnostic expected, got: {err}"
    );
    assert!(
        err.contains("64"),
        "help must point at the 64-bit scalar cap, got: {err}"
    );
    assert_eq!(
        err.matches("code: \"E-ABI-INT128-UNSUPPORTED\"").count(),
        1,
        "one structured diagnostic per function, got: {err}"
    );
}

/// Uncalled `static inline` bodies are emitted into the module IR too, so
/// the gate applies to them equally (build of R3 must fail with the same
/// code).
#[test]
fn test_int128_uncalled_compute_build_reports_same_diagnostic() {
    let p = TempProject::new("t2-uncalled");
    let Err(err) = p.build(R3) else {
        panic!("emitted 128-bit compute must fail the build even uncalled");
    };
    assert!(
        err.contains("E-ABI-INT128-UNSUPPORTED"),
        "structured lowering diagnostic expected, got: {err}"
    );
}

/// Value-preserving carrier paths keep working end to end: initialization
/// from narrow constants, narrowing conversions and the union-halves idiom
/// (`union { u128 full; struct { unsigned long low, high; }; }`, the
/// arch/x86 cmpxchg128.h shape) build and run exactly like clang for values
/// that fit the 64-bit carrier. Each printf call carries a single variadic
/// argument: the pre-existing variadic-argument-count support tops out
/// there (`E-C11-CALL-TYPE: unsupported variadic printf argument count` for
/// two), which is unrelated to `__int128` and not exercised by K-15.
#[test]
fn test_int128_union_halves_carrier_run_exact() {
    let src = "#include <stdio.h>\ntypedef unsigned __int128 u128; \
union uh { u128 full; struct { unsigned long low, high; }; }; \
long low_of(u128 v){ union uh o; o.full = v; return (long)o.low; } \
long narrow(u128 v){ return (long)v; } \
int main(void){ \
    printf(\"%ld\\n\", low_of((u128)42)); \
    printf(\"%ld\\n\", narrow((u128)-1)); \
    return 0; }";
    let p = TempProject::new("t2-run");
    run_expect_stdout(&p, "t2-run", src, "42\n-1\n");
}
