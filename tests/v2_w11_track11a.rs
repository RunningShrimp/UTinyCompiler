//! Wave 11 Track 11A (`TEST-V2-W11-11A-BUG-*`) regression tests:
//! - Bug 1: non-bitfield float->int global initializers (C11 §6.3.1.4p1 truncation & `E-C-INIT`)
//! - Bug 5: computed-goto label tag collection inside `Member`/`PtrMember`/`Index`/`Generic`/`ChooseExpr`/`Call`/`StmtExpr`
//! - Bug 6: `__builtin_expect`, `__builtin_expect_with_probability`, `__builtin_assume_aligned` arity & const checks
//! - Bug 8: `-O2` per-TU scoped `#include` closure (`__OPTIMIZE__`), depth-9 fail-closed surface, and normalized `include_dirs`

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::backend_llvm::EmitKind;
use utiny_compiler::driver::artifact_io::NativeBuildRequest;
use utiny_compiler::{ProjectInput, Session};

#[derive(Debug)]
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w11a-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let p = self.0.join(rel);
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).expect("create parent dir");
        }
        fs::write(&p, contents).expect("write file");
        p
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_c(tag: &str, std_ver: &str, code: &str) -> (bool, Vec<(String, String)>) {
    let dir = TempDir::new(tag);
    dir.write("main.c", code);
    let manifest = dir.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11-native/0.5","target":"native","std":"{std_ver}","files":["main.c"],"stdlib":true}}"#
        ),
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    let chk = Session::new().check(&input);
    let diags = chk
        .diagnostics
        .iter()
        .map(|d| (d.code.clone(), d.message.clone()))
        .collect();
    (chk.ok, diags)
}

fn build_and_run_c(tag: &str, std_ver: &str, code: &str) -> i32 {
    let dir = TempDir::new(tag);
    dir.write("main.c", code);
    let manifest = dir.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11-native/0.5","target":"native","std":"{std_ver}","files":["main.c"],"stdlib":true}}"#
        ),
    );
    let exe = dir.path("app");
    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &req)
        .expect("build C executable");
    let out = Command::new(&exe).output().expect("run C executable");
    out.status.code().expect("exit code")
}

// TEST-V2-W11-11A-BUG-01
#[test]
fn test_v2_w11_11a_bug_01_global_float_to_int() {
    let code = r#"
int g_pos = 3.9;
int g_neg = -3.9;
unsigned int g_u = 42.7;
_Bool g_b = 0.5;
_Bool g_bz = -0.0;
struct S { int x; } g_s = { 3.9 };
struct U { int x; char tag; } g_u_agg = { .x = -5.8, .tag = 1.9 };
struct BF { int a : 4; int b; } g_bf = { .a = 2, .b = 7.8 };
int g_ld = 9.9L;
unsigned long long g_u64 = 18446744073709549568.0;

int main(void) {
    if (g_pos != 3) return 1;
    if (g_neg != -3) return 2;
    if (g_u != 42u) return 3;
    if (g_b != 1) return 4;
    if (g_bz != 0) return 5;
    if (g_s.x != 3) return 6;
    if (g_u_agg.x != -5 || g_u_agg.tag != 1) return 7;
    if (g_bf.a != 2 || g_bf.b != 7) return 8;
    if (g_ld != 9) return 9;
    if (g_u64 != 18446744073709549568ULL) return 10;
    return 0;
}
"#;
    assert_eq!(build_and_run_c("bug01-ok", "c11", code), 0);

    let bad_cases = [
        ("nan", "int g = 0.0 / 0.0; int main(void) { return g; }\n"),
        ("inf", "int g = 1.0 / 0.0; int main(void) { return g; }\n"),
        ("ninf", "int g = -1.0 / 0.0; int main(void) { return g; }\n"),
        ("oor", "int g = 1e30; int main(void) { return g; }\n"),
        (
            "uneg",
            "unsigned int g = -1.5; int main(void) { return (int)g; }\n",
        ),
        (
            "struct-nan",
            "struct S { int x; } g = { 0.0 / 0.0 }; int main(void) { return g.x; }\n",
        ),
        (
            "struct-oor",
            "struct S { int x; } g = { 1e30 }; int main(void) { return g.x; }\n",
        ),
        (
            "bf-fallback-oor",
            "struct BF { int a : 4; int b; } g = { .a = 1, .b = 1e30 }; int main(void) { return g.b; }\n",
        ),
        (
            "ld-nan",
            "int g = 0.0L / 0.0L; int main(void) { return g; }\n",
        ),
        ("ld-oor", "int g = 1e30L; int main(void) { return g; }\n"),
        (
            "u64-oor",
            "unsigned long long g = 18446744073709551615.0; int main(void) { return (int)g; }\n",
        ),
    ];
    for (name, src) in bad_cases {
        let (ok, diags) = check_c(&format!("bug01-bad-{name}"), "c11", src);
        assert!(!ok, "case {name} must fail check, got ok=true");
        assert!(
            diags.iter().any(|(c, _)| c == "E-C-INIT"),
            "case {name} expected E-C-INIT, got {diags:?}"
        );
    }
}

