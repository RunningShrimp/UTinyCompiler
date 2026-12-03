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
            "target": "utiny-vm64-v2",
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
            .any(|d| d.code == "E-C11-STATIC-ASSERT"),
        "expected E-C11-STATIC-ASSERT, got {:?}",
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
        resp.diagnostics
            .iter()
            .any(|d| d.code == "E-C11-GENERIC-NO-MATCH"),
        "expected E-C11-GENERIC-NO-MATCH, got {:?}",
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
        "E-C11-STATIC-ASSERT",
        "E-C11-GENERIC-NO-MATCH",
        "E-C23-CONSTEXPR",
        "E-C23-BITINT",
        "W-C23-NODISCARD",
        "W-C23-DEPRECATED",
        "E-TYPE-GENERIC-METHOD-IFACE",
        "E-TYPE-STRUCT-LIT-KEY",
        "E-VM-PANIC",
    ] {
        let rule = base_session
            .explain(code, None)
            .unwrap_or_else(|| panic!("missing --explain rule for {code}"));
        assert_eq!(rule.code, code);
        assert!(!rule.summary.is_empty());
    }

    // --deny-warnings upgrades W-C23-NODISCARD to error and blocks .utir build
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

    // Multi-module c23/0.4 --jobs 1 == --jobs 4 byte-identical artifact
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
        "target": "utiny-vm64-v2",
        "stdlib": true,
        "modules": [
            { "id": "helper", "files": ["helper.c"] },
            { "id": "main", "files": ["main.c"], "deps": ["helper"] }
        ]
    });
    p2.write("project.json", &manifest.to_string());
    let input2 =
        ProjectInput::from_manifest_file(p2.0.join("project.json")).expect("load manifest");
    let out1 = p2.0.join("out1.utir");
    let out4 = p2.0.join("out4.utir");
    let s1 = Session::new().with_jobs(1);
    let s4 = Session::new().with_jobs(4);
    let id1 = s1
        .build_project_artifact(&input2, &out1)
        .expect("jobs 1 build");
    let id4 = s4
        .build_project_artifact(&input2, &out4)
        .expect("jobs 4 build");
    assert_eq!(id1.identity.artifact_digest, id4.identity.artifact_digest);
    assert_eq!(fs::read(&out1).unwrap(), fs::read(&out4).unwrap());
    let b1 = s1.build(&input2).expect("build");
    let out = b1
        .program
        .execute_entry(utiny_compiler::ir::v2::vm::RunLimitsV2::default())
        .expect("exec");
    if let utiny_compiler::RunOutput::V2(exec) = out {
        assert_eq!(
            exec.values,
            vec![utiny_compiler::ir::v2::vm::VmValue::Int {
                width: utiny_compiler::ir::v2::types::IntWidth::I32,
                signed: true,
                bits: 5,
            }]
        );
    } else {
        panic!("expected v2 run output");
    }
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
        "target": "utiny-vm64-v2",
        "stdlib": true,
        "include_dirs": ["src"],
        "files": ["src/main.c", "src/impl.c"]
    });
    p.write("project.json", &manifest.to_string());
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("manifest");
    let session = Session::new().with_jobs(2);
    let built = session.build(&input).expect("build multi-TU C project");
    let out = built
        .program
        .execute_entry(utiny_compiler::ir::v2::vm::RunLimitsV2::default())
        .expect("exec");
    if let utiny_compiler::RunOutput::V2(exec) = out {
        assert_eq!(
            exec.values,
            vec![utiny_compiler::ir::v2::vm::VmValue::Int {
                width: utiny_compiler::ir::v2::types::IntWidth::I32,
                signed: true,
                bits: 75,
            }]
        );
    } else {
        panic!("expected v2 output");
    }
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
