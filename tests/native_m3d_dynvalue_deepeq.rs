//! Phase 1 M3-d red tests: interface DEEP structural equality (recursive
//! payload comparison) + `DetBigInt` native lowering & DynValue scalar
//! boxing/unboxing (`SPEC-NATIVE-001` AC-NATIVE-04/05, ADR-017 §2.2/§3).
//!
//! Strict TDD (AGENTS.md R2): these suites must FAIL before M3-d implementation
//! and PASS after. The VM is the byte-exact oracle (`vm_values_equal` recurses
//! into interface payloads; `DetBigInt` is the canonical arbitrary-precision int).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend::pipeline::{NativeBuildOptions, build_native_executable};
use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-native-m3d-{tag}-{}-{}",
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
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct NativeRun {
    exit_code: i32,
    stdout: String,
    #[allow(dead_code)]
    stderr: String,
}

fn build_go1_v2(p: &TempProject) -> utiny_compiler::BuildOutcome {
    let input = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover go.mod");
    Session::new()
        .build(&input)
        .expect("go1 frontend build must succeed")
}

fn go_mod(p: &TempProject, name: &str) {
    p.write("go.mod", &format!("module example.com/{name}\ngo 1.22\n"));
}

fn verified_v2(outcome: &utiny_compiler::BuildOutcome) -> &utiny_compiler::ir::v2::VerifiedIrV2 {
    match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected V2 program"),
    }
}

fn vm_exec(outcome: &utiny_compiler::BuildOutcome) -> (i32, String, String) {
    let verified = verified_v2(outcome);
    let result = execute_v2_with_output(verified, RunLimitsV2::default())
        .expect("VM execution must succeed");
    let exit = match result.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    };
    (
        exit,
        String::from_utf8(result.stdout).expect("utf8 stdout"),
        String::from_utf8(result.stderr).expect("utf8 stderr"),
    )
}

