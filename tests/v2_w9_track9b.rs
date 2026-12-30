//! Wave 9 Track 9B (`TEST-V2-W9-9B-01`, `TEST-V2-W9-9B-02`, `TEST-V2-W9-9B-04`):
//! strict `E-C-INIT` diagnostics for non-constant global initializers while
//! preserving valid C11/GNU11/C23 constant forms, plus end-to-end C11
//! `__attribute__((noinline|always_inline))` lowering into LLVM IR and
//! `InlinePass` behavior.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{ProjectInput, Session};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w9b-{tag}-{}-{}",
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

fn check_c(tag: &str, std_ver: &str, code: &str) -> (bool, Vec<String>) {
    let dir = TempDir::new(tag);
    dir.write("main.c", code);
    let manifest = dir.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11/0.3","target":"native","std":"{std_ver}","files":["main.c"],"stdlib":true}}"#
        ),
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    let chk = Session::new().check(&input);
    (
        chk.ok,
        chk.diagnostics
            .iter()
            .map(|d| format!("{}: {}", d.code, d.message))
            .collect(),
    )
}

fn assert_emits_e_c_init(label: &str, code: &str) {
    let (ok, diags) = check_c(label, "gnu11", code);
    assert!(!ok, "case `{label}` must fail with E-C-INIT, but succeeded");
    assert!(
        diags.iter().any(|d| d.starts_with("E-C-INIT:")),
        "case `{label}` expected E-C-INIT diagnostic, got: {diags:?}"
    );
}

fn emit_llvm_ir(tag: &str, opt_level: &str, code: &str) -> String {
    let dir = TempDir::new(tag);
    dir.write("main.c", code);
    dir.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","std":"gnu11","files":["main.c"],"stdlib":false}"#,
    );
    let out_name = format!("out_o{opt_level}.ll");
    let res = Command::new(utiny_bin())
        .current_dir(&dir.0)
        .args([
            "build",
            "--manifest",
            "project.json",
            "--emit",
            "llvm-ir",
            "--opt-level",
            opt_level,
            "--out",
            &out_name,
        ])
        .output()
        .expect("spawn utiny build");
    assert!(
        res.status.success(),
        "utiny build --emit llvm-ir --opt-level {opt_level} failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&res.stdout),
        String::from_utf8_lossy(&res.stderr)
    );
    fs::read_to_string(dir.path(&out_name)).expect("read emitted llvm ir")
}

