mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, build_resp, check_resp};
use serde_json::json;
use utiny_compiler::{
    Diagnostic, DiagnosticBag, DiagnosticLimits, ProjectInput, Session, SourceSpan,
};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-v06-c23-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write");
    }

    fn manifest(&self, profile: &str, files: &[&str]) -> ProjectInput {
        let manifest = json!({
            "language_profile": profile,
            "target": "native",
            "stdlib": true,
            "modules": [
                { "id": "main", "files": files }
            ]
        });
        self.write("project.json", &manifest.to_string());
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("load manifest")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_c_profile(profile: &str, code: &str) -> (i64, String) {
    let p = TempProject::new();
    p.write("main.c", code);
    let input = p.manifest(profile, &["main.c"]);
    let session = Session::new();
    let resp = build_resp(&session, &input);
    assert_eq!(
        resp.status,
        Status::Ok,
        "profile={profile} failed: {:?}",
        resp.diagnostics
    );
    let val = resp.result["language_result"]
        .as_i64()
        .or_else(|| resp.result["language_result"]["value"].as_i64())
        .expect("i32/i64 return");
    let stdout = resp.result["stdout"].as_str().unwrap_or("").to_owned();
    (val, stdout)
}

// TEST-STD-C11-ANON: ISO C11 §6.7.2.1p13 anonymous struct/union members (both c11/0.3 and c23/0.4)
#[test]
fn test_std_c11_anonymous_struct_and_union_members() {
    let code = r#"
struct Packet {
    int kind;
    union {
        int ival;
        struct {
            short lo;
            short hi;
        };
    };
};

int main(void) {
    struct Packet p = {0};
    p.kind = 1;
    p.lo = 3;
    p.hi = 4;
    int sum = p.kind + p.lo + p.hi;
    p.ival = 42;
    return sum + p.ival;
}
"#;
    for profile in ["c11/0.3", "c23/0.4"] {
        let (ret, _) = run_c_profile(profile, code);
        assert_eq!(ret, 50, "profile={profile}");
    }
}

// TEST-STD-C11-COMPOUND: C11 §6.5.2.5 compound literals + §6.7.9 array designated initializers
#[test]
fn test_std_c11_compound_literals_and_array_designators() {
    let code = r#"
struct Vec2 { int x; int y; };

static int dot(struct Vec2 a, struct Vec2 b) {
    return a.x * b.x + a.y * b.y;
}

int main(void) {
    int lut[6] = { [1] = 10, [4] = 25, [5] = 7 };
    int d = dot((struct Vec2){ .x = 3, .y = 4 }, (struct Vec2){ 2, 5 });
    int *arr = (int[]){ 1, 2, 3 };
    return lut[0] + lut[1] + lut[4] + lut[5] + d + arr[0] + arr[2];
}
"#;
    for profile in ["c11/0.3", "c23/0.4"] {
        let (ret, _) = run_c_profile(profile, code);
        // 0 + 10 + 25 + 7 + (6+20) + 1 + 3 = 72
        assert_eq!(ret, 72, "profile={profile}");
    }
}

// TEST-STD-C11-STATIC-ASSERT: C11 §6.7.10 _Static_assert + §6.7.5 _Alignas + pass/fail diagnostics
#[test]
fn test_std_c11_static_assert_and_alignas() {
    let ok_code = r#"
_Static_assert(sizeof(int) == 4, "int must be 4 bytes");
_Static_assert(sizeof(long) == 8, "LP64-det long must be 8 bytes");

struct Aligned {
    _Alignas(8) int v;
};

int main(void) {
    _Static_assert(2 + 2 == 4, "math holds");
    struct Aligned a = { 19 };
    return a.v + (int)_Alignof(long);
}
"#;
    for profile in ["c11/0.3", "c23/0.4"] {
        let (ret, _) = run_c_profile(profile, ok_code);
        assert_eq!(ret, 27, "profile={profile}");
    }

    let bad_code = r#"
_Static_assert(1 == 2, "broken invariant");
int main(void) { return 0; }
"#;
    let p = TempProject::new();
    p.write("main.c", bad_code);
    let input = p.manifest("c11/0.3", &["main.c"]);
    let resp = check_resp(&Session::new(), &input);
    assert_eq!(resp.status, Status::Failed);
    assert!(
        resp.diagnostics
            .iter()
            .any(|d| d.code == "E-C-STATIC-ASSERT"),
        "expected E-C-STATIC-ASSERT, got {:?}",
        resp.diagnostics
    );
}

// TEST-STD-C11-GENERIC: C11 §6.5.1.1 _Generic selection expression + no-match diagnostic
#[test]
fn test_std_c11_generic_selection() {
    let code = r#"
#define KIND(x) _Generic((x), int: 10, double: 20, char *: 30, default: 99)

int main(void) {
    int a = 1;
    double b = 2.0;
    char s[4] = "hi";
    long c = 3L;
    return KIND(a) + KIND(b) + KIND(&s[0]) + KIND(c);
}
"#;
    for profile in ["c11/0.3", "c23/0.4"] {
        let (ret, _) = run_c_profile(profile, code);
        assert_eq!(ret, 159, "profile={profile}");
    }

    let bad_code = r#"
int main(void) {
    double x = 1.0;
    return _Generic((x), int: 1, long: 2);
}
"#;
    let p = TempProject::new();
    p.write("main.c", bad_code);
    let input = p.manifest("c11/0.3", &["main.c"]);
    let resp = check_resp(&Session::new(), &input);
    assert_eq!(resp.status, Status::Failed);
    assert!(
        resp.diagnostics.iter().any(|d| d.code == "E-C-TYPE"),
        "expected E-C-TYPE, got {:?}",
        resp.diagnostics
    );
}

// TEST-STD-C11-CAST-LVALUE: pointer-cast lvalue deref + explicit array-to-pointer cast + array decay on assign
#[test]
fn test_std_c11_pointer_cast_lvalue_and_array_decay() {
    let code = r#"
#include <stdint.h>

typedef char *str_t;

int main(void) {
    uint8_t buf[8] = {0};
    *(uint32_t *)buf = 0x04030201u;
    uint32_t readback = *(const uint32_t *)buf;

    char text[6] = "hello";
    str_t p = (str_t)text;
    char *q = text;
    int sum = (int)(readback & 0xffu) + (int)p[0] + (int)q[4];
    return sum;
}
"#;
    for profile in ["c11/0.3", "c23/0.4"] {
        let (ret, _) = run_c_profile(profile, code);
        // 1 + 'h'(104) + 'o'(111) = 216
        assert_eq!(ret, 216, "profile={profile}");
    }
}

// TEST-STD-C23-KEYWORDS: C23 native bool/true/false/nullptr/nullptr_t/static_assert(1-arg)/alignof/alignas + C11 isolation
#[test]
fn test_std_c23_native_keywords_nullptr_and_c11_isolation() {
    let c23_code = r#"
#include <stddef.h>

static_assert(__STDC_VERSION__ == 202311L);
static_assert(alignof(long) == 8, "LP64-det");

static bool is_null_ptr(const int *p) {
    return p == nullptr;
}

int main(void) {
    alignas(8) bool flag = true;
    bool off = false;
    nullptr_t np = nullptr;
    int *p = np;
    bool cond = is_null_ptr(p) && flag && !off && !(bool)nullptr;
    return cond ? 42 : 0;
}
"#;
    let (ret, _) = run_c_profile("c23/0.4", c23_code);
    assert_eq!(ret, 42);

    // Profile isolation: in c11/0.3, `bool` and `nullptr` are ordinary identifiers when <stdbool.h> is not included!
    let c11_compat = r#"
int main(void) {
    int bool = 10;
    int nullptr = 32;
    return bool + nullptr;
}
"#;
    let (ret11, _) = run_c_profile("c11/0.3", c11_compat);
    assert_eq!(ret11, 42);

    // nullptr must NOT implicitly convert to int in c23/0.4
    let bad_nullptr_int = r#"
int main(void) {
    int x = nullptr;
    return x;
}
"#;
    let p = TempProject::new();
    p.write("main.c", bad_nullptr_int);
    let input = p.manifest("c23/0.4", &["main.c"]);
    let resp = check_resp(&Session::new(), &input);
    assert_eq!(resp.status, Status::Failed);
}

// TEST-STD-C23-CONSTEXPR-TYPEOF-AUTO: C23 constexpr, typeof, typeof_unqual, auto, enum : underlying
#[test]
fn test_std_c23_constexpr_typeof_auto_and_typed_enum() {
    let code = r#"
#include <stdint.h>

enum Mode : uint8_t {
    MODE_A = 5,
    MODE_B = 200
};

constexpr int BASE = 12;
constexpr int DOUBLE_BASE = BASE * 2;
static_assert(DOUBLE_BASE == 24);
static_assert(sizeof(enum Mode) == 1);

int main(void) {
    int arr[BASE];
    arr[0] = DOUBLE_BASE;
    const int cx = 7;
    typeof(cx) y = 3;
    typeof_unqual(cx) z = 4;
    z = z + 1;
    auto inferred = arr[0] + y + z;
    enum Mode m = MODE_A;
    return inferred + (int)m;
}
"#;
    let (ret, _) = run_c_profile("c23/0.4", code);
    // 24 + 3 + 5 + 5 = 37
    assert_eq!(ret, 37);

    // Non-constant constexpr must fail with E-C23-CONSTEXPR
    let bad_constexpr = r#"
int runtime_val(void) { return 5; }
int main(void) {
    constexpr int x = runtime_val();
    return x;
}
"#;
    let p = TempProject::new();
    p.write("main.c", bad_constexpr);
    let input = p.manifest("c23/0.4", &["main.c"]);
    let resp = check_resp(&Session::new(), &input);
    assert_eq!(resp.status, Status::Failed);
    assert!(
        resp.diagnostics.iter().any(|d| d.code == "E-C23-CONSTEXPR"),
        "expected E-C23-CONSTEXPR, got {:?}",
        resp.diagnostics
    );
}

// TEST-STD-C23-LITERALS-BITINT: C23 0b binary, digit separators, {}, unnamed params, labels before decl, _BitInt(N)
#[test]
fn test_std_c23_literals_empty_init_unnamed_params_and_bitint() {
    let code = r#"
struct Pair { int a; int b; };

static int keep_second(int, int x) {
    return x;
}

int main(void) {
    int bin = 0b1010'0101;
    int dec = 1'000 + 2'000;
    int hex = 0x00'10;
    struct Pair p = {};
    int arr[4] = {};

    unsigned _BitInt(5) u5 = 30uwb;
    u5 = u5 + 5uwb; // wraps mod 32 -> 3
    _BitInt(4) s4 = 7wb;
    s4 = s4 + 1wb; // wraps signed 4-bit -> -8

    goto start_decl;
start_decl:
    int after_label = keep_second(99, 7);
    int res = (bin == 165) + (dec == 3000) + (hex == 16)
        + p.a + p.b + arr[3] + (int)u5 + (int)s4 + after_label;
    goto done;
done:
    return res;
}
"#;
    let (ret, _) = run_c_profile("c23/0.4", code);
    // 1 + 1 + 1 + 0 + 0 + 0 + 3 + (-8) + 7 = 5
    assert_eq!(ret, 5);
}

// TEST-STD-C23-ATTRS: C23 [[nodiscard]], [[maybe_unused]], [[fallthrough]], [[deprecated]] + SPEC-CHECK-001
#[test]
fn test_std_c23_attributes_and_warning_integration() {
    let code = r#"
[[nodiscard]] static int must_use(int x) { return x + 1; }
[[deprecated]] static int old_fn(void) { return 2; }

static int classify([[maybe_unused]] int ignored, int k) {
    [[maybe_unused]] int spare = 99;
    int out = 0;
    switch (k) {
        case 1:
            out += 10;
            [[fallthrough]];
        case 2:
            out += 5;
            break;
        default:
            out += 1;
            break;
    }
    return out;
}

int main(void) {
    must_use(5); // triggers W-C23-NODISCARD
    int a = old_fn(); // triggers W-C23-DEPRECATED
    return classify(0, 1) + a;
}
"#;
    let p = TempProject::new();
    p.write("main.c", code);
    let input = p.manifest("c23/0.4", &["main.c"]);
    let resp = build_resp(&Session::new(), &input);
    assert_eq!(resp.status, Status::Ok, "diags: {:?}", resp.diagnostics);
    assert_eq!(resp.result["language_result"]["value"].as_i64(), Some(17));
    assert!(
        resp.diagnostics.iter().any(|d| d.code == "W-C23-NODISCARD"),
        "expected W-C23-NODISCARD, got {:?}",
        resp.diagnostics
    );
    assert!(
        resp.diagnostics
            .iter()
            .any(|d| d.code == "W-C23-DEPRECATED"),
        "expected W-C23-DEPRECATED, got {:?}",
        resp.diagnostics
    );
    // [[maybe_unused]] and [[fallthrough]] must suppress unused/fallthrough warnings
    assert!(
        !resp.diagnostics.iter().any(|d| matches!(
            d.code.as_str(),
            "W-UNUSED-PARAM" | "W-UNUSED-LOCAL" | "W-C11-SWITCH-FALLTHROUGH"
        )),
        "unexpected warning despite C23 attributes: {:?}",
        resp.diagnostics
    );
}

// TEST-STD-C23-PREPROC-STDLIB: #elifdef, #elifndef, #warning, __VA_OPT__, <stdbit.h>, <stdckdint.h>, <limits.h>
#[test]
fn test_std_c23_preproc_and_stdbit_stdckdint_headers() {
    let code = r#"
#include <stdint.h>
#include <limits.h>
#include <stdbit.h>
#include <stdckdint.h>

#define FEATURE_B 1

#ifdef FEATURE_A
#define PICKED 1
#elifdef FEATURE_B
#define PICKED 20
#elifndef FEATURE_C
#define PICKED 3
#else
#define PICKED 4
#endif

#define SUM_OPT(a, ...) ((a) __VA_OPT__(+) __VA_ARGS__)

int main(void) {
    static_assert(CHAR_BIT == 8);
    static_assert(BITINT_MAXWIDTH == 64);

    int va1 = SUM_OPT(5);
    int va2 = SUM_OPT(5, 7);

    unsigned int lz = stdc_leading_zeros_ui(1u); // 31
    unsigned int tz = stdc_trailing_zeros_ui(8u); // 3
    unsigned int pop = stdc_count_ones_ui(0b101101u); // 4
    unsigned int bw = stdc_bit_width_ui(16u); // 5
    bool pow2 = stdc_has_single_bit_ui(32u); // true (1)

    int out_ok = 0;
    bool ov1 = ckd_add(&out_ok, 10, 15); // false, out_ok = 25
    int out_ov = 0;
    bool ov2 = ckd_add(&out_ov, INT_MAX, 1); // true

    return PICKED + va1 + va2 + (int)(lz + tz + pop + bw) + (int)pow2 + out_ok + (ov1 ? 100 : 0) + (ov2 ? 1 : 0);
}
"#;
    let (ret, _) = run_c_profile("c23/0.4", code);
    // 20 + 5 + 12 + (31+3+4+5=43) + 1 + 25 + 0 + 1 = 107
    assert_eq!(ret, 107);
}

// TEST-STD-EXPLAIN-PARITY: 100% --explain coverage for SPEC-STD-001 codes + --deny-warnings + --jobs 1 == --jobs 4 byte parity
#[test]
fn test_std_explain_deny_warnings_and_parallel_parity() {
    let base_session = Session::new();
    for code in [
        "E-C-STATIC-ASSERT",
        "E-C-TYPE",
        "E-C23-CONSTEXPR",
        "E-C23-BITINT",
        "W-C23-NODISCARD",
        "W-C23-DEPRECATED",
        "E-TYPE-GENERIC-METHOD-IFACE",
        "E-TYPE-STRUCT-LIT-KEY",
    ] {
        let rule = base_session
            .explain(code, None)
            .unwrap_or_else(|| panic!("missing --explain rule for {code}"));
        assert_eq!(rule.code, code);
        assert!(!rule.summary.is_empty());
    }

    // --deny-warnings upgrades W-C23-NODISCARD to error and blocks build
    let p = TempProject::new();
    p.write(
        "main.c",
        r#"[[nodiscard]] static int calc(int x) { return x + 1; }
int main(void) { calc(4); return 0; }
"#,
    );
    let input = p.manifest("c23/0.4", &["main.c"]);
    let strict_session = Session::new().with_deny_warnings(true);
    let err = strict_session
        .build(&input)
        .expect_err("deny_warnings must block W-C23-NODISCARD build");
    assert!(err.diagnostics.iter().any(|d| d.code == "W-C23-NODISCARD"));

    // Multi-module c23/0.4 --jobs 1 == --jobs 4 byte-identical LLVM IR
    let p2 = TempProject::new();
    p2.write(
        "helper.c",
        r#"#include <stdbit.h>
int pop32(unsigned int x) { return (int)stdc_count_ones_ui(x); }
"#,
    );
    p2.write(
        "main.c",
        r#"int pop32(unsigned int x);
int main(void) {
    constexpr unsigned int mask = 0b1101'0101u;
    return pop32(mask);
}
"#,
    );
    let manifest = json!({
        "language_profile": "c23/0.4",
        "target": "native",
        "stdlib": true,
        "modules": [
            { "id": "helper", "files": ["helper.c"] },
            { "id": "main", "files": ["main.c"], "deps": ["helper"] }
        ]
    });
    p2.write("project.json", &manifest.to_string());
    let input2 =
        ProjectInput::from_manifest_file(p2.0.join("project.json")).expect("load manifest");
    let s1 = Session::new().with_jobs(1);
    let s4 = Session::new().with_jobs(4);
    let b1 = s1.build(&input2).expect("jobs 1 build");
    let b4 = s4.build(&input2).expect("jobs 4 build");
    let (
        utiny_compiler::CompiledProgram::V3 { module: m1, .. },
        utiny_compiler::CompiledProgram::V3 { module: m4, .. },
    ) = (&b1.program, &b4.program)
    else {
        panic!("expected V3 SSA modules");
    };
    let ll1 =
        utiny_backend_llvm::emit_ssa_module(m1, &utiny_backend_llvm::spi::EmitOpts::default())
            .unwrap()
            .llvm_ir;
    let ll4 =
        utiny_backend_llvm::emit_ssa_module(m4, &utiny_backend_llvm::spi::EmitOpts::default())
            .unwrap()
            .llvm_ir;
    assert_eq!(ll1, ll4);
    let exec = common::native_oracle::run_compiled_program_native(&b1.program, None, &[], true)
        .expect("exec");
    assert_eq!(
        exec.values,
        vec![common::native_oracle::ScalarVal::Int {
            width: common::native_oracle::IntWidth::I32,
            signed: true,
            bits: 5,
        }]
    );
}

// TEST-OSS-C11-REGRESSIONS: real-world multi-TU C11/C23 patterns uncovered by open-source benchmarking
#[test]
fn test_oss_c11_real_world_regressions() {
    let p = TempProject::new();
    p.write(
        "src/box.h",
        r#"#include <stddef.h>
typedef struct {
    int a;
    int b;
} anon_first_t;
typedef struct {
    unsigned int flags : 4;
    unsigned int tag : 4;
    int val;
} bitbox_t;
struct opaque_handle;
struct opaque_handle *opaque_make(int x, void *(alloc)(size_t));
int opaque_read(struct opaque_handle *h, int idx);
void opaque_free(struct opaque_handle *h);
int sum_bitbox(bitbox_t *b);
int sum_rows(unsigned char m[][4], int rows);
"#,
    );
    p.write(
        "src/impl.c",
        r#"#include <stdlib.h>
#include <string.h>
#include "box.h"

#define ADD3(x, y, z) \
    ((x) + (y) + (z))

struct opaque_handle {
    int count;
    int items[];
};

struct opaque_handle *opaque_make(int x, void *(alloc)(size_t)) {
    struct opaque_handle *h = (struct opaque_handle *)alloc(sizeof(struct opaque_handle) + 4 * sizeof(int));
    if (h == 0) {
        return NULL;
    }
    h->count = 3;
    int src[3] = { x, x + 10, x + 20 };
    memcpy(&h->items[0], src, 3 * sizeof(int));
    return h;
}

int opaque_read(struct opaque_handle *h, int idx) {
    while (1) {
        return h->items[idx > 0 ? idx - 1 : 0];
    }
}

void opaque_free(struct opaque_handle *h) {
    free(h);
}

int sum_bitbox(bitbox_t *b) {
    b->flags = 3;
    b->flags += 2;
    b->tag = 4;
    return (int)b->flags + (int)b->tag + ADD3(
        b->val,
        1,
        2
    );
}

int sum_rows(unsigned char m[][4], int rows) {
    int acc = 0;
    for (int r = 0; r < rows; r++) {
        for (int c = 0; c < 4; c++) {
            acc += (int)m[r][c];
        }
    }
    return acc;
}
"#,
    );
    p.write(
        "src/main.c",
        r#"#include <stdlib.h>
typedef struct {
    long unrelated;
} extra_anon_before_include_t;
#include "box.h"

static void *(*g_alloc)(size_t) = malloc;

int main(void) {
    extra_anon_before_include_t u = { 1 };
    (void)u;
    struct opaque_handle *h = opaque_make(5, g_alloc);
    if (h == 0) return 1;
    int v0 = opaque_read(h, 0); // 5
    int v2 = opaque_read(h, 2); // 15
    opaque_free(h);

    bitbox_t bb = { 0, 0, 7 };
    int bs = sum_bitbox(&bb); // 5 + 4 + (7 + 1 + 2) = 19

    unsigned char mat[2][4] = { {1, 2, 3, 4}, {5, 6, 7, 8} };
    int ms = sum_rows(mat, 2); // 36

    return v0 + v2 + bs + ms; // 5 + 15 + 19 + 36 = 75
}
"#,
    );
    let manifest = json!({
        "language_profile": "c23/0.4",
        "target": "native",
        "stdlib": true,
        "include_dirs": ["src"],
        "files": ["src/main.c", "src/impl.c"]
    });
    p.write("project.json", &manifest.to_string());
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("manifest");
    let session = Session::new().with_jobs(2);
    let built = session.build(&input).expect("build multi-TU C project");
    let exec = common::native_oracle::run_compiled_program_native(&built.program, None, &[], true)
        .expect("exec");
    assert_eq!(
        exec.values,
        vec![common::native_oracle::ScalarVal::Int {
            width: common::native_oracle::IntWidth::I32,
            signed: true,
            bits: 75,
        }]
    );
}

// TEST-OSS-DIAG-BAG-NO-STARVATION: warnings must never starve or drop an error in DiagnosticBag
#[test]
fn test_oss_diagnostic_bag_errors_not_starved_by_warnings() {
    let mut bag = DiagnosticBag::new(DiagnosticLimits::clamped(8, 32));
    for i in 0..200 {
        let w = Diagnostic::warning_with_span(
            "W-UNUSED-LOCAL",
            "type_check",
            format!("unused var w{i}"),
            SourceSpan {
                file: "a.c".to_owned(),
                start: i,
                end: i + 1,
            },
            "remove it",
        );
        bag.push_boxed(w);
    }
    bag.push_boxed(Diagnostic::user_source_with_span(
        "E-LINK-UNRESOLVED",
        "link",
        "undefined symbol foo",
        SourceSpan {
            file: "main.c".to_owned(),
            start: 0,
            end: 3,
        },
        "define foo",
    ));
    assert!(bag.has_errors(), "error must not be dropped by warnings");
    let finalized = bag.finalize(&BTreeMap::new());
    assert!(finalized.has_errors());
    assert_eq!(finalized.error_count, 1);
    assert_eq!(finalized.diagnostics[0].code, "E-LINK-UNRESOLVED");
}

#[test]
fn test_v2_3a3_07_08_12_native_and_14_catalog_deny_warnings() {
    // 1. TEST-V2-3A3-07 & TEST-V2-3A3-08: compile inline asm C snippets to native .o via clang.
    let p_asm = TempProject::new();
    p_asm.write(
        "asm_io.c",
        r#"
void asm_lock_or(int *dst, int src) {
    __asm__ __volatile__("mov %1, %0 ; lock ; orl $0,(%%rsp)" : "=r"(*dst) : "r"(src) : "memory");
}
unsigned long asm_bsr_xor(unsigned long x) {
    unsigned long r;
    __asm__("bsr %1,%0 ; xor $63,%0" : "=r"(r) : "r"(x));
    return r;
}
void asm_variants(int *dst, int src) {
    __asm__ __volatile__("{mov %1, %0|nop}" : "=r"(*dst) : "r"(src));
}
void asm_literal_braces(int *dst, int src) {
    __asm__ __volatile__("/* %{foo%|bar%} */" : "=r"(*dst) : "r"(src));
}
void asm_basic_literal_dollar(void) {
    __asm__ __volatile__("mov $0, %eax");
}
void outb_wrap(unsigned char v, unsigned short port) {
    __asm__ __volatile__("outb %0,%1" : : "a"(v), "dN"(port));
}
unsigned char inb_wrap(unsigned short port) {
    unsigned char v;
    __asm__ __volatile__("inb %1,%0" : "=a"(v) : "dN"(port));
    return v;
}
void outsb_wrap(unsigned short port, const void *buf, unsigned long n) {
    __asm__ __volatile__("rep outsb" : "+S"(buf), "+c"(n) : "d"(port));
}
"#,
    );
    let asm_input = p_asm.manifest("c11-native/0.5", &["asm_io.c"]);
    let asm_built = Session::new().check(&asm_input);
    assert!(
        asm_built.ok,
        "asm_io.c check failed: {:#?}",
        asm_built.diagnostics
    );
    let asm_compile = Session::new().build(&asm_input).expect("build asm_io.c");
    let utiny_compiler::CompiledProgram::V3 {
        module: asm_mod, ..
    } = &asm_compile.program
    else {
        panic!("expected V3 SSA module");
    };
    let asm_ll =
        utiny_backend_llvm::emit_ssa_module(asm_mod, &utiny_backend_llvm::spi::EmitOpts::default())
            .expect("emit asm_io LLVM IR")
            .llvm_ir;
    let ll_path = p_asm.0.join("asm_io.ll");
    let obj_path = p_asm.0.join("asm_io.o");
    fs::write(&ll_path, &asm_ll).expect("write asm_io.ll");
    let status = std::process::Command::new("clang")
        .args([
            "-x",
            "ir",
            "-c",
            ll_path.to_str().unwrap(),
            "-o",
            obj_path.to_str().unwrap(),
        ])
        .status()
        .expect("run clang on asm_io.ll");
    assert!(status.success(), "clang failed on asm_io.ll:\n{asm_ll}");

    // 2. TEST-V2-3A3-12: compile & run global bitfield struct arrays + nested relocs.
    let (ret, _) = run_c_profile(
        "c11-native/0.5",
        r#"
extern int strcmp(const char *a, const char *b);
struct OptEntry {
    const char *name;
    const unsigned int flags : 6;
    const unsigned int arg_flags : 10;
    const unsigned short selector;
};
static const struct OptEntry uniform_opts[] = {
    { "metric", 1, 2, 10 },
    { "mtu",    3, 4, 20 },
};
static const struct OptEntry mixed_opts[] = {
    { "metric", 1, 2, 10 },
    { (const char *)0, 5, 6, 30 },
    { "pointopoint", 7, 8, 40 },
};
struct OuterNested {
    int tag;
    struct OptEntry single;
    struct OptEntry arr[2];
};
static const struct OuterNested outer_val = {
    99,
    { "nested", 9, 10, 50 },
    {
        { "first", 11, 12, 60 },
        { (const char *)0, 13, 14, 70 },
    },
};
int main(void) {
    if (strcmp(uniform_opts[0].name, "metric") != 0) return 1;
    if (uniform_opts[1].flags != 3 || uniform_opts[1].arg_flags != 4 || uniform_opts[1].selector != 20) return 2;
    if (strcmp(mixed_opts[0].name, "metric") != 0) return 3;
    if (mixed_opts[1].name != 0 || mixed_opts[1].flags != 5 || mixed_opts[1].arg_flags != 6 || mixed_opts[1].selector != 30) return 4;
    if (strcmp(mixed_opts[2].name, "pointopoint") != 0 || mixed_opts[2].flags != 7 || mixed_opts[2].selector != 40) return 5;
    if (outer_val.tag != 99) return 6;
    if (strcmp(outer_val.single.name, "nested") != 0 || outer_val.single.flags != 9 || outer_val.single.selector != 50) return 7;
    if (strcmp(outer_val.arr[0].name, "first") != 0 || outer_val.arr[0].arg_flags != 12) return 8;
    if (outer_val.arr[1].name != 0 || outer_val.arr[1].flags != 13 || outer_val.arr[1].selector != 70) return 9;
    return 42;
}
"#,
    );
    assert_eq!(ret, 42);

    // 3. TEST-V2-3A3-14: catalog registration + --deny-warnings promotes W-CHECK-MAYBE-UNINIT.
    let rule = Session::new()
        .explain("W-CHECK-MAYBE-UNINIT", None)
        .expect("W-CHECK-MAYBE-UNINIT must be registered in diagnostic catalog");
    assert_eq!(rule.code, "W-CHECK-MAYBE-UNINIT");

    let p_warn = TempProject::new();
    p_warn.write(
        "main.c",
        "int f(int c) { int x; if (c) x = 1; return x; }\nint main(void) { return f(1); }\n",
    );
    let warn_input = p_warn.manifest("c11-native/0.5", &["main.c"]);
    let ok_warn = Session::new().check(&warn_input);
    assert!(
        ok_warn.ok
            && ok_warn
                .diagnostics
                .iter()
                .any(|d| d.code == "W-CHECK-MAYBE-UNINIT" && d.severity == "warning"),
        "expected W-CHECK-MAYBE-UNINIT warning without --deny-warnings: {:#?}",
        ok_warn.diagnostics
    );
    let denied = Session::new()
        .with_deny_warnings(true)
        .build(&warn_input)
        .expect_err("--deny-warnings must block W-CHECK-MAYBE-UNINIT build");
    assert!(
        denied
            .diagnostics
            .iter()
            .any(|d| d.code == "W-CHECK-MAYBE-UNINIT"),
        "expected W-CHECK-MAYBE-UNINIT under --deny-warnings: {:#?}",
        denied.diagnostics
    );
}

#[test]
fn test_v2_3a3_16_native_dead_branch_pruning_and_goto_label() {
    let (ret, _) = run_c_profile(
        "c11-native/0.5",
        r#"
extern int BUG_undefined(void);
extern int BUG_dead_then(void);
extern int BUG_dead_else(void);
extern int BUG_dead_while(void);
extern int BUG_dead_for(void);
extern int BUG_wrong_size(void);
extern int BUG_a(void);
extern int BUG_elvis(void);
extern int BUG_and_rhs(void);
extern int BUG_or_rhs(void);

static int g_hits = 0;
static int side_effect(void) { g_hits++; return 1; }
static int ok(void) { return 5; }

static int test_if_ret(void) {
    if (sizeof(unsigned) == 4) return 1;
    return BUG_undefined();
}

static int test_goto_if0(int take) {
    if (take) goto target;
    if (0) {
target:
        return 99;
    }
    return 1;
}

static int test_goto_after_ret(int take) {
    if (take) goto target;
    return 1;
target:
    return 99;
}

int main(void) {
    if (test_if_ret() != 1) return 10;
    int r = 0;
    if (0) { r = BUG_dead_then(); } else { r = ok(); }
    if (r != 5) return 11;
    if (1) { r = ok(); } else { r = BUG_dead_else(); }
    if (r != 5) return 12;
    while (0) { BUG_dead_while(); }
    int i;
    for (i = 0; 0; i++) { BUG_dead_for(); }
    if (i != 0) return 13;
    if ((sizeof(int) == 4 ? 42 : BUG_wrong_size()) != 42) return 14;
    if ((0 ? BUG_a() : 7) != 7) return 15;
    if ((1 ?: BUG_elvis()) != 1) return 16;
    if ((0 && BUG_and_rhs()) != 0) return 17;
    if ((1 || BUG_or_rhs()) != 1) return 18;
    if ((side_effect() && 0) != 0) return 19;
    if (g_hits != 1) return 20;
    if (test_goto_if0(0) != 1 || test_goto_if0(1) != 99) return 21;
    if (test_goto_after_ret(0) != 1 || test_goto_after_ret(1) != 99) return 22;
    return 0;
}
"#,
    );
    assert_eq!(ret, 0);
}

#[test]
fn test_v2_3a3_18_native_local_register_asm_bindings() {
    let (ret, _) = run_c_profile(
        "c11-native/0.5",
        r#"
static long probe_regs(long n, long a1, long a2, long a3, long a4, long a5, long a6) {
    long ret;
    register long r10 __asm__("r10") = a4;
    register long r8 __asm__("%r8") = a5;
    register long r9 __asm__("r9") = a6;
    __asm__ __volatile__(
        "addq %%r10, %%rax\n\t"
        "addq %%r8, %%rax\n\t"
        "addq %%r9, %%rax\n\t"
        "imulq $10, %%r10, %%r10\n\t"
        "addq %%r10, %%rax"
        : "=a"(ret)
        : "a"(n), "D"(a1), "S"(a2), "d"(a3), "r"(r10), "r"(r8), "r"(r9)
        : "cc"
    );
    return ret;
}

static long probe_out_rw(long v) {
    register long r10 __asm__("r10") = 0;
    register long r8 __asm__("r8") = v;
    __asm__ __volatile__(
        "movq $77, %%r10\n\t"
        "addq $11, %%r8"
        : "=r"(r10), "+r"(r8)
        :
        : "cc"
    );
    return r10 * 100 + r8;
}

int main(void) {
    long s = probe_regs(1, 2, 3, 4, 100, 200, 300);
    if (s != 1 + 100 + 200 + 300 + 1000) return 1;
    long o = probe_out_rw(5);
    if (o != 7716) return 2;
    return 0;
}
"#,
    );
    assert_eq!(ret, 0);
}

#[test]
fn test_v2_3a3_19_native_sysv_va_list_pointer_decay() {
    let (ret, _) = run_c_profile(
        "c11-native/0.5",
        r#"
#include <stdarg.h>
#include <stddef.h>
extern int vsnprintf(char *buf, size_t n, const char *fmt, va_list ap);
extern int strcmp(const char *a, const char *b);

static int vsum(int n, va_list ap) {
    int total = 0;
    for (int i = 0; i < n; i++) {
        total += va_arg(ap, int);
    }
    return total;
}

static int take_ptr(va_list *ap) {
    return va_arg(*ap, int);
}

static int call_vsum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int r = vsum(n, ap);
    va_end(ap);
    return r;
}

static int call_take_ptr(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int a = take_ptr(&ap);
    int b = take_ptr(&ap);
    va_end(ap);
    return a * 10 + b + n;
}

static int fmt_local(char *buf, size_t n, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    int r = vsnprintf(buf, n, fmt, ap);
    va_end(ap);
    return r;
}

static int fmt_forward_and_copy(char *buf1, char *buf2, size_t n, const char *fmt, va_list ap) {
    va_list ap2;
    va_copy(ap2, ap);
    int r1 = vsnprintf(buf1, n, fmt, ap);
    int r2 = vsnprintf(buf2, n, fmt, ap2);
    va_end(ap2);
    return (r1 == r2) ? r1 : -1;
}

static int call_forward(char *buf1, char *buf2, size_t n, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    int r = fmt_forward_and_copy(buf1, buf2, n, fmt, ap);
    va_end(ap);
    return r;
}

int main(void) {
    if (call_vsum(4, 10, 20, 30, 40) != 100) return 1;
    if (call_take_ptr(5, 3, 7) != 42) return 2;
    char b1[64], b2[64], b3[64];
    if (fmt_local(b1, sizeof(b1), "%d:%s:%u", -7, "ok", 99u) < 0) return 3;
    if (strcmp(b1, "-7:ok:99") != 0) return 4;
    if (call_forward(b2, b3, sizeof(b2), "%s=%d", "ans", 42) < 0) return 5;
    if (strcmp(b2, "ans=42") != 0 || strcmp(b3, "ans=42") != 0) return 6;
    return 0;
}
"#,
    );
    assert_eq!(ret, 0);
}