fn native_build_run(p: &TempProject, outcome: &utiny_compiler::BuildOutcome) -> NativeRun {
    let verified = verified_v2(outcome);
    let opts = NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        debug: false,
        opt_level: 0,
        safety_checks: true,
        sources: outcome.sources.clone(),
        cc_override: None,
        ..Default::default()
    };
    let exe = p.0.join("app.bin");
    build_native_executable(verified, &exe, &opts).expect("native build must succeed");
    let out = Command::new(&exe).output().expect("run native exe");
    NativeRun {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Assert VM == Native byte-identical on stdout + exit code.
fn assert_parity(outcome: &utiny_compiler::BuildOutcome, native: &NativeRun) {
    let (vm_code, vm_stdout, _) = vm_exec(outcome);
    assert_eq!(native.exit_code, vm_code, "exit code parity");
    assert_eq!(native.stdout, vm_stdout, "stdout parity");
}

// ---------------------------------------------------------------------------
// M3-D interface DEEP equality
// ---------------------------------------------------------------------------

// M3-D-01: two interface values holding structurally-equal (but distinctly
// allocated) comparable struct payloads must compare EQUAL (deep), not unequal
// (identity of boxed pointers).
#[test]
fn test_native_m3d_01_iface_deep_eq_struct() {
    let p = TempProject::new("deep-struct");
    go_mod(&p, "m3ddeepstruct");
    p.write(
        "main.go",
        r#"package main

import "fmt"

type P struct{ X, Y int }

func main() {
	var a any = P{X: 1, Y: 2}
	var b any = P{X: 1, Y: 2}
	fmt.Println(a == b) // deep-equal payloads -> true
	var c any = P{X: 1, Y: 3}
	fmt.Println(a == c) // differing payload -> false
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
    assert!(native.stdout.contains("true"));
    assert!(native.stdout.contains("false"));
}

// M3-D-02: interface holding scalars — equal values across separate boxes must
// be deep-equal; differing concrete types must be unequal even if "same bits".
#[test]
fn test_native_m3d_02_iface_deep_eq_scalar_and_type_mismatch() {
    let p = TempProject::new("deep-scalar");
    go_mod(&p, "m3ddeepscalar");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	var a any = 42
	var b any = 42
	fmt.Println(a == b)   // true
	var c any = int32(42) // different concrete type from int
	fmt.Println(a == c)   // false (type mismatch)
	var d any = "hello"
	var e any = "hello"
	fmt.Println(d == e)   // true (string bytes equal)
	var f any = "world"
	fmt.Println(d == f)   // false
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// M3-D-03: interface holding arrays — deep element-wise equality.
#[test]
fn test_native_m3d_03_iface_deep_eq_array() {
    let p = TempProject::new("deep-array");
    go_mod(&p, "m3ddeeparray");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	var a any = [3]int{1, 2, 3}
	var b any = [3]int{1, 2, 3}
	fmt.Println(a == b) // true
	var c any = [3]int{1, 2, 4}
	fmt.Println(a == c) // false
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// M3-D-04: nil interface equality is exact (nil==nil true; nil vs non-nil false),
// and remains correct after deep-eq support lands.
#[test]
fn test_native_m3d_04_iface_nil_eq() {
    let p = TempProject::new("deep-nil");
    go_mod(&p, "m3ddeepnil");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	var a any
	var b any
	fmt.Println(a == b)   // true (both nil)
	var c any = 7
	fmt.Println(a == c)   // false
	fmt.Println(c == nil) // false
	fmt.Println(a == nil) // true
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// M3-D-05: nested struct with string field — recursive field-wise deep equality.
#[test]
fn test_native_m3d_05_iface_deep_eq_nested() {
    let p = TempProject::new("deep-nested");
    go_mod(&p, "m3ddeepnested");
    p.write(
        "main.go",
        r#"package main

import "fmt"

type Inner struct{ Name string }
type Outer struct {
	Id    int
	Inner Inner
}

func main() {
	var a any = Outer{Id: 1, Inner: Inner{Name: "x"}}
	var b any = Outer{Id: 1, Inner: Inner{Name: "x"}}
	fmt.Println(a == b) // true (recursive)
	var c any = Outer{Id: 1, Inner: Inner{Name: "y"}}
	fmt.Println(a == c) // false
}
"#,
    );
    let outcome = build_go1_v2(&p);
    let native = native_build_run(&p, &outcome);
    assert_parity(&outcome, &native);
}

// ---------------------------------------------------------------------------
// M3-D DetBigInt native lowering + DynValue scalar boxing
// ---------------------------------------------------------------------------

// M3-D-06: DetBigInt C runtime exposes deterministic sign-magnitude arithmetic
// with the canonical 65,536-bit budget. Verified via the rt_poly symbol surface.
#[test]
fn test_native_m3d_06_detbigint_runtime_surface() {
    // The poly runtime must now export the DetBigInt helpers used by DynBox /
    // DynConst / DynUnbox lowering. We assert the C source declares them.
    let src = utiny_backend::runtime::RT_POLY_C_SOURCE;
    for sym in [
        "utiny_bigint_parse_decimal",
        "utiny_bigint_to_decimal",
        "utiny_bigint_add",
        "utiny_bigint_sub",
        "utiny_bigint_mul",
        "utiny_bigint_floor_div_mod",
        "utiny_bigint_neg",
        "utiny_bigint_free",
    ] {
        assert!(
            src.contains(sym),
            "rt_poly must export bigint symbol `{sym}`"
        );
    }
}

// M3-D-07: DetBigInt C arithmetic is byte-exact against a deterministic oracle.
// Compiles the embedded rt_poly C source + a fixed C driver, runs it, and asserts
// the full stdout equals the hard-coded expected table (derived from Python's
// arbitrary-precision `int` with matching floor-division semantics). This guards
// the multi-limb long-division carry propagation (a real bug caught in M3-d).
#[test]
fn test_native_m3d_07_detbigint_arithmetic_oracle() {
    use utiny_backend::driver::{ToolchainDriver, ToolchainOptions};

    let driver = ToolchainDriver::discover(ToolchainOptions::default())
        .expect("native toolchain required for bigint oracle");
    let p = TempProject::new("bigint-oracle");
    let c_path = p.0.join("drv.c");
    let bin_path = p.0.join("drv.bin");

    // C driver: exercise add/sub/mul/floor-div/cmp across sign, 64-bit boundary,
    // and multi-limb magnitudes; print a deterministic table.
    let driver_c = r#"
#include <stdio.h>
#include <string.h>
extern void *utiny_bigint_parse_decimal(const char*);
extern char *utiny_bigint_to_decimal(const void*);
extern void *utiny_bigint_add(const void*, const void*);
extern void *utiny_bigint_sub(const void*, const void*);
extern void *utiny_bigint_mul(const void*, const void*);
extern int utiny_bigint_floor_div_mod(const void*, const void*, void**, void**);
extern int utiny_bigint_cmp(const void*, const void*);
static void binop(const char*a,const char*b,const char*op){
    void*x=utiny_bigint_parse_decimal(a),*y=utiny_bigint_parse_decimal(b);
    if(!strcmp(op,"+")){printf("%s\n",utiny_bigint_to_decimal(utiny_bigint_add(x,y)));}
    else if(!strcmp(op,"-")){printf("%s\n",utiny_bigint_to_decimal(utiny_bigint_sub(x,y)));}
    else if(!strcmp(op,"*")){printf("%s\n",utiny_bigint_to_decimal(utiny_bigint_mul(x,y)));}
    else if(!strcmp(op,"//")){void*q,*r;if(utiny_bigint_floor_div_mod(x,y,&q,&r)){printf("%s %s\n",utiny_bigint_to_decimal(q),utiny_bigint_to_decimal(r));}else{printf("DIV0\n");}}
    else if(!strcmp(op,"cmp")){printf("%d\n",utiny_bigint_cmp(x,y));}
}
int main(void){
    binop("123456789012345678901234567890","987654321987654321","+");
    binop("123456789012345678901234567890","987654321987654321","-");
    binop("123456789012345678901234567890","987654321987654321","*");
    binop("123456789012345678901234567890","987654321987654321","//");
    binop("-987654321098765432109876543210","987654321987654321","//");
    binop("18446744073709551615","987654321987654321","//");
    binop("-9223372036854775808","-123456789123456789","//");
    binop("1000000000000000000000000000000000000000","-123456789123456789","//");
    binop("4294967296","4294967295","*");
    binop("7","0","//");
    binop("-42","7","cmp");
    binop("-42","-42","cmp");
    binop("999999999999999999999999","1","+");
    return 0;
}
"#;
    fs::write(&c_path, driver_c).expect("write driver c");
    let poly_c = p.0.join("rt_poly.c");
    fs::write(&poly_c, utiny_backend::runtime::RT_POLY_C_SOURCE).expect("write rt_poly");

    // Compile driver + rt_poly into one binary.
    let status = Command::new(driver.cc_path())
        .args(["-std=c11", "-O1"])
        // ELF hosts need libm for rt_poly's fmod/pow; Darwin folds it into
        // libSystem where the flag resolves to a stub.
        .arg("-lm")
        .arg(&c_path)
        .arg(&poly_c)
        .arg("-o")
        .arg(&bin_path)
        .env_clear()
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .env("SOURCE_DATE_EPOCH", "0")
        // Same environment shape as the backend driver's `std_command()`
        // (crates/utiny-backend/src/driver/process.rs): the sanitized env
        // keeps the parent PATH so the cc driver can locate its internal
        // tools (`ld` et al.). Without PATH clang dies on Linux with
        // `posix_spawn failed: No such file or directory`.
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .output()
        .expect("compile bigint driver");
    assert!(
        status.status.success(),
        "bigint driver compile failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let run = Command::new(&bin_path).output().expect("run bigint driver");
    let actual = String::from_utf8_lossy(&run.stdout).into_owned();

    // Expected table (Python arbitrary-precision oracle, floor semantics).
    let expected = "\
123456789013333333223222222211
123456789011358024579246913569
121932631246761163237311385323609205901126352690
124999998748 432099904777777782
-999999999101 987653423222222211
18 668966277931773837
74 -87569641718973422
-8100000065610000605152 -122777928122776928
18446744069414584320
DIV0
-1
0
1000000000000000000000000
";
    assert_eq!(actual, expected, "DetBigInt C arithmetic oracle mismatch");
}