// TEST-V2-W9-9B-01
#[test]
fn test_v2_w9_9b_01_global_init_nonconst_diagnostics_and_valid_forms() {
    // 1. Non-constant pointer initializers must emit E-C-INIT.
    assert_emits_e_c_init(
        "ptr-cast-mul",
        "int g = 1;\nint *p = (int *)(g * 2);\nint main(void) { return p != 0; }\n",
    );
    assert_emits_e_c_init(
        "ptr-nonconst-ident",
        "int g = 1;\nint *q = &g;\nint *p = q;\nint main(void) { return p != 0; }\n",
    );
    assert_emits_e_c_init(
        "ptr-nonconst-ternary",
        "int g = 1;\nint *p = g ? &g : (int *)0;\nint main(void) { return p != 0; }\n",
    );
    assert_emits_e_c_init(
        "ptr-nonconst-call",
        "int helper(void) { return 4; }\nint *p = (int *)(long)helper();\nint main(void) { return p != 0; }\n",
    );

    // 2. Non-constant scalar initializers must emit E-C-INIT.
    assert_emits_e_c_init(
        "scalar-bool",
        "int g = 1;\n_Bool b = g;\nint main(void) { return b; }\n",
    );
    assert_emits_e_c_init(
        "scalar-int",
        "int g = 1;\nint x = g;\nint main(void) { return x; }\n",
    );
    assert_emits_e_c_init(
        "scalar-double",
        "double d0 = 1.5;\ndouble d = d0;\nint main(void) { return (int)d; }\n",
    );
    assert_emits_e_c_init(
        "scalar-f80",
        "long double ld0 = 1.5L;\nlong double ld = ld0;\nint main(void) { return (int)ld; }\n",
    );
    assert_emits_e_c_init(
        "bytes-struct-int",
        "int g = 1;\nstruct __attribute__((packed)) S { char c; int a; } s = { 1, g };\nint main(void) { return s.a; }\n",
    );
    assert_emits_e_c_init(
        "bytes-union-f80",
        "long double ld0 = 1.5L;\nunion U { int a; long double ld; } u = { .ld = ld0 };\nint main(void) { return (int)u.ld; }\n",
    );
    assert_emits_e_c_init(
        "bytes-array-double",
        "double d0 = 2.0;\nstruct __attribute__((packed)) S { char c; double d; } arr[1] = { { 1, d0 } };\nint main(void) { return (int)arr[0].d; }\n",
    );
    assert_emits_e_c_init(
        "bytes-union-ptr",
        "int g = 1;\nunion U { int a; int *p; } u = { .p = (int *)(g * 2) };\nint main(void) { return u.p != 0; }\n",
    );

    // 3. Valid C11/GNU11 constant-address & constant-scalar forms compile cleanly.
    let valid_gnu11 = r#"
#include <stddef.h>

struct S {
    int a;
    int f;
};

int g = 42;
int arr[4] = { 1, 2, 3, 4 };
struct S s_val = { 1, 2 };
struct S s_empty = {};
int a_empty[4] = {};
int z_empty = {};

int my_fn(void) { return 7; }

int *p_null = (int *)0;
int *p_hex = (int *)0x1000;
int *p_shift = (int *)(1 << 12);
int *p_addr = &g;
int *p_addr_off = &g + 1;
int *p_arr_off = arr + 2;
int *p_field = &s_val.f;
struct S *p_compound = &(struct S){ 1, 2 };
const char *p_str = "str";
int (*p_fn)(void) = my_fn;
size_t off_builtin = offsetof(struct S, f);
ptrdiff_t off_diff = (char *)&s_val.f - (char *)&s_val;
char *p_null_member = (char *)&((struct S *)0)->f;

_Bool b_false = 0;
_Bool b_true = 5;
int i_const = 10 + 32;
float f_const = 1.25f;
double d_const = 2.5;
long double ld_const = 3.75L;

enum { E_ZERO = 0 };
int *p_enum_null = E_ZERO;

struct __attribute__((packed)) Packed {
    char c;
    int i;
    long double ld;
    int *p;
} packed_ok = { 1, 2, 3.5L, &g };

int main(void) {
    return g + arr[0] + s_val.f + s_empty.a + a_empty[0] + z_empty
        + (int)off_builtin + (int)off_diff + b_false + b_true + i_const
        + (int)f_const + (int)d_const + (int)ld_const + packed_ok.i
        + (p_null == 0) + (p_hex != 0) + (p_shift != 0) + (p_addr != 0)
        + (p_addr_off != 0) + (p_arr_off != 0) + (p_field != 0)
        + (p_compound != 0) + (p_str != 0) + (p_fn() == 7)
        + (p_null_member != 0) + (p_enum_null == 0);
}
"#;
    let (ok, ok_diags) = check_c("valid-gnu11", "gnu11", valid_gnu11);
    assert!(
        ok,
        "valid GNU11 global initializers must compile cleanly, got: {ok_diags:?}"
    );

    // 4. Valid C23 nullptr global initializer.
    let valid_c23 = "int *pn = nullptr;\nint main(void) { return pn == nullptr; }\n";
    let (c23_ok, c23_diags) = check_c("valid-c23-nullptr", "c23", valid_c23);
    assert!(
        c23_ok,
        "valid C23 nullptr global initializer must compile cleanly, got: {c23_diags:?}"
    );
}

// TEST-V2-W9-9B-02
#[test]
fn test_v2_w9_9b_02_inline_hint_c11_e2e_and_llvm_ir() {
    let code = r#"
static __attribute__((noinline)) int no_inl(int x) { return x + 7; }
static __attribute__((always_inline)) inline int alw_inl(int x) { return x + 11; }
static __attribute__((noinline, always_inline)) int conflict_inl(int x) { return x + 13; }

int (*take_alw(void))(int) {
    return alw_inl;
}

int entry(int x) {
    return no_inl(x) + alw_inl(x) + conflict_inl(x);
}
"#;
    let ir = emit_llvm_ir("inline-hint-o2", "2", code);

    let no_inl_hdr = ir
        .lines()
        .find(|l| l.starts_with("define ") && l.contains("@no_inl("))
        .expect("no_inl definition must remain present at -O2");
    assert!(
        no_inl_hdr.contains(" noinline"),
        "expected `noinline` attribute on no_inl, got: {no_inl_hdr}"
    );
    assert!(
        !no_inl_hdr.contains(" alwaysinline"),
        "no_inl must not carry `alwaysinline`, got: {no_inl_hdr}"
    );

    let conflict_hdr = ir
        .lines()
        .find(|l| l.starts_with("define ") && l.contains("@conflict_inl("))
        .expect("conflict_inl definition must remain present at -O2");
    assert!(
        conflict_hdr.contains(" noinline"),
        "conflicting noinline+always_inline must resolve to `noinline`, got: {conflict_hdr}"
    );
    assert!(
        !conflict_hdr.contains(" alwaysinline"),
        "conflicting noinline+always_inline must NOT emit `alwaysinline`, got: {conflict_hdr}"
    );

    let alw_hdr = ir
        .lines()
        .find(|l| l.starts_with("define ") && l.contains("@alw_inl("))
        .expect("alw_inl definition must be emitted (address taken by take_alw)");
    assert!(
        alw_hdr.contains(" alwaysinline"),
        "expected `alwaysinline` attribute on alw_inl, got: {alw_hdr}"
    );

    let entry_body = ir
        .split("define ")
        .find(|chunk| chunk.contains("@entry("))
        .and_then(|chunk| chunk.split('}').next())
        .expect("entry definition must exist");
    assert!(
        entry_body.contains("@no_inl("),
        "no_inl must NOT be inlined into entry at -O2:\n{entry_body}"
    );
    assert!(
        entry_body.contains("@conflict_inl("),
        "conflict_inl must NOT be inlined into entry at -O2:\n{entry_body}"
    );
    assert!(
        !entry_body.contains("@alw_inl("),
        "small internal always_inline leaf alw_inl should be inlined into entry at -O2:\n{entry_body}"
    );
}