#[test]
fn test_v2_3a3_21_native_f80_literals_casts_variadics() {
    let (ret, _) = run_c_profile(
        "c11-native/0.5",
        r#"
#include <stdarg.h>
#include <stdint.h>

union ldshape {
    long double f;
    struct { uint64_t m; uint16_t se; } i;
};

static const union ldshape g_pi = { 3.14159265358979323846L };
static const long double g_sub = 0x1p-16400L;
static const long double g_dmax = 1.18973149535723176502e+4932L;
static const long double g_neg = -0x1p120L;

static int check_va_ld(int n, ...) {
    va_list ap;
    va_start(ap, n);
    double d1 = va_arg(ap, double);
    long double ld = va_arg(ap, long double);
    double d2 = va_arg(ap, double);
    va_end(ap);
    union ldshape u = { ld };
    if (d1 != 1.25 || d2 != 2.75) return 10;
    if (u.i.se != 0x4000 || u.i.m != 0xc90fdaa22168c235ULL) return 11;
    return n;
}

int main(void) {
    if (sizeof(long double) != 16) return 1;
    if (g_pi.i.se != 0x4000 || g_pi.i.m != 0xc90fdaa22168c235ULL) return 2;
    union ldshape us = { g_sub };
    if (us.i.se != 0x0000 || us.i.m != 0x0000200000000000ULL) return 3;
    union ldshape um = { g_dmax };
    if (um.i.se != 0x7ffe || um.i.m != 0xffffffffffffffffULL) return 4;
    union ldshape un = { g_neg };
    if (un.i.se != 0xc077 || un.i.m != 0x8000000000000000ULL) return 5;
    uint64_t big = 0x123456789abcdef1ULL;
    long double lbig = (long double)big;
    if ((uint64_t)lbig != big) return 6;
    if (check_va_ld(7, 1.25, 3.14159265358979323846L, 2.75) != 7) return 7;
    long double a = 0x1p-16382L;
    union ldshape ua = { a };
    if (ua.i.se != 0x0001 || ua.i.m != 0x8000000000000000ULL) return 8;
    return 0;
}
"#,
    );
    assert_eq!(ret, 0);
}