// TEST-V2-W11-11A-BUG-05
#[test]
fn test_v2_w11_11a_bug_05_computed_goto_nested_label_exprs() {
    let code = r#"
static int dispatch(int sel) {
    struct S { void *arr[2]; };
    static void **t0 = ((struct S){ .arr = { &&L1, &&L2 } }).arr;
    static void **t1 = (&(struct S){ .arr = { &&L3, &&L4 } })->arr;
    static void **t2 = ((void *[2][1]){ { &&L5 }, { &&L6 } })[1];
    static void **t3 = &((struct S){ .arr = { &&L7, &&L1 } }).arr[0];
    void *target = 0;
    if (sel == 0) target = t0[0];
    else if (sel == 1) target = t0[1];
    else if (sel == 2) target = t1[0];
    else if (sel == 3) target = t1[1];
    else if (sel == 4) target = t2[0];
    else target = t3[0];
    goto *target;
L1:
    return 11;
L2:
    return 22;
L3:
    return 33;
L4:
    return 44;
L5:
    return 55;
L6:
    return 66;
L7:
    return 77;
}

int main(void) {
    if (dispatch(0) != 11) return 1;
    if (dispatch(1) != 22) return 2;
    if (dispatch(2) != 33) return 3;
    if (dispatch(3) != 44) return 4;
    if (dispatch(4) != 66) return 5;
    if (dispatch(5) != 77) return 6;
    return 0;
}
"#;
    assert_eq!(build_and_run_c("bug05-labels", "gnu11", code), 0);
}

// TEST-V2-W11-11A-BUG-06
#[test]
fn test_v2_w11_11a_bug_06_builtin_arity_and_const_checks() {
    let ok_code = r#"
int f(int x, int *p) {
    long a = __builtin_expect(x, 1);
    long b = __builtin_expect_with_probability(x, 1, 0.0);
    long c = __builtin_expect_with_probability(x, 1, 0.5);
    long d = __builtin_expect_with_probability(x, 1, 1.0);
    long e = __builtin_expect_with_probability(x, 1, 0);
    long g = __builtin_expect_with_probability(x, 1, 1);
    long h = __builtin_expect_with_probability(x, 1, 1.0 / 2.0);
    int *p1 = (int *)__builtin_assume_aligned(p, 16);
    int *p2 = (int *)__builtin_assume_aligned(p, 1 << 4, 4);
    return (int)(a + b + c + d + e + g + h) + *p1 + *p2;
}
int main(void) {
    int v = 1;
    return f(0, &v) == 2 ? 0 : 1;
}
"#;
    assert_eq!(build_and_run_c("bug06-ok", "gnu11", ok_code), 0);

    let bad_cases = [
        (
            "exp-1",
            "int f(int x) { return (int)__builtin_expect(x); }\n",
        ),
        (
            "exp-3",
            "int f(int x) { return (int)__builtin_expect(x, 1, 2); }\n",
        ),
        (
            "ewp-2",
            "int f(int x) { return (int)__builtin_expect_with_probability(x, 1); }\n",
        ),
        (
            "ewp-4",
            "int f(int x) { return (int)__builtin_expect_with_probability(x, 1, 0.5, 0); }\n",
        ),
        (
            "ewp-neg",
            "int f(int x) { return (int)__builtin_expect_with_probability(x, 1, -0.1); }\n",
        ),
        (
            "ewp-gt1",
            "int f(int x) { return (int)__builtin_expect_with_probability(x, 1, 1.5); }\n",
        ),
        (
            "ewp-nan",
            "int f(int x) { return (int)__builtin_expect_with_probability(x, 1, 0.0 / 0.0); }\n",
        ),
        (
            "ewp-inf",
            "int f(int x) { return (int)__builtin_expect_with_probability(x, 1, 1.0 / 0.0); }\n",
        ),
        (
            "ewp-nonconst",
            "int f(int x, double p) { return (int)__builtin_expect_with_probability(x, 1, p); }\n",
        ),
        (
            "aa-1",
            "void *f(void *p) { return __builtin_assume_aligned(p); }\n",
        ),
        (
            "aa-4",
            "void *f(void *p) { return __builtin_assume_aligned(p, 16, 0, 1); }\n",
        ),
        (
            "aa-0",
            "void *f(void *p) { return __builtin_assume_aligned(p, 0); }\n",
        ),
        (
            "aa-neg",
            "void *f(void *p) { return __builtin_assume_aligned(p, -8); }\n",
        ),
        (
            "aa-nonpow2",
            "void *f(void *p) { return __builtin_assume_aligned(p, 6); }\n",
        ),
        (
            "aa-float",
            "void *f(void *p) { return __builtin_assume_aligned(p, 16.0); }\n",
        ),
        (
            "aa-nonconst",
            "void *f(void *p, int n) { return __builtin_assume_aligned(p, n); }\n",
        ),
    ];
    for (name, src) in bad_cases {
        let (ok, diags) = check_c(&format!("bug06-bad-{name}"), "gnu11", src);
        assert!(!ok, "case {name} must fail sema check, got ok=true");
        assert!(!diags.is_empty(), "case {name} must emit diagnostic");
    }
}