// TEST-V2-W9-9B-04
#[test]
fn test_v2_w9_9b_04_audit_regressions_global_init() {
    // P1-1: non-array member/subscript pointer initializers must emit E-C-INIT.
    assert_emits_e_c_init(
        "p1-1-null-ptr-member",
        "struct S { int *p; int f; };\nint *x = ((struct S *)0)->p;\nint main(void) { return x != 0; }\n",
    );
    assert_emits_e_c_init(
        "p1-1-null-int-member",
        "struct S { int *p; int f; };\nint *x = (int *)((struct S *)0)->f;\nint main(void) { return x != 0; }\n",
    );
    assert_emits_e_c_init(
        "p1-1-global-ptr-member",
        "struct S { int *p; int f; };\nstruct S s;\nint *x = s.p;\nint main(void) { return x != 0; }\n",
    );
    assert_emits_e_c_init(
        "p1-1-global-ptr-index",
        "int *arr_p[2];\nint *x = arr_p[0];\nint main(void) { return x != 0; }\n",
    );

    // P1-1 valid array-decay cases with exact LLVM IR checks.
    let ir_decay = emit_llvm_ir(
        "p1-1-valid-decay",
        "0",
        r#"
struct S1 { int a; int buf[4]; };
struct S1 s;
int *p1 = s.buf;
int g[2][4];
int *p2 = g[1];
struct S2 { int a; int buf[4]; int f; };
int *p3 = ((struct S2 *)0)->buf;
char *p4 = (char *)&((struct S2 *)0)->f;
int *p5 = ((struct S2 *)0)->buf + 1;
"#,
    );
    let find_global = |name: &str| -> &str {
        ir_decay
            .lines()
            .find(|l| l.starts_with(&format!("@{name} = ")))
            .unwrap_or_else(|| panic!("missing global @{name} in IR:\n{ir_decay}"))
    };
    assert!(
        find_global("p1").contains("getelementptr (i8, ptr @s, i64 4)"),
        "expected @p1 GEP to @s+4, got: {}",
        find_global("p1")
    );
    assert!(
        find_global("p2").contains("getelementptr (i8, ptr @g, i64 16)"),
        "expected @p2 GEP to @g+16, got: {}",
        find_global("p2")
    );
    assert!(
        find_global("p3").contains("inttoptr (i64 4 to ptr)"),
        "expected @p3 inttoptr 4, got: {}",
        find_global("p3")
    );
    assert!(
        find_global("p4").contains("inttoptr (i64 20 to ptr)"),
        "expected @p4 inttoptr 20, got: {}",
        find_global("p4")
    );
    assert!(
        find_global("p5").contains("inttoptr (i64 8 to ptr)"),
        "expected @p5 inttoptr 8, got: {}",
        find_global("p5")
    );

    // P2-1: cast truncation for integer/offset addresses and narrowing symbol-address rejection.
    let ir_casts = emit_llvm_ir(
        "p2-1-valid-casts",
        "0",
        r#"
struct Pad { char pad[260]; int f; };
int *c_u8_lit = (int *)(unsigned char)0x1004;
char *c_u8_off = (char *)(unsigned char)&((struct Pad *)0)->f;
int *c_s8_neg = (int *)(signed char)0xff;
"#,
    );
    let find_cast_global = |name: &str| -> &str {
        ir_casts
            .lines()
            .find(|l| l.starts_with(&format!("@{name} = ")))
            .unwrap_or_else(|| panic!("missing global @{name} in IR:\n{ir_casts}"))
    };
    assert!(
        find_cast_global("c_u8_lit").contains("inttoptr (i64 4 to ptr)"),
        "expected @c_u8_lit truncated to 4, got: {}",
        find_cast_global("c_u8_lit")
    );
    assert!(
        find_cast_global("c_u8_off").contains("inttoptr (i64 4 to ptr)"),
        "expected @c_u8_off truncated to 4, got: {}",
        find_cast_global("c_u8_off")
    );
    let s8_line = find_cast_global("c_s8_neg");
    assert!(
        s8_line.contains("inttoptr (i64 -1 to ptr)")
            || s8_line.contains("inttoptr (i64 18446744073709551615 to ptr)"),
        "expected @c_s8_neg sign-extended to -1/u64::MAX, got: {s8_line}"
    );
    assert_emits_e_c_init(
        "p2-1-narrow-uint",
        "int g;\nint *x = (int *)(unsigned int)&g;\nint main(void) { return x != 0; }\n",
    );
    assert_emits_e_c_init(
        "p2-1-narrow-ulong-uint",
        "int g;\nint *x = (int *)(unsigned long)(unsigned int)&g;\nint main(void) { return x != 0; }\n",
    );
    assert_emits_e_c_init(
        "p2-1-narrow-bool",
        "int g;\nint *x = (int *)(_Bool)&g;\nint main(void) { return x != 0; }\n",
    );

    // P2-2: resolve_global_ptr_offset must reject non-const pointer bases.
    assert_emits_e_c_init(
        "p2-2-ptr-ident-add",
        "int g;\nint *q = &g;\nint *p = q + 1;\nint main(void) { return p != 0; }\n",
    );
    assert_emits_e_c_init(
        "p2-2-ptr-ident-index",
        "int g;\nint *q = &g;\nint *p = &q[1];\nint main(void) { return p != 0; }\n",
    );
    assert_emits_e_c_init(
        "p2-2-nonconst-cast-ptrmember",
        "struct S { int a; int f; };\nlong x = 1;\nint *p = &((struct S *)x)->f;\nint main(void) { return p != 0; }\n",
    );
    assert_emits_e_c_init(
        "p2-2-ptr-var-ptrmember",
        "struct S { int a; int f; };\nstruct S *q = 0;\nint *p = &q->f;\nint main(void) { return p != 0; }\n",
    );
    assert_emits_e_c_init(
        "p2-2-member-ptr-add",
        "struct S { int *p; };\nstruct S s;\nint *x = s.p + 1;\nint main(void) { return x != 0; }\n",
    );
    assert_emits_e_c_init(
        "p2-2-null-member-ptr-add",
        "struct S { int *p; };\nint *x = ((struct S *)0)->p + 1;\nint main(void) { return x != 0; }\n",
    );

    let (p22_ok, p22_diags) = check_c(
        "p2-2-valid-bases",
        "gnu11",
        r#"
struct S { int a; int buf[4]; };
int g;
int *q = &g;
int arr[4] = { 1, 2, 3, 4 };
struct S s;
int *v1 = arr + 1;
int *v2 = &arr[1];
int *v3 = s.buf + 1;
int *v4 = &s.buf[1];
int **v5 = &q;
int main(void) {
    return (v1 != 0) + (v2 != 0) + (v3 != 0) + (v4 != 0) + (v5 != 0);
}
"#,
    );
    assert!(
        p22_ok,
        "valid pointer base forms must compile cleanly, got: {p22_diags:?}"
    );

    // P2-4: non-const bitfield initializers in fill_global_field_bytes must emit E-C-INIT.
    assert_emits_e_c_init(
        "p2-4-bitfield-nonconst",
        "int g = 1;\nstruct B { unsigned a : 3; } b = { g };\nint main(void) { return b.a; }\n",
    );
    assert_emits_e_c_init(
        "p2-4-bitfield-nonconst-braced",
        "int g = 1;\nstruct B { unsigned a : 3; } b = { { g } };\nint main(void) { return b.a; }\n",
    );
    let (p24_ok, p24_diags) = check_c(
        "p2-4-bitfield-valid",
        "gnu11",
        "struct B { unsigned a : 3; unsigned b : 5; } b = { 5, 17 };\nint main(void) { return b.a + b.b; }\n",
    );
    assert!(
        p24_ok,
        "valid bitfield initializer must compile cleanly, got: {p24_diags:?}"
    );
}