#[test]
fn test_v2_3a3_22_native_x87_asm_and_frexpl() {
    let (ret, _) = run_c_profile(
        "c11-native/0.5",
        r#"
#include <stdint.h>

union ldshape {
    long double f;
    struct { uint64_t m; uint16_t se; } i;
};

static long double my_fabsl(long double x) {
    __asm__ ("fabs" : "+t"(x));
    return x;
}

static long double my_sqrtl(long double x) {
    __asm__ ("fsqrt" : "+t"(x));
    return x;
}

static long double my_rintl(long double x) {
    __asm__ ("frndint" : "+t"(x));
    return x;
}

static long my_lrintl(long double x) {
    long r;
    __asm__ ("fistpll %0" : "=m"(r) : "t"(x) : "st");
    return r;
}

static long long my_llrintl(long double x) {
    long long r;
    __asm__ ("fistpll %0" : "=m"(r) : "t"(x) : "st");
    return r;
}

static long double my_frexpl(long double x, int *e) {
    union ldshape u = { x };
    int ee = u.i.se & 0x7fff;
    if (!ee) {
        if (x) {
            x = my_frexpl(x * 0x1p120L, e);
            *e -= 120;
        } else {
            *e = 0;
        }
        return x;
    } else if (ee == 0x7fff) {
        return x;
    }
    *e = ee - 0x3ffe;
    u.i.se &= 0x8000;
    u.i.se |= 0x3ffe;
    return u.f;
}

int main(void) {
    if (my_fabsl(-3.5L) != 3.5L) return 1;
    if (my_sqrtl(9.0L) != 3.0L) return 2;
    if (my_rintl(2.75L) != 3.0L) return 3;
    if (my_lrintl(42.0L) != 42L) return 4;
    if (my_llrintl(-1234567890123LL) != -1234567890123LL) return 5;
    int e = 999;
    long double m = my_frexpl(3.14159265358979323846L, &e);
    if (e != 2) return 6;
    if (m < 0.78L || m > 0.79L) return 7;
    long double sub = 0x1p-16400L;
    long double sm = my_frexpl(sub, &e);
    if (sm != 0.5L || e != -16399) return 8;
    long double zm = my_frexpl(0.0L, &e);
    if (zm != 0.0L || e != 0) return 9;
    return 0;
}
"#,
    );
    assert_eq!(ret, 0);
}

