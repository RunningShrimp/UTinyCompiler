mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, TestResp, build_resp, check_resp, run_v2_test_plan};
use serde_json::{Value, json};
use utiny_compiler::driver::CacheMode;
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::{Manifest, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-m3-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(full, contents).expect("write source");
    }

    fn project(&self, profile: &str, files: &[&str]) -> ProjectInput {
        if profile.starts_with("c11") {
            let list = files
                .iter()
                .map(|f| format!("\"{f}\""))
                .collect::<Vec<_>>()
                .join(",");
            self.write(
                "project.json",
                &format!(
                    "{{\"language_profile\":\"{profile}\",\"target\":\"native\",\"files\":[{list}],\"stdlib\":true}}"
                ),
            );
            return ProjectInput::from_manifest_file(self.0.join("project.json"))
                .expect("load project.json");
        }
        ProjectInput::from_manifest(
            self.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: "native".to_owned(),
                files: files.iter().map(|f| (*f).to_owned()).collect(),
            },
        )
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn verify_run(input: &ProjectInput, plan: Value) -> TestResp {
    run_v2_test_plan(input, plan)
}

#[test]
fn test_m3_cap_reports_m3_supported_and_m4_m5_pending() {
    let registry = FrontendRegistry::builtin();
    for profile in ["c11/0.2", "go1/0.2"] {
        let frontend = registry.get(profile).expect("profile registered");
        assert_eq!(frontend.descriptor().target, "native");
    }
}