// TEST-V2-W11-11A-BUG-08
#[test]
fn test_v2_w11_11a_bug_08_opt2_header_scoping_and_depth_fail_closed() {
    // Part A: -O2 per-TU scoped include closure + __OPTIMIZE__-guarded header invalidation.
    let dir = TempDir::new("bug08-opt2-scope");
    dir.write(
        "inc/opt_hdr.h",
        "#ifdef __OPTIMIZE__\n#include \"opt_only.h\"\n#else\n#define OPT_VAL 1\n#endif\n",
    );
    dir.write("inc/opt_only.h", "#define OPT_VAL 10\n");
    dir.write("inc/b_priv.h", "#define B_VAL 2\n");
    dir.write(
        "a.c",
        "#include \"opt_hdr.h\"\nint fn_a(void) { return OPT_VAL; }\n",
    );
    dir.write(
        "b.c",
        "#include \"b_priv.h\"\nint fn_b(void) { return B_VAL; }\n",
    );
    dir.write(
        "main.c",
        "extern int fn_a(void); extern int fn_b(void); int main(void) { return fn_a() + fn_b(); }\n",
    );
    let manifest = dir.write(
        "project.json",
        r#"{
            "schema_version": 2,
            "abi": "utiny.abi.v1",
            "language_profile": "c11-native/0.5",
            "target": "native",
            "target_triple": "x86_64-unknown-linux-gnu",
            "include_dirs": ["inc"],
            "modules": [
                {"id": "a", "language_profile": "c11-native/0.5", "files": ["a.c"]},
                {"id": "b", "language_profile": "c11-native/0.5", "files": ["b.c"]},
                {"id": "main", "language_profile": "c11-native/0.5", "files": ["main.c"], "imports": [{"symbol": "fn_a", "module": "a"}, {"symbol": "fn_b", "module": "b"}]}
            ],
            "entry_module": "main"
        }"#,
    );
    let sess = Session::new();
    let exe = dir.path("app");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        opt_level: 2,
        ..NativeBuildRequest::default()
    };

    let inp1 = ProjectInput::from_manifest_file(&manifest).expect("manifest 1");
    let b1 = sess
        .build_native_artifact(&inp1, &exe, &req)
        .expect("build 1");
    assert_eq!(b1.reuse.modules.hits, 0);
    assert_eq!(b1.reuse.modules.misses, 3);
    assert_eq!(
        Command::new(&exe).output().expect("run 1").status.code(),
        Some(12)
    );

    // Mutate b's private header only: a MUST hit cache at -O2 while b misses!
    dir.write("inc/b_priv.h", "#define B_VAL 5\n");
    let inp2 = ProjectInput::from_manifest_file(&manifest).expect("manifest 2");
    let b2 = sess
        .build_native_artifact(&inp2, &exe, &req)
        .expect("build 2");
    let b2_reason = |id: &str| {
        b2.reuse
            .modules
            .entries
            .iter()
            .find(|e| e.module_id == id)
            .map(|e| e.reason)
    };
    assert_eq!(
        b2_reason("a.c"),
        Some("session_hit"),
        "at -O2 untouched `a.c` must reuse cached artifact, got {:?}",
        b2.reuse.modules
    );
    assert_eq!(b2_reason("b.c"), Some("new_key"));
    assert_eq!(
        Command::new(&exe).output().expect("run 2").status.code(),
        Some(15)
    );

    // Mutate __OPTIMIZE__-guarded header included by a: a MUST rebuild and b MUST hit at -O2!
    dir.write("inc/opt_only.h", "#define OPT_VAL 20\n");
    let inp3 = ProjectInput::from_manifest_file(&manifest).expect("manifest 3");
    let b3 = sess
        .build_native_artifact(&inp3, &exe, &req)
        .expect("build 3");
    let b3_reason = |id: &str| {
        b3.reuse
            .modules
            .entries
            .iter()
            .find(|e| e.module_id == id)
            .map(|e| e.reason)
    };
    assert_eq!(
        b3_reason("a.c"),
        Some("new_key"),
        "mutating __OPTIMIZE__-guarded header must invalidate `a.c`, got {:?}",
        b3.reuse.modules
    );
    assert_eq!(
        b3_reason("b.c"),
        Some("session_hit"),
        "untouched `b.c` must reuse cached artifact at -O2, got {:?}",
        b3.reuse.modules
    );
    assert_eq!(
        Command::new(&exe).output().expect("run 3").status.code(),
        Some(25)
    );

    // Part B: depth > MAX_INCLUDE_SURFACE_DEPTH (8) MUST fail closed (no stale shadowing hit).
    let deep = TempDir::new("bug08-depth-fail-closed");
    let deep_rel = "d1/d2/d3/d4/d5/d6/d7/d8/d9/val.h";
    deep.write(&format!("inc2/{deep_rel}"), "#define DEEP_VAL 1\n");
    // Ensure inc1 has the depth-8 directory already so only a depth-9 file is added later.
    deep.write(
        "inc1/d1/d2/d3/d4/d5/d6/d7/d8/d9/keep.h",
        "/* placeholder */\n",
    );
    deep.write(
        "main.c",
        &format!("#include \"{deep_rel}\"\nint main(void) {{ return DEEP_VAL; }}\n"),
    );
    let deep_manifest = deep.write(
        "project.json",
        r#"{
            "schema_version": 2,
            "abi": "utiny.abi.v1",
            "language_profile": "c11-native/0.5",
            "target": "native",
            "target_triple": "x86_64-unknown-linux-gnu",
            "include_dirs": ["inc1", "inc2"],
            "modules": [
                {"id": "main", "language_profile": "c11-native/0.5", "files": ["main.c"]}
            ],
            "entry_module": "main"
        }"#,
    );
    let deep_sess = Session::new();
    let deep_exe = deep.path("deep_app");
    let deep_req = NativeBuildRequest {
        emit: EmitKind::Executable,
        ..NativeBuildRequest::default()
    };
    let d_in1 = ProjectInput::from_manifest_file(&deep_manifest).expect("deep manifest 1");
    deep_sess
        .build_native_artifact(&d_in1, &deep_exe, &deep_req)
        .expect("deep build 1");
    assert_eq!(
        Command::new(&deep_exe)
            .output()
            .expect("deep run 1")
            .status
            .code(),
        Some(1)
    );

    // Add shadowing header at depth 9 inside inc1 (must NOT hit stale cache!).
    deep.write(&format!("inc1/{deep_rel}"), "#define DEEP_VAL 42\n");
    let d_in2 = ProjectInput::from_manifest_file(&deep_manifest).expect("deep manifest 2");
    deep_sess
        .build_native_artifact(&d_in2, &deep_exe, &deep_req)
        .expect("deep build 2");
    assert_eq!(
        Command::new(&deep_exe)
            .output()
            .expect("deep run 2")
            .status
            .code(),
        Some(42),
        "depth-9 shadowing header must fail closed and rebuild"
    );
}