#[test]
fn test_v2_3a3_23_25_29_native_runtime() {
    let (ret, _) = run_c_profile(
        "c11-native/0.5",
        r#"
#include <stdarg.h>
#include <stdint.h>

struct s_ld { long double x; };
struct s_d1 { double a; };
struct s_d2 { double a, b; };
struct s_id { int a; double b; };
struct s_di { double a; int b; };

static int va_check(int n, ...) {
    va_list ap;
    va_start(ap, n);
    struct s_ld sld = va_arg(ap, struct s_ld);
    if (sld.x != (1.0L + 1.0e-18L)) return 1;
    struct s_d1 sd1 = va_arg(ap, struct s_d1);
    if (sd1.a != 3.5) return 2;
    struct s_d2 sd2 = va_arg(ap, struct s_d2);
    if (sd2.a != 1.25 || sd2.b != 2.75) return 3;
    struct s_id sid = va_arg(ap, struct s_id);
    if (sid.a != 42 || sid.b != 6.5) return 4;
    struct s_di sdi = va_arg(ap, struct s_di);
    if (sdi.a != 9.25 || sdi.b != 77) return 5;
    va_end(ap);
    return n - 5;
}

static int va_i128_check(long a0, long a1, long a2, long a3, long a4, long a5, long a6, ...) {
    (void)a0; (void)a1; (void)a2; (void)a3; (void)a4; (void)a5; (void)a6;
    va_list ap;
    va_start(ap, a6);
    unsigned __int128 v = va_arg(ap, unsigned __int128);
    long tail = va_arg(ap, long);
    va_end(ap);
    unsigned __int128 exp = ((unsigned __int128)0x0123456789abcdefULL << 64) | 0xfedcba9876543210ULL;
    if (v != exp) return 10;
    if (tail != 54321L) return 11;
    return 0;
}

static long double g_a = 1.0L + 1.0e-18L;
static long double g_b = (long double)(double)0.1L;
static long double g_c = -1u;
union ld_raw { long double x; unsigned char raw[16]; };
static union ld_raw g_ldu = { .raw = { 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16 }, .x = 1.0L + 1.0e-18L };

static int g_target = 777;
union U { void *p; struct { unsigned a : 8; } b; };
static union U g_u = { .p = &g_target, .b = { .a = 0x55 } };
union N { struct { int x; int y; } a; int arr[4]; };
static union N g_n1 = { .a.y = 42 };
static union N g_n2 = { .arr[2] = 99 };
union SmallBig { char c[2]; long long big; };
static union SmallBig g_sb[2] = { { .c = { 1, 2 } }, { .big = 0x0102030405060708LL } };

int main(void) {
    // TEST-V2-3A3-23
    struct s_ld sld = { 1.0L + 1.0e-18L };
    struct s_d1 sd1 = { 3.5 };
    struct s_d2 sd2 = { 1.25, 2.75 };
    struct s_id sid = { 42, 6.5 };
    struct s_di sdi = { 9.25, 77 };
    int rc = va_check(5, sld, sd1, sd2, sid, sdi);
    if (rc != 0) return rc;
    unsigned __int128 exp = ((unsigned __int128)0x0123456789abcdefULL << 64) | 0xfedcba9876543210ULL;
    rc = va_i128_check(1, 2, 3, 4, 5, 6, 7, exp, 54321L);
    if (rc != 0) return rc;

    // TEST-V2-3A3-25
    if (1.0L + 1.0e-18L == 1.0L) return 20;
    if (!(1e-400L)) return 21;
    if (1e400L == 1e500L) return 22;
    if (g_a == 1.0L) return 23;
    if (g_b != (long double)(double)0.1L) return 24;
    if (g_c != 4294967295.0L) return 25;
    if (g_ldu.x != (1.0L + 1.0e-18L)) return 26;
    for (int i = 10; i < 16; i++) {
        if (g_ldu.raw[i] != 0) return 27;
    }

    // TEST-V2-3A3-29
    if (g_u.b.a != 0x55) return 30;
    if (g_n1.a.y != 42) return 31;
    if (g_n2.arr[2] != 99) return 32;
    if (g_sb[0].c[0] != 1 || g_sb[0].c[1] != 2) return 33;
    if (g_sb[1].big != 0x0102030405060708LL) return 34;
    return 0;
}
"#,
    );
    assert_eq!(ret, 0);
}