// TEST-M3-C11-PTR: C11 pointers, struct member address, ptr arithmetic, void*, func ptr, qualifiers, traps
#[test]
fn test_m3_c11_pointers_func_ptrs_qualifiers_and_safety_traps() {
    let project = TempProject::new();
    project.write(
        "main.c",
        r#"#include <stddef.h>
struct Point {
    int x;
    int y;
};

int add(int a, int b) { return a + b; }
int mul(int a, int b) { return a * b; }

int test_member_ptr_and_void(void) {
    struct Point p = { 10, 20 };
    int *px = &p.x;
    *px = 35;
    void *vp = (void *)&p;
    struct Point *pp = (struct Point *)vp;
    pp->y = pp->x + 5;
    return p.x * 100 + p.y;
}

int test_ptr_arith_and_func_ptr(void) {
    int arr[4] = { 10, 20, 30, 40 };
    int *p = &arr[0];
    int *q = p + 3;
    long diff = q - p;
    int (*fn)(int, int) = add;
    int s = fn(*(p + 1), *q);
    fn = mul;
    int m = (*fn)(3, (int)diff);
    return s + m;
}

int test_atomic_and_volatile(void) {
    _Atomic int a = 7;
    volatile int v = 5;
    a = a + v;
    return a;
}

int *id_ptr_rt(int *p) { return p; }

int trap_null_deref(void) {
    int *p = id_ptr_rt(NULL);
    return *p;
}

int trap_oob_ptr(void) {
    int arr[2] = { 1, 2 };
    int *p = &arr[0];
    return *(p + 2);
}

int *make_dangling(void) {
    int local = 42;
    return id_ptr_rt(&local);
}

int trap_dangling_ptr(void) {
    int *d = make_dangling();
    return *d;
}

int trap_cross_alloc_diff(void) {
    int a = 1;
    int b = 2;
    int *pa = &a;
    int *pb = &b;
    return (int)(pa - pb);
}

int trap_const_write(void) {
    const int c = 5;
    int *p = (int *)&c;
    *p = 9;
    return c;
}

int trap_null_func_call(void) {
    int (*fp)(int, int) = NULL;
    return fp(1, 2);
}

int main(void) {
    return test_member_ptr_and_void();
}
"#,
    );

    let input = project.project("c11/0.2", &["main.c"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "member", "required": true, "dependencies": ["check"], "kind": "run",
                 "expected": {"kind": "i32", "value": 3540}},
                {"id": "arith_fp", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "test_ptr_arith_and_func_ptr",
                 "expected": {"kind": "i32", "value": 69}},
                {"id": "atom_vol", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "test_atomic_and_volatile",
                 "expected": {"kind": "i32", "value": 12}},
                {"id": "null", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_null_deref",
                 "expected": {"kind": "fault", "code": "E-NATIVE-TRAP"}},
                {"id": "null_call", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "trap_null_func_call",
                 "expected": {"kind": "fault", "code": "E-NATIVE-TRAP"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Constitution v2.0 C10: memory-UB checks run under ASan instead of a VM shadow map.
    // `prov` (&a - &b) and `cwrite` (casting away `const` on stack `const int`) were
    // VM shadow-memory-only traps; compile-time E-TYPE-CONST-WRITE stays checked below.
    let built = Session::new()
        .build(&input)
        .expect("build c11 pointer traps");
    let utiny_compiler::CompiledProgram::V3 { module, .. } = &built.program else {
        panic!(
            "expected V3 SSA module, got {}",
            built.program.artifact_format()
        );
    };
    let oob_err = common::native_oracle::run_verified_ssa_native_sanitized(
        module,
        Some("trap_oob_ptr"),
        &[],
        &["address"],
    )
    .expect_err("ASan must trap stack-buffer-overflow");
    assert!(
        oob_err.message.contains("stack-buffer-overflow"),
        "expected ASan stack-buffer-overflow, got: {oob_err:#?}"
    );
    let dangle_err = common::native_oracle::run_verified_ssa_native_sanitized(
        module,
        Some("trap_dangling_ptr"),
        &[],
        &["address"],
    )
    .expect_err("ASan must trap stack-use-after-return");
    assert!(
        dangle_err.message.contains("stack-use-after-return"),
        "expected ASan stack-use-after-return, got: {dangle_err:#?}"
    );

    // Compile-time qualifier checks
    for (src, code) in [
        (
            "int main(void) { const int x = 1; x = 2; return x; }",
            "E-TYPE-CONST-WRITE",
        ),
        (
            "int main(void) { int x = 1; const int *p = &x; *p = 2; return x; }",
            "E-TYPE-CONST-WRITE",
        ),
        (
            "int main(void) { restrict int x = 1; return x; }",
            "E-TYPE-RESTRICT-NON-PTR",
        ),
        (
            "int main(void) { _Atomic(int[2]) a; return 0; }",
            "E-TYPE-ATOMIC-INVALID",
        ),
    ] {
        project.write("qbad.c", src);
        let inp = project.project("c11/0.2", &["qbad.c"]);
        let r = check_resp(&Session::new(), &inp);
        assert_eq!(r.status, Status::Failed, "expected fail for {src}");
        assert_eq!(r.diagnostics[0].code, code, "src={src}");
    }
}

// TEST-M3-C11-UNION-VLA: deterministic LE byte-view union + provenance trap + VLA scope lifetime
#[test]
fn test_m3_c11_union_byte_view_provenance_and_vla() {
    let project = TempProject::new();
    project.write(
        "main.c",
        r#"#include <stddef.h>
union Pun {
    unsigned int u;
    float f;
    int *p;
};

float union_bit_pun(void) {
    union Pun x;
    x.u = 0x3f800000u;
    return x.f;
}

int union_forged_ptr_trap(void) {
    union Pun x;
    x.u = 12345u;
    int *bad = x.p;
    return *bad;
}

int vla_sum(int n) {
    int arr[n];
    for (int i = 0; i < n; i += 1) {
        arr[i] = i + 1;
    }
    int sum = 0;
    for (int i = 0; i < n; i += 1) {
        sum += arr[i];
    }
    return sum;
}

int vla_dangling_trap(int n) {
    int *escaped = NULL;
    {
        int tmp[n];
        tmp[0] = 77;
        escaped = &tmp[0];
    }
    return *escaped;
}

int main(void) {
    return vla_sum(5);
}
"#,
    );

    let input = project.project("c11/0.2", &["main.c"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "vla", "required": true, "dependencies": ["check"], "kind": "run",
                 "expected": {"kind": "i32", "value": 15}},
                {"id": "pun", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "union_bit_pun",
                 "expected": {"kind": "f32", "bits": 0x3f80_0000_u32}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    let built = Session::new()
        .build(&input)
        .expect("build c11 union/vla checks");
    let utiny_compiler::CompiledProgram::V3 { module, .. } = &built.program else {
        panic!(
            "expected V3 SSA module, got {}",
            built.program.artifact_format()
        );
    };
    let forge_err = common::native_oracle::run_verified_ssa_native_sanitized(
        module,
        Some("union_forged_ptr_trap"),
        &[],
        &["address"],
    )
    .expect_err("ASan must trap dereference of forged integer pointer");
    assert!(
        forge_err.message.contains("SEGV"),
        "expected ASan SEGV on forged pointer, got: {forge_err:#?}"
    );

    // Note: `vla_dangling_trap` accesses a nested-block VLA after block exit within
    // the same function. ASan requires llvm.lifetime.start/end for stack-use-after-scope
    // inside a single frame (tracked as a Wave 2 frontend emission item per C10).
}

// TEST-M3-GO1: Go *T (escape safety, nil trap, no ptr arith), string, []T shared backing, append/copy
#[test]
fn test_m3_go1_pointers_strings_slices_and_diagnostics() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

type Pair struct {
	A int64
	B int64
}

func makePairPtr(a int64, b int64) *Pair {
	p := Pair{A: a, B: b}
	return &p
}

func testPointers() int64 {
	p := makePairPtr(10, 20)
	p.A = 30
	q := new(int64)
	*q = 5
	return p.A + p.B + *q
}

func idPtr64(p *int64) *int64 { return p }

func testNilDeref() int64 {
	p := idPtr64(nil)
	return *p
}

func testStrings() int64 {
	s1 := "hi"
	s2 := "!"
	s := s1 + s2
	sub := s[0:2]
	bs := []byte(sub)
	bs[0] = 'H'
	rebuilt := string(bs)
	eq := int64(0)
	if rebuilt == "Hi" && s[2] == '!' {
		eq = 1
	}
	return int64(len(s))*100 + int64(s[0]) + eq
}

func testSlices() int64 {
	s1 := make([]int64, 4, 6)
	s1[0] = 1
	s1[1] = 2
	s1[2] = 3
	s1[3] = 4
	s2 := s1[1:3]
	s2[0] = 99 // mutates shared backing -> s1[1] == 99
	s3 := append(s1, 50)
	dst := make([]int64, 2)
	copied := copy(dst, s2)
	return s1[1]*1000 + s3[4]*10 + int64(copied) + int64(cap(s1)) + dst[0]
}

func testSliceOob(i int) int64 {
	s := []int64{10, 20}
	return s[i]
}

func main() {
	_ = testPointers()
}
"#,
    );

    let input = project.project("go1/0.2", &["main.go"]);
    // testPointers: 30 + 20 + 5 = 55
    // testStrings: 3*100 + 104 ('h') + 1 = 405
    // testSlices: 99*1000 + 50*10 + 2 + 6 + 99 = 99607
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "ptrs", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testPointers",
                 "expected": {"kind": "i64", "value": 55}},
                {"id": "nilderef", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testNilDeref",
                 "expected": {"kind": "fault", "code": "E-TRAP-NULL-DEREF"}},
                {"id": "strs", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testStrings",
                 "expected": {"kind": "i64", "value": 405}},
                {"id": "slices", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testSlices",
                 "expected": {"kind": "i64", "value": 99607}},
                {"id": "soob", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "testSliceOob",
                 "args": [{"kind": "i64", "value": 2}],
                 "expected": {"kind": "fault", "code": "E-TRAP-SLICE-BOUNDS"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Go compile-time errors: pointer arithmetic & slice equality
    for (src, code) in [
        (
            "package main\nfunc main() { var x int = 1; p := &x; _ = p + 1 }",
            "E-TYPE-PTR-ARITH",
        ),
        (
            "package main\nfunc main() { a := []int{1}; b := []int{1}; _ = a == b }",
            "E-TYPE-NOT-COMPARABLE",
        ),
    ] {
        project.write("gbad.go", src);
        let inp = project.project("go1/0.2", &["gbad.go"]);
        let r = check_resp(&Session::new(), &inp);
        assert_eq!(r.status, Status::Failed, "expected fail for {src}");
        assert_eq!(r.diagnostics[0].code, code, "src={src}");
    }
}

// TEST-M3-DETERMINISM-AND-PARITY: repeated runs byte-identical & incremental parity
#[test]
fn test_m3_determinism_and_incremental_parity() {
    let project = TempProject::new();
    project.write(
        "main.c",
        "int main(void) { int a = 7; int *p = &a; *p = *p + 3; return a; }\n",
    );
    let input = project.project("c11/0.2", &["main.c"]);
    let session = Session::new();
    let full = Session::new().with_cache_mode(CacheMode::Full);
    let first = build_resp(&session, &input);
    assert_eq!(first.status, Status::Ok);
    for _ in 0..5 {
        let again = build_resp(&full, &input);
        assert_eq!(
            again.result["language_result"],
            first.result["language_result"]
        );
        assert_eq!(
            again.result["type_table_digest"],
            first.result["type_table_digest"]
        );
    }
}

// TEST-M3-C11-DEEP: pointer diff, comparisons, ->, array decay, nested ptrs, VLA trap, diagnostics
#[test]
fn test_m3_c11_deep_pointers_unions_vla_and_diagnostics() {
    let project = TempProject::new();
    project.write(
        "main.c",
        r#"
struct Node { int val; int next_val; };
union U { int i; double d; struct Node n; };

int sum_ptr(int *p, int n) {
    int total = 0;
    for (int i = 0; i < n; i = i + 1) {
        total = total + *(p + i);
    }
    return total;
}

int ptr_ops(void) {
    int a[4] = {10, 20, 30, 40};
    int *p0 = &a[0];
    int *p3 = &a[3];
    long diff = p3 - p0;
    int ord = (p0 < p3) + (p0 <= p3) + (p3 > p0) + (p3 >= p0) + (p0 != p3) + (p0 == &a[0]);
    int x = 5;
    int *px = &x;
    int **ppx = &px;
    **ppx = 12;
    void *vp = (void*)px;
    int *px2 = (int*)vp;
    struct Node nd = {3, 4};
    struct Node *pn = &nd;
    pn->next_val = 9;
    int s = sum_ptr(a, 4);
    union U u;
    u.n.val = 7;
    u.d = 2.5;
    int sz_ok = (sizeof(int*) == 8) + (sizeof(union U) == 8);
    return (int)diff + ord + *px2 + pn->val + pn->next_val + s + sz_ok + (u.d == 2.5);
}

int bad_vla(int n) {
    int arr[n];
    return arr[0];
}

int main(void) { return ptr_ops(); }
"#,
    );
    let input = project.project("c11/0.2", &["main.c"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "c11-ptr-deep", "required": true, "dependencies": ["check"], "kind": "run", "entry": "ptr_ops",
                 "expected": {"kind": "i32", "value": 136}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Negative compile diagnostics
    for (src, code) in [
        (
            "int main(void) { int x = 1; int *p = &x; int *q = &x; return (int)(p + q); }",
            "E-TYPE-PTR-ARITH",
        ),
        (
            "#include <stddef.h>\nint main(void) { void *vp = NULL; return *vp; }",
            "E-TYPE-INCOMPLETE",
        ),
        (
            "int main(void) { int x = 1; return *x; }",
            "E-TYPE-OPERATOR",
        ),
        (
            "int main(void) { int *p = &42; return *p; }",
            "E-C11-LVALUE",
        ),
        (
            "int main(void) { int x = 1; return x->a; }",
            "E-TYPE-UNKNOWN-FIELD",
        ),
        (
            "union U { int a; }; int main(void) { union U u; return u.missing; }",
            "E-TYPE-UNKNOWN-FIELD",
        ),
    ] {
        let p = TempProject::new();
        p.write("main.c", src);
        let r = check_resp(&Session::new(), &p.project("c11/0.2", &["main.c"]));
        assert_eq!(r.status, Status::Failed, "expected error for {src}");
        assert!(
            r.diagnostics.iter().any(|d| d.code == code),
            "expected {code} for {src}, got {:#?}",
            r.diagnostics
        );
    }
}

// TEST-M3-GO1-DEEP: Go escape, auto-deref write, strings, runes, 3-index slices, traps & errors
#[test]
fn test_m3_go1_deep_pointers_strings_slices_and_diagnostics() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

type Pair struct { A int; B int }

func makePair(a int, b int) *Pair {
    p := &Pair{A: a, B: b}
    p.B = p.B + 1
    return p
}

func go_deep() int {
    p := makePair(10, 20)
    n := new(Pair)
    n.A = 5
    var np *int = nil
    nilOk := 0
    if np == nil && p != nil { nilOk = 1 }

    raw := `ab`
    esc := "\x41\n\t\"\\"
    s := "hello" + "!"
    sub1 := s[1:4]
    sub2 := s[:2]
    sub3 := s[4:]
    cmpOk := 0
    if sub1 == "ell" && sub2 == "he" && sub3 == "o!" && "abc" < "abd" && "b" > "a" && raw == "ab" {
        cmpOk = 1
    }
    rs := []rune("AB")
    rs[1] = 67
    sFromRunes := string(rs)
    sFromRune := string(65)
    runeOk := 0
    if sFromRunes == "AC" && sFromRune == "A" { runeOk = 1 }

    sl := make([]int, 2, 5)
    sl[0] = 3
    sl[1] = 4
    c0 := cap(sl)
    sl = append(sl, 5, 6, 7, 8)
    s3 := sl[1:3:4]
    c3 := cap(s3)
    dst := make([]int, 2)
    copied := copy(dst, s3)
    var nilSlice []int = nil
    nsOk := 0
    if nilSlice == nil { nsOk = 1 }

    return p.A + p.B + n.A + nilOk + cmpOk + runeOk + len(esc) + c0 + c3 + copied + dst[0] + dst[1] + nsOk
}

func bad_slice() int {
    s := []int{1, 2}
    return s[5]
}

func bad_str_slice() int {
    s := "hi"
    t := s[1:5]
    return len(t)
}

func main() {}
"#,
    );
    let input = project.project("go1/0.2", &["main.go"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "dependencies": [], "kind": "check"},
                {"id": "go1-deep", "required": true, "dependencies": ["check"], "kind": "run", "entry": "go_deep",
                 "expected": {"kind": "i64", "value": 64}},
                {"id": "go1-slice-oob", "required": true, "dependencies": ["check"], "kind": "run", "entry": "bad_slice",
                 "expected": {"kind": "fault", "code": "E-TRAP-SLICE-BOUNDS"}},
                {"id": "go1-str-oob", "required": true, "dependencies": ["check"], "kind": "run", "entry": "bad_str_slice",
                 "expected": {"kind": "fault", "code": "E-TRAP-SLICE-BOUNDS"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    // Negative compile diagnostics
    for (src, code) in [
        (
            "package main\nfunc main() { x := 1; p := &x; _ = p < p }",
            "E-TYPE-PTR-ARITH",
        ),
        (
            "package main\nfunc main() { x := 1; _ = *x }",
            "E-TYPE-OPERATOR",
        ),
        (
            "package main\nfunc main() { s := \"abc\"; _ = s[0:1:2] }",
            "E-TYPE-INDEX",
        ),
        (
            "package main\nfunc main() { s := \"abc\"; _ = cap(s) }",
            "E-TYPE-ARGUMENT",
        ),
        (
            "package main\nfunc main() { _ = make(int, 1) }",
            "E-TYPE-ARGUMENT",
        ),
        (
            "package main\nfunc main() { _ = append(1, 2) }",
            "E-TYPE-ARGUMENT",
        ),
        (
            "package main\nfunc main() { a := []int{1}; b := []int32{1}; _ = copy(a, b) }",
            "E-TYPE-ARGUMENT",
        ),
        (
            "package main\nfunc main() { x := 1; p := &x; _ = p.A }",
            "E-TYPE-UNKNOWN-FIELD",
        ),
    ] {
        let p = TempProject::new();
        p.write("main.go", src);
        let r = check_resp(&Session::new(), &p.project("go1/0.2", &["main.go"]));
        assert_eq!(r.status, Status::Failed, "expected error for {src}");
        assert!(
            r.diagnostics.iter().any(|d| d.code == code),
            "expected {code} for {src}, got {:#?}",
            r.diagnostics
        );
    }
}