#[test]
fn test_v2_3a3_31_32_native_runtime() {
    let (ret, _) = run_c_profile(
        "c11-native/0.5",
        r#"
#include <stdint.h>
#include <stdbool.h>

static long double t_far_hex = 1.0L - 0x1.0000000000000002p-100L;
static long double t_far_dec = 1.0L - 1e-40L;
static long double t_just_below = 1.0L - 0x1.0000000000000002p-65L;
static long double t_exact_tie = 1.0L - 0x1p-65L;

static double d = 1.5L;
static float f = 2.5L;
static double d2 = (double)1.5L;
static double d3 = (double)1.5L + 0.5;
static _Bool b = 1.5L;
static _Bool bs = 1e-400L;
static _Bool bz = 0.0L;
static int n = (int)3.0L;
static int n2 = -3.9L;
static unsigned long long u = (unsigned long long)18446744073709551615.0L;
struct S { double d; float f; int i; _Bool b; };
static struct S s = { 1.5L, (float)2.5L, (int)3.0L, 1e-400L };
struct SP { double d; float f; int i; _Bool b; unsigned bf : 3; };
static struct SP sp = { 1.5L, 2.5L, -3.9L, 1e-400L, 5.9L };

int main(void) {
    if (t_far_hex != 1.0L) return 1;
    if (t_far_dec != 1.0L) return 2;
    if (t_just_below != (1.0L - 0x1p-64L)) return 3;
    if (t_exact_tie != 1.0L) return 4;
    if (d != 1.5) return 10;
    if (f != 2.5f) return 11;
    if (d2 != 1.5) return 12;
    if (d3 != 2.0) return 13;
    if (b != 1 || bs != 1 || bz != 0) return 14;
    if (n != 3 || n2 != -3) return 15;
    if (u != 18446744073709551615ULL) return 16;
    if (s.d != 1.5 || s.f != 2.5f || s.i != 3 || s.b != 1) return 17;
    if (sp.d != 1.5 || sp.f != 2.5f || sp.i != -3 || sp.b != 1 || sp.bf != 5) return 18;
    if (1.0L + 1.0e-18L == 1.0L) return 20;
    if (1e400L == 1e500L) return 21;
    return 0;
}
"#,
    );
    assert_eq!(ret, 0);
}

#[test]
fn test_v2_3a4_02_gnu_local_label_native_exec() {
    let (ret, _) = run_c_profile(
        "c11/0.3",
        r#"
#define PICK(x) ({ \
    __label__ __out; \
    int __r = 0; \
    if ((x) > 0) { __r = (x) + 10; goto __out; } \
    __r = 2; \
__out: \
    __r; \
})

int nested(int x) {
    return ({
        __label__ done;
        int acc = PICK(x);
        if (acc > 10) goto done;
        acc += ({
            __label__ done;
            int inner = 100;
            if (x == 0) { inner = 7; goto done; }
            inner = 9;
        done:
            inner;
        });
    done:
        acc;
    });
}

int main(void) {
    int a = PICK(5);
    int b = PICK(0);
    int c = nested(0);
    int d = nested(3);
    if (a != 15) return 1;
    if (b != 2) return 2;
    if (c != 9) return 3;
    if (d != 13) return 4;
    return 0;
}
"#,
    );
    assert_eq!(ret, 0);
}

#[test]
fn test_v2_3a4_03_inline_asm_cc_flag_outputs_native_exec() {
    let (ret, _) = run_c_profile(
        "c11/0.3",
        r#"
static int sub_neg_flag(int a, int b) {
    unsigned char neg = 0;
    __asm__ __volatile__("subl %2, %1" : "=@ccs"(neg), "+r"(a) : "r"(b) : "cc");
    return (int)neg;
}
static int sub_eq_flag(int a, int b) {
    unsigned char eq = 0;
    __asm__ __volatile__("subl %2, %1" : "=@cce"(eq), "+r"(a) : "r"(b) : "cc");
    return (int)eq;
}
int main(void) {
    if (sub_neg_flag(3, 5) != 1) return 1;
    if (sub_neg_flag(5, 3) != 0) return 2;
    if (sub_neg_flag(5, 5) != 0) return 3;
    if (sub_eq_flag(5, 5) != 1) return 4;
    if (sub_eq_flag(5, 3) != 0) return 5;
    if (sub_eq_flag(3, 5) != 0) return 6;
    return 0;
}
"#,
    );
    assert_eq!(ret, 0);
}
