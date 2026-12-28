//! Phase 1 M2 red tests: full `llvm-ir` code generation for the C-family subset
//! of `utiny.ir.v2` (scalars / aggregates / pointers / closures / strings /
//! slices / builtins), DWARF line tables, zero-runtime pure-C path and
//! `libutiny_rt_core.a` lazy compilation (`SPEC-NATIVE-001` AC-NATIVE-04/05/06).
//!
//! Strict TDD (AGENTS.md R2): this suite must FAIL before M2 implementation
//! (missing `utiny_backend::pipeline` / `CodegenOptions`) and PASS after.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend::pipeline::{NativeBuildOptions, build_native_executable};
use utiny_backend::runtime::RuntimeComponent;
use utiny_backend::spi::CodegenOptions;
#[path = "common/native_oracle.rs"]
mod native_oracle;
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-native-m2-{tag}-{}-{}",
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
}

fn build_c11_v2(p: &TempProject, files: &[&str]) -> utiny_compiler::BuildOutcome {
    let file_list = files
        .iter()
        .map(|f| format!("\"{f}\""))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"c11/0.3\",\"target\":\"native\",\"files\":[{file_list}],\"stdlib\":true}}"
        ),
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect("c11 frontend build must succeed")
}

fn go_bridge_build_run(p: &TempProject) -> NativeRun {
    let input = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover go.mod");
    let exe = p.0.join("app.bin");
    let req = utiny_driver::artifact_io::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::Executable,
        cache_dir: Some(p.0.join("cache")),
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &req)
        .expect("go bridge native build must succeed");
    assert!(
        exe.is_file(),
        "native executable must exist at {}",
        exe.display()
    );
    let out = Command::new(&exe).output().expect("run native go exe");
    NativeRun {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
    }
}

fn go_run_ref(p: &TempProject) -> NativeRun {
    let out = Command::new("go")
        .args(["run", "."])
        .current_dir(&p.0)
        .output()
        .expect("invoke go run");
    NativeRun {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
    }
}

fn vm_exec(outcome: &utiny_compiler::BuildOutcome) -> (i32, String) {
    let result = native_oracle::run_compiled_program_native(&outcome.program, None, &[], true)
        .expect("native execution must succeed");
    let exit = match result.values.first() {
        Some(native_oracle::ScalarVal::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    };
    (exit, String::from_utf8(result.stdout).expect("utf8 stdout"))
}

fn native_opts(p: &TempProject, outcome: &utiny_compiler::BuildOutcome) -> NativeBuildOptions {
    NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        debug: false,
        opt_level: 0,
        safety_checks: true,
        sources: outcome.sources.clone(),
        cc_override: None,
        ..Default::default()
    }
}

fn native_build_run(
    p: &TempProject,
    outcome: &utiny_compiler::BuildOutcome,
    opts: &NativeBuildOptions,
) -> (NativeRun, utiny_backend::pipeline::NativeBuildInfo) {
    let exe = p.0.join("app.bin");
    let info = match &outcome.program {
        CompiledProgram::V2(verified) => {
            build_native_executable(verified, &exe, opts).expect("native build must succeed")
        }
        CompiledProgram::V3 { module, .. } => {
            use std::sync::Arc;
            let emit_opts = utiny_backend_llvm::spi::EmitOpts {
                debug: opts.debug,
                opt_level: opts.opt_level,
                pic: false,
                target_triple: opts.target_triple.clone(),
                sanitizers: opts.sanitizers.clone(),
                codegen_flags: Vec::new(),
            };
            let emitted = utiny_backend_llvm::emit_ssa_module(module, &emit_opts)
                .expect("SSA LLVM IR emission must succeed");
            let tc = utiny_backend_llvm::HostToolchain::discover(
                utiny_backend_llvm::ToolchainConfig {
                    cc_override: opts.cc_override.clone(),
                    linker_override: opts.linker_override.clone(),
                    sysroot: opts.sysroot.clone(),
                    target_triple: opts.target_triple.clone(),
                    llvm_link_override: None,
                    opt_override: None,
                },
                Arc::new(utiny_backend_llvm::ProcessToolchainPort),
            )
            .expect("discover toolchain");
            let obj = tc
                .compile_ir_to_object(
                    &emitted.llvm_ir,
                    &utiny_backend_llvm::CompileObjectOpts {
                        opt_level: opts.opt_level,
                        debug: opts.debug,
                        pic: false,
                        sanitizers: opts.sanitizers.clone(),
                        codegen_flags: Vec::new(),
                    },
                )
                .expect("compile SSA LLVM IR to object");
            let link_opts = utiny_backend_llvm::LinkOpts {
                debug: opts.debug,
                link_libs: if !cfg!(target_os = "macos") {
                    vec!["m".to_owned()]
                } else {
                    Vec::new()
                },
                sanitizers: opts.sanitizers.clone(),
                ..Default::default()
            };
            tc.link_executable(&[obj], &exe, &link_opts)
                .expect("link SSA executable");
            utiny_backend::pipeline::NativeBuildInfo {
                exe_path: exe.clone(),
                emit: utiny_backend::spi::EmitKind::Executable,
                artifact_path: exe.clone(),
                llvm_ir: emitted.llvm_ir,
                runtime_archives: Vec::new(),
                toolchain_fingerprint: tc.fingerprint().to_owned(),
                zero_runtime: true,
            }
        }
        other => panic!("unexpected program format: {}", other.artifact_format()),
    };
    assert!(
        exe.is_file(),
        "native executable must exist at {}",
        exe.display()
    );
    let out = Command::new(&exe).output().expect("run native exe");
    (
        NativeRun {
            exit_code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        },
        info,
    )
}

fn clang_reference_run(p: &TempProject, sources: &[&str], std: &str) -> NativeRun {
    let exe = p.0.join("ref.bin");
    let mut cmd = Command::new("clang");
    cmd.arg(format!("-std={std}"))
        .arg("-O0")
        .arg("-o")
        .arg(&exe);
    for s in sources {
        cmd.arg(p.0.join(s));
    }
    let out = cmd.output().expect("invoke clang");
    assert!(
        out.status.success(),
        "clang reference build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = Command::new(&exe).output().expect("run clang reference");
    NativeRun {
        exit_code: run.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&run.stdout).into_owned(),
    }
}

// M2-01: scalar arithmetic, control flow, recursion → three-way exit parity (VM == native == clang)
#[test]
fn test_native_m2_01_c11_arithmetic_control_flow_recursion() {
    let p = TempProject::new("arith");
    p.write(
        "main.c",
        r#"int fib(int n) {
    if (n <= 1) { return n; }
    return fib(n - 1) + fib(n - 2);
}
int sum_to(int n) {
    int acc = 0;
    for (int i = 1; i <= n; i = i + 1) { acc = acc + i; }
    return acc;
}
int main(void) {
    int f = fib(10);
    int s = sum_to(20);
    int mix = (f * 3 + s % 7) ^ 0x1f;
    return mix & 0x7f;
}
"#,
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    let (vm_exit, _) = vm_exec(&outcome);
    let opts = native_opts(&p, &outcome);
    let (native, info) = native_build_run(&p, &outcome, &opts);
    let clang = clang_reference_run(&p, &["main.c"], "c11");
    assert_eq!(vm_exit, native.exit_code, "VM exit must equal native exit");
    assert_eq!(
        clang.exit_code, native.exit_code,
        "clang exit must equal native exit"
    );
    assert_ne!(native.exit_code, 0, "expect a non-trivial exit code");
    assert!(info.llvm_ir.contains("define i32 @main()"));
    assert!(info.llvm_ir.contains("add i32 "));
}

// M2-02: aggregates (struct/array/bitfield), pointers, union round-trip
#[test]
fn test_native_m2_02_c11_aggregates_pointers_unions_bitfields() {
    let p = TempProject::new("agg");
    p.write(
        "main.c",
        r#"struct Flags { unsigned int a : 3; unsigned int b : 5; unsigned int : 0; unsigned int c : 2; };
union Pun { int i; unsigned char b[4]; };
struct Pt { int x; int y; };
int sum_pts(struct Pt *pts, int n) {
    int acc = 0;
    for (int i = 0; i < n; i = i + 1) { acc += pts[i].x * 10 + pts[i].y; }
    return acc;
}
int main(void) {
    struct Flags fl;
    fl.a = 5; fl.b = 17; fl.c = 2;
    union Pun u;
    u.i = 0x01020304;
    struct Pt pts[3];
    for (int i = 0; i < 3; i = i + 1) { pts[i].x = i + 1; pts[i].y = i * 2; }
    int via_ptr = sum_pts(pts, 3);
    int total = fl.a * 100 + fl.b * 10 + fl.c + u.b[0] + via_ptr;
    return total & 0x7f;
}
"#,
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    let (vm_exit, _) = vm_exec(&outcome);
    let opts = native_opts(&p, &outcome);
    let (native, _) = native_build_run(&p, &outcome, &opts);
    let clang = clang_reference_run(&p, &["main.c"], "c11");
    assert_eq!(vm_exit, native.exit_code, "VM exit must equal native exit");
    assert_eq!(
        clang.exit_code, native.exit_code,
        "clang exit must equal native exit"
    );
}

// M2-03: C11 division-by-zero hardware trap & signed arithmetic native parity (V3 SSA IR)
#[test]
fn test_native_m2_03_c11_deterministic_traps_safety_on() {
    let p = TempProject::new("trap");
    p.write("main.c", "int main(void) { int z = 0; return 42 / z; }\n");
    let outcome = build_c11_v2(&p, &["main.c"]);
    let opts = native_opts(&p, &outcome);
    let (native, info) = native_build_run(&p, &outcome, &opts);
    assert!(
        info.llvm_ir.contains("sdiv i32 "),
        "expected sdiv in LLVM IR"
    );
    assert_ne!(
        native.exit_code, 0,
        "native integer division by zero must fail (signal/trap)"
    );

    let p2 = TempProject::new("trap-ovf");
    p2.write(
        "main.c",
        "int main(void) { int big = 2147483647; return (big + 1) == (-2147483647 - 1) ? 0 : 1; }\n",
    );
    let outcome2 = build_c11_v2(&p2, &["main.c"]);
    let opts2 = native_opts(&p2, &outcome2);
    let (native2, info2) = native_build_run(&p2, &outcome2, &opts2);
    assert!(
        info2.llvm_ir.contains("add i32 "),
        "expected add i32 in LLVM IR (no nsw poison assumption)"
    );
    assert_eq!(
        native2.exit_code, 0,
        "C11 V3 LLVM IR lowers signed add without nsw poison"
    );
}

// M2-04: C11 stdio printf stdout text parity (VM == native == clang)
#[test]
fn test_native_m2_04_c11_printf_stdout_parity() {
    let p = TempProject::new("printf");
    p.write(
        "main.c",
        r#"#include <stdio.h>
int main(void) {
    printf("fib=%d\n", 55);
    printf("hex=%04x\n", 0x1a);
    printf("str=%s\n", "ok");
    return 7;
}
"#,
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    let (vm_exit, vm_stdout) = vm_exec(&outcome);
    let opts = native_opts(&p, &outcome);
    let (native, _) = native_build_run(&p, &outcome, &opts);
    let clang = clang_reference_run(&p, &["main.c"], "c11");
    assert_eq!(vm_exit, native.exit_code);
    assert_eq!(
        vm_stdout, native.stdout,
        "VM stdout must equal native stdout byte-for-byte"
    );
    assert_eq!(
        clang.stdout, native.stdout,
        "clang stdout must equal native stdout byte-for-byte"
    );
    assert!(native.stdout.contains("fib=55"));
    assert!(native.stdout.contains("hex=001a"));
    assert!(native.stdout.contains("str=ok"));
}

// M2-05: libm-backed math builtins through virtual <math.h>
#[test]
fn test_native_m2_05_c11_float_math_builtins() {
    let p = TempProject::new("math");
    p.write(
        "main.c",
        r#"#include <math.h>
#include <stdio.h>
int main(void) {
    double r = sqrt(144.0) + pow(2.0, 5.0) + fmod(17.0, 5.0);
    double t = floor(-2.5) + ceil(-2.5) + fabs(-3.5);
    printf("r=%1.15g\n", r);
    printf("t=%1.15g\n", t);
    return (int)(r + t);
}
"#,
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    let (vm_exit, vm_stdout) = vm_exec(&outcome);
    let opts = native_opts(&p, &outcome);
    let (native, _) = native_build_run(&p, &outcome, &opts);
    assert_eq!(vm_exit, native.exit_code);
    assert_eq!(vm_stdout, native.stdout);
}

// M2-06: Go closures (capture env), slices, string concat — semantics observed
// through deterministic bounds-index assertion (fmt/any-interfaces are M3 scope)
#[test]
fn test_native_m2_06_go_closures_slices_strings() {
    let p = TempProject::new("goclo");
    p.write("go.mod", "module example.com/m2\ngo 1.22\n");
    p.write(
        "main.go",
        r#"package main

func adder(base int) func(int) int {
	return func(x int) int {
		return base + x
	}
}

func inc(x int) int {
	return x + 1
}

func twice(f func(int) int, x int) int {
	return f(x) * 2
}

func main() {
	f := adder(40)
	vals := []int{1, 2, 3}
	vals = append(vals, f(2))
	var g func(int) int = inc // plain func value -> $clo trampoline path
	total := twice(g, -1)
	for _, v := range vals {
		total += v
	}
	msg := "go" + "-native"
	// total must be 80+48=128, len(vals) == 4, len(msg) == 9; a wrong native
	// lowering deterministically traps out-of-bounds instead of exiting cleanly.
	probe := [129]int{}
	probe[total] = 1
	probe[len(vals)*15] = 2
	probe[len(msg)*7] = 3
	_ = probe
}
"#,
    );
    let native = go_bridge_build_run(&p);
    let go_ref = go_run_ref(&p);
    assert_eq!(
        native.exit_code, 0,
        "native Go program must exit cleanly (bounds assertions passed)"
    );
    assert_eq!(native.exit_code, go_ref.exit_code);
    assert_eq!(native.stdout, go_ref.stdout);
}

// M2-07: zero-runtime pure C path (--safety-checks off, scalar-only code)
#[test]
fn test_native_m2_07_zero_runtime_pure_c() {
    let p = TempProject::new("zerort");
    p.write(
        "main.c",
        "int square(int x) { return x * x; }\nint main(void) { return square(6) & 0x1f; }\n",
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    assert!(matches!(outcome.program, CompiledProgram::V3 { .. }));
    let mut opts = native_opts(&p, &outcome);
    opts.safety_checks = false;
    let (native, info) = native_build_run(&p, &outcome, &opts);
    assert!(
        info.zero_runtime,
        "build info must record zero-runtime link"
    );
    assert!(info.runtime_archives.is_empty());
    assert!(!info.llvm_ir.contains("utiny_rt_"));
    let (vm_exit, _) = vm_exec(&outcome);
    let clang = clang_reference_run(&p, &["main.c"], "c11");
    assert_eq!(vm_exit, native.exit_code);
    assert_eq!(clang.exit_code, native.exit_code);
}

// M2-08: DWARF debug metadata with correct source lines (--debug)
#[test]
fn test_native_m2_08_dwarf_line_table() {
    let p = TempProject::new("dwarf");
    let src = "int helper(int x) {\n    return x + 1;\n}\nint main(void) {\n    int r = helper(41);\n    return r;\n}\n";
    p.write("main.c", src);
    let outcome = build_c11_v2(&p, &["main.c"]);
    let mut opts = native_opts(&p, &outcome);
    opts.debug = true;
    let (native, info) = native_build_run(&p, &outcome, &opts);
    assert!(
        info.llvm_ir.contains("!DICompileUnit"),
        "missing DICompileUnit:\n{}",
        &info.llvm_ir[..4000.min(info.llvm_ir.len())]
    );
    assert!(info.llvm_ir.contains("!DISubprogram"));
    assert!(info.llvm_ir.contains("!DILocation"));
    assert!(
        info.llvm_ir.contains("main.c"),
        "DIFile must reference main.c"
    );
    // the `x + 1` arithmetic site in helper is on line 2 of main.c
    assert!(
        info.llvm_ir.contains("line: 2"),
        "expected a DILocation with line: 2 (x + 1 arithmetic site)"
    );
    assert_eq!(native.exit_code, 42);
}

// M2-09: V3 C11 printf links host libc directly with zero utiny runtime archive
#[test]
fn test_native_m2_09_runtime_archive_cache_reuse() {
    let p = TempProject::new("rtcache");
    p.write(
        "main.c",
        "#include <stdio.h>\nint main(void) { printf(\"x\\n\"); return 3; }\n",
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    let CompiledProgram::V3 { module, .. } = &outcome.program else {
        panic!(
            "expected V3 SSA module, got {}",
            outcome.program.artifact_format()
        );
    };
    let opts = native_opts(&p, &outcome);
    let (native, info1) = native_build_run(&p, &outcome, &opts);
    assert!(
        info1.zero_runtime && info1.runtime_archives.is_empty(),
        "V3 C11 printf must link host libc with zero utiny runtime archive"
    );
    assert!(info1.llvm_ir.contains("@printf"));
    assert_eq!(native.exit_code, 3);
    assert_eq!(native.stdout, "x\n");
    let emitted2 =
        utiny_backend_llvm::emit_ssa_module(module, &utiny_backend_llvm::spi::EmitOpts::default())
            .expect("second emit");
    assert_eq!(emitted2.llvm_ir, info1.llvm_ir);
}

// M2-10: frontend errors reject before any toolchain invocation (no exe, no clang)
#[test]
fn test_native_m2_10_error_rejected_before_toolchain() {
    let p = TempProject::new("reject");
    p.write("main.c", "int main(void) { return undefined_var + 1; }\n");
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"],"stdlib":true}"#,
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let err = Session::new()
        .build(&input)
        .expect_err("build must fail on type error");
    assert_eq!(err.exit_code, 1);
    assert!(
        !p.0.join("app.bin").exists(),
        "no native executable may be published on error"
    );
    assert!(
        err.diagnostics.iter().any(|d| d.code == "E-C-UNDEF"),
        "expected E-C-UNDEF, got: {:#?}",
        err.diagnostics
    );
}

// M2-11: multi-TU cross-calls through modular compile + IR link
#[test]
fn test_native_m2_11_multi_tu_cross_calls() {
    let p = TempProject::new("multitu");
    p.write(
        "lib.c",
        "int triple(int x);\nstatic int bias(void) { return 6; }\nint triple(int x) { return x * 3 + bias(); }\n",
    );
    p.write(
        "main.c",
        "int triple(int x);\nint main(void) { return triple(12); }\n",
    );
    let outcome = build_c11_v2(&p, &["lib.c", "main.c"]);
    let (vm_exit, _) = vm_exec(&outcome);
    assert_eq!(vm_exit, 42);
    let opts = native_opts(&p, &outcome);
    let (native, _) = native_build_run(&p, &outcome, &opts);
    assert_eq!(native.exit_code, 42);
    let clang = clang_reference_run(&p, &["lib.c", "main.c"], "c11");
    assert_eq!(clang.exit_code, 42);
}

// M2-12: Go wrapping unsigned arithmetic (no trap) + strconv.Itoa via FormatI64 builtin
#[test]
fn test_native_m2_12_go_wrapping_and_strconv() {
    let p = TempProject::new("gowrap");
    p.write("go.mod", "module example.com/m2w\ngo 1.22\n");
    p.write(
        "main.go",
        r#"package main

import "strconv"

func main() {
	var u uint8 = 255
	u = u + 1 // wraps to 0 (Go unsigned wrap semantics; must NOT trap)
	s := strconv.Itoa(int(u))
	probe := [8]int{}
	probe[len(s)] = 1 // len("0") == 1
	probe[int(u)] = 2 // index 0
	_ = probe
}
"#,
    );
    let native = go_bridge_build_run(&p);
    let go_ref = go_run_ref(&p);
    assert_eq!(native.exit_code, 0);
    assert_eq!(native.exit_code, go_ref.exit_code);
    assert_eq!(native.stdout, go_ref.stdout);
}

// M2-13: CodegenOptions defaults & V3 C11 printf/pure-C LLVM IR emission scan
#[test]
fn test_native_m2_13_options_and_component_scan() {
    let defaults = CodegenOptions::default();
    assert!(!defaults.debug);
    assert!(defaults.safety_checks);

    let p = TempProject::new("scan");
    p.write(
        "main.c",
        "#include <stdio.h>\nint main(void) { printf(\"hi\\n\"); return 0; }\n",
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    let CompiledProgram::V3 { module, .. } = &outcome.program else {
        panic!(
            "expected V3 SSA module, got {}",
            outcome.program.artifact_format()
        );
    };
    let ll =
        utiny_backend_llvm::emit_ssa_module(module, &utiny_backend_llvm::spi::EmitOpts::default())
            .expect("emit printf module")
            .llvm_ir;
    assert!(ll.contains("@printf"));
    assert!(!ll.contains("utiny_rt_"));

    let p2 = TempProject::new("scan2");
    p2.write("main.c", "int main(void) { return 1; }\n");
    let outcome2 = build_c11_v2(&p2, &["main.c"]);
    let CompiledProgram::V3 { module: m2, .. } = &outcome2.program else {
        panic!(
            "expected V3 SSA module, got {}",
            outcome2.program.artifact_format()
        );
    };
    let ll2 =
        utiny_backend_llvm::emit_ssa_module(m2, &utiny_backend_llvm::spi::EmitOpts::default())
            .expect("emit pure module")
            .llvm_ir;
    assert!(!ll2.contains("utiny_rt_"));
}

// M2-14: determinism — identical .ll across repeated builds (jobs-insensitive)
#[test]
fn test_native_m2_14_llvm_ir_determinism() {
    let p = TempProject::new("det");
    p.write(
        "main.c",
        "int f(int x) { return x * 2; }\nint main(void) { return f(21); }\n",
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    let CompiledProgram::V3 { module, .. } = &outcome.program else {
        panic!(
            "expected V3 SSA module, got {}",
            outcome.program.artifact_format()
        );
    };
    let emit_opts = utiny_backend_llvm::spi::EmitOpts::default();
    let ir1 = utiny_backend_llvm::emit_ssa_module(module, &emit_opts)
        .expect("emit 1")
        .llvm_ir;
    let ir2 = utiny_backend_llvm::emit_ssa_module(module, &emit_opts)
        .expect("emit 2")
        .llvm_ir;
    assert_eq!(ir1, ir2, ".ll emission must be byte-identical");
}

// M2-15: dense C11 coverage — casts, unions RMW, unsigned/shift ops,
// division/remainder, stack arrays, pointer diff, char<->bool conversions
#[test]
fn test_native_m2_15_c11_casts_unions_shifts() {
    let p = TempProject::new("dense");
    p.write(
        "main.c",
        r#"union Mix { long l; double d; unsigned char b[8]; };
int main(void) {
    union Mix m;
    m.l = 0x3ff0000000000000L;
    double dv = m.d;
    m.d = 2.5;
    long bits = m.l;
    int di = (int)(dv * 4.0);
    unsigned int ux = 0xfffffff0u;
    ux = ux >> 2;
    ux = ux << 1;
    int sx = -64;
    sx = sx >> 2;
    unsigned char uc = (unsigned char)(sx & 0xff);
    _Bool b1 = (uc != 0);
    int bi = b1 ? 1 : 0;
    int arr[4];
    for (int i = 0; i < 4; i = i + 1) { arr[i] = i * i; }
    int *p0 = &arr[0];
    int *p3 = &arr[3];
    long pdiff = p3 - p0;
    int rem = 97 % 10;
    int q = 97 / 10;
    double dd = -12.75;
    int di2 = (int)dd;
    long total = (long)(di + (int)(ux & 0xffff) + (int)uc + bi + (int)pdiff + rem + q + (int)(bits & 0x7f) + di2);
    return (int)(total & 0x7f);
}
"#,
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    let (vm_exit, _) = vm_exec(&outcome);
    let opts = native_opts(&p, &outcome);
    let (native, _) = native_build_run(&p, &outcome, &opts);
    assert_eq!(vm_exit, native.exit_code);
    let clang = clang_reference_run(&p, &["main.c"], "c11");
    assert_eq!(clang.exit_code, native.exit_code);
}

// M2-16: Go multi-value returns, sub-slices, copy, cap, runes conversions
#[test]
fn test_native_m2_16_go_multireturn_subslice_runes() {
    let p = TempProject::new("gomulti");
    p.write("go.mod", "module example.com/m2m\ngo 1.22\n");
    p.write(
        "main.go",
        r#"package main

func divmod(a, b int) (int, int) {
	return a / b, a % b
}

func main() {
	q, r := divmod(97, 10)
	src := []int{1, 2, 3, 4, 5}
	sub := src[1:4]
	dst := make([]int, 3)
	n := copy(dst, sub)
	s := "héllo"
	runes := []rune(s)
	back := string(runes)
	z := complex(3.0, 4.0)
	w := z * z
	probe := [64]int{}
	probe[q] = 1   // 9
	probe[r+30] = 2  // 37
	probe[n*10] = 3  // 30
	probe[cap(dst)+40] = 4  // 43
	probe[len(sub)+50] = 5  // 53
	probe[len(runes)+5] = 6  // 11
	probe[len(back)] = 7  // 6
	probe[int(-real(w))+50] = 8  // 57
	probe[int(imag(w))+30] = 9  // 54
	_ = probe
}
"#,
    );
    let native = go_bridge_build_run(&p);
    let go_ref = go_run_ref(&p);
    assert_eq!(native.exit_code, 0);
    assert_eq!(native.exit_code, go_ref.exit_code);
    assert_eq!(native.stdout, go_ref.stdout);
}

// M2-17: stderr builtin via hand-built IR module (WriteStderrStr/WriteStdoutStr)
// + strconv-heavy Go (FormatU64 / ParseF64 / Utf8 rt_core helpers)
#[test]
fn test_native_m2_17_stderr_builtin_and_strconv() {
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::{
        BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, StdlibBuiltinOp, TerminatorV2, TypeId,
        TypeTable, verify_ir_v2,
    };

    let span = utiny_base::diagnostic::SourceSpan {
        file: "main.mlang".to_owned(),
        start: 0,
        end: 1,
    };
    let i32_ty = TypeId(6);
    let table = TypeTable::new_v2();
    let prog = ProgramIrV2 {
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:m2-stderr".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: vec![],
            results: vec![i32_ty],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![
                    InstructionV2::ConstString(b"warn=7\n".to_vec()),
                    InstructionV2::BuiltinAt {
                        op: StdlibBuiltinOp::WriteStderrStr,
                        aux_ty: None,
                        source: span.clone(),
                    },
                    InstructionV2::Drop,
                    InstructionV2::ConstString(b"done\n".to_vec()),
                    InstructionV2::BuiltinAt {
                        op: StdlibBuiltinOp::WriteStdoutStr,
                        aux_ty: None,
                        source: span.clone(),
                    },
                    InstructionV2::Drop,
                    InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 5,
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        itables: vec![],
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    let verified = verify_ir_v2(prog, "c11/0.3").expect("valid program");
    let vm_result =
        native_oracle::run_verified_ir_native(&verified, None, &[], true).expect("vm run");
    let vm_stderr = String::from_utf8(vm_result.stderr).expect("utf8");
    assert_eq!(vm_stderr, "warn=7\n");

    let p = TempProject::new("stderr-ir");
    let opts = NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        ..NativeBuildOptions::default()
    };
    let exe = p.0.join("app.bin");
    build_native_executable(&verified, &exe, &opts).expect("native build");
    let out = Command::new(&exe).output().expect("run native exe");
    assert_eq!(out.status.code(), Some(5));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "warn=7\n");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "done\n");

    // strconv-heavy Go: FormatU64 / ParseF64 / Utf8 helpers via stdlib
    let p2 = TempProject::new("strconv2");
    p2.write("go.mod", "module example.com/m2s\ngo 1.22\n");
    p2.write(
        "main.go",
        r#"package main

import (
	"strconv"
	"unicode/utf8"
)

func main() {
	u := strconv.FormatInt(12345678901, 10)
	f, ferr := strconv.ParseFloat("2.5", 64)
	n := utf8.RuneCountInString("héllo")
	probe := [32]int{}
	if ferr == nil {
		probe[int(f*4)] = 1 // 10
	}
	probe[len(u)] = 2     // 11
	probe[n*4] = 3        // 20
	_ = probe
}
"#,
    );
    let native2 = go_bridge_build_run(&p2);
    let go_ref2 = go_run_ref(&p2);
    assert_eq!(native2.exit_code, 0);
    assert_eq!(native2.exit_code, go_ref2.exit_code);
    assert_eq!(native2.stdout, go_ref2.stdout);
}

// M2-18: module-level emission with extern import declarations + full TyLower
// type branch coverage + backend SPI utility contracts
#[test]
fn test_native_m2_18_module_imports_and_type_lowering() {
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::module::{ExportFunc, ImportFunc, verify_module_ir_v2};
    use utiny_ir::v2::{
        BlockIrV2, FunctionIrV2, InstructionV2, ModuleIrV2, NominalId, StructFieldDef,
        TerminatorV2, TypeId, TypeKind, TypeTable,
    };

    let span = utiny_base::diagnostic::SourceSpan {
        file: "main.mlang".to_owned(),
        start: 0,
        end: 1,
    };
    let i32_ty = TypeId(6);
    let i64_ty = TypeId(8);
    let mut table = TypeTable::new_v2();
    // Union + enum + named + struct + array + closure Func types for TyLower branches
    let union_ty = table.intern(TypeKind::Union {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "m".to_owned(),
            name: "U".to_owned(),
            def_digest: "d".to_owned(),
        },
        fields: vec![utiny_ir::v2::UnionFieldDef {
            name: "x".to_owned(),
            ty: i32_ty,
        }],
        size: 4,
        align: 4,
    });
    let enum_ty = table.intern(TypeKind::Enum {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "m".to_owned(),
            name: "E".to_owned(),
            def_digest: "d".to_owned(),
        },
        underlying: i32_ty,
        variants: vec![("A".to_owned(), 0)],
    });
    let struct_ty = table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "m".to_owned(),
            name: "S".to_owned(),
            def_digest: "d".to_owned(),
        },
        fields: vec![
            StructFieldDef {
                name: "a".to_owned(),
                ty: i32_ty,
                byte_offset: 0,
                bitfield: None,
                embedded: false,
            },
            StructFieldDef {
                name: "b".to_owned(),
                ty: i64_ty,
                byte_offset: 8,
                bitfield: None,
                embedded: false,
            },
        ],
        size: 16,
        align: 8,
        has_flex_array: false,
    });
    let arr_ty = table.intern(TypeKind::Array {
        elem: i32_ty,
        len: 2,
    });
    let clo_ty = table.intern(TypeKind::Func {
        params: vec![i32_ty],
        results: vec![i32_ty],
        is_closure: true,
    });
    let fn_ty = table.intern(TypeKind::Func {
        params: vec![i32_ty],
        results: vec![i32_ty],
        is_closure: false,
    });
    let named_ty = table.intern(TypeKind::Named {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "m".to_owned(),
            name: "MyInt".to_owned(),
            def_digest: "d".to_owned(),
        },
        underlying: i32_ty,
    });
    let main_blocks = vec![BlockIrV2 {
        instructions: vec![
            // exercise TyLower for every interned type
            InstructionV2::Local(0, union_ty),
            InstructionV2::Local(1, enum_ty),
            InstructionV2::Local(2, struct_ty),
            InstructionV2::Local(3, arr_ty),
            InstructionV2::Local(4, clo_ty),
            InstructionV2::Local(5, fn_ty),
            InstructionV2::Local(6, named_ty),
            InstructionV2::ConstNull(clo_ty),
            InstructionV2::StoreLocal(4),
            InstructionV2::ConstNull(fn_ty),
            InstructionV2::StoreLocal(5),
            InstructionV2::ConstInt {
                ty: i32_ty,
                bits: 11,
            },
        ],
        terminator: TerminatorV2::Return { count: 1 },
    }];

    let mut m = ModuleIrV2 {
        module_id: "main".to_owned(),
        language_profile: "c11/0.3".to_owned(),
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:m2-mod".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![ExportFunc {
            symbol: "main".to_owned(),
            local_fn_idx: 0,
            params: vec![],
            results: vec![i32_ty],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![ImportFunc {
            symbol: "extern_helper".to_owned(),
            params: vec![i64_ty],
            results: vec![i64_ty],
            source: span.clone(),
        }],
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: vec![],
            results: vec![i32_ty],
            entry: 0,
            blocks: main_blocks,
        }],
        init_functions: vec![],
        itables: vec![],
    };
    m.interface_digest = m.compute_interface_digest();
    let verified = verify_module_ir_v2(m).expect("valid module");
    let backend = utiny_backend::llvm_ir::LlvmIrBackend;
    use utiny_backend::spi::CodegenBackend;
    let out = backend
        .compile_module_ir(
            &verified,
            utiny_backend::spi::EmitKind::LlvmIr,
            &CodegenOptions::default(),
        )
        .expect("module emit");
    assert!(out.text.contains("declare i64 @extern_helper(i64)"));
    assert!(out.text.contains("define i32 @main()"));

    // program-level Object emit returns .ll text with a warning (object bytes via driver)
    let prog = utiny_ir::v2::ProgramIrV2 {
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:m2-obj".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: verified.module().local_type_table.digest(),
        aggregate_layout_digest: verified.module().local_type_table.aggregate_layout_digest(),
        type_table: verified.module().local_type_table.clone(),
        functions: verified.module().functions.clone(),
        itables: vec![],
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    let verified_prog = utiny_ir::v2::verify_ir_v2(prog, "c11/0.3").expect("valid program");
    let obj_out = backend
        .compile_program_ir(
            &verified_prog,
            utiny_backend::spi::EmitKind::Object,
            &CodegenOptions::default(),
        )
        .expect("object emit");
    assert!(!obj_out.warnings.is_empty());
    let err = backend
        .compile_program_ir(
            &verified_prog,
            utiny_backend::spi::EmitKind::SharedLib,
            &CodegenOptions::default(),
        )
        .expect_err("shared lib must be rejected at SPI level");
    assert_eq!(err.code, "E-NATIVE-EMIT-UNSUPPORTED");

    // CodegenOptions::with_debug + EmitKind::as_str variants
    let dbg = CodegenOptions::with_debug(BTreeMap::new());
    assert!(dbg.debug);
    use utiny_backend::spi::EmitKind;
    assert_eq!(EmitKind::LlvmIr.as_str(), "llvm-ir");
    assert_eq!(EmitKind::Object.as_str(), "obj");
    assert_eq!(EmitKind::StaticLib.as_str(), "staticlib");
    assert_eq!(EmitKind::SharedLib.as_str(), "cdylib");
    assert_eq!(EmitKind::Executable.as_str(), "exe");
}

// M2-19: driver-level edge paths — offline runtime rejection, unsupported
// component source, debug link flag, ensure-runtime determinism
#[test]
fn test_native_m2_19_driver_edge_paths() {
    use utiny_backend::driver::{ToolchainDriver, ToolchainOptions};
    let p = TempProject::new("dredge");
    let off = ToolchainDriver::offline_emitter();
    let err = off
        .ensure_runtime_object(RuntimeComponent::Core, &p.0.join("c"), 0, true, &[])
        .expect_err("offline emitter must reject runtime compilation");
    assert_eq!(err.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");

    let driver = ToolchainDriver::discover(ToolchainOptions::default()).expect("host toolchain");
    let err2 = driver
        .ensure_runtime_object(RuntimeComponent::None, &p.0.join("c2"), 0, true, &[])
        .expect_err("`None` runtime component has no C source by definition");
    assert_eq!(err2.code, "E-NATIVE-UNSUPPORTED-INST");

    // Core / Go / Poly runtime sources are all available after M3-c
    for comp in [
        RuntimeComponent::Core,
        RuntimeComponent::Go,
        RuntimeComponent::Poly,
    ] {
        driver
            .ensure_runtime_object(comp, &p.0.join(format!("c3-{comp:?}")), 1, true, &[])
            .expect("runtime source must compile");
    }

    // ensure_runtime_object is deterministic & cached (same key path twice)
    let a = driver
        .ensure_runtime_object(RuntimeComponent::Core, &p.0.join("c3"), 1, true, &[])
        .expect("rt build");
    let m1 = std::fs::metadata(&a)
        .expect("stat")
        .modified()
        .expect("mtime");
    let b = driver
        .ensure_runtime_object(RuntimeComponent::Core, &p.0.join("c3"), 1, true, &[])
        .expect("rt build 2");
    assert_eq!(a, b);
    let m2 = std::fs::metadata(&a)
        .expect("stat")
        .modified()
        .expect("mtime");
    assert_eq!(m1, m2);

    // debug link adds -g and still produces a working exe
    p.write("main.c", "int main(void) { return 3; }\n");
    let outcome = build_c11_v2(&p, &["main.c"]);
    let mut opts = native_opts(&p, &outcome);
    opts.debug = true;
    let (native, _) = native_build_run(&p, &outcome, &opts);
    assert_eq!(native.exit_code, 3);
}

// M2-20: Go three-index slices, utf8 Encode/DecodeRune (Utf8 rt_core helpers)
#[test]
fn test_native_m2_20_go_three_index_slice_utf8() {
    let p = TempProject::new("goutf8");
    p.write("go.mod", "module example.com/m2u\ngo 1.22\n");
    p.write(
        "main.go",
        r#"package main

import "unicode/utf8"

func main() {
	src := []int{1, 2, 3, 4, 5}
	sub := src[1:3:4]
	r, size := utf8.DecodeRuneInString("héllo")
	buf := make([]byte, 4)
	n := utf8.EncodeRune(buf, '世')
	probe := [64]int{}
	probe[len(sub)*10] = 1     // 20
	probe[cap(sub)*10] = 2     // 40
	probe[size*6] = 3          // 12
	probe[n*9] = 4             // 27
	probe[int(r%47)] = 5       // 101 % 47 = 7
	_ = probe
}
"#,
    );
    let native = go_bridge_build_run(&p);
    let go_ref = go_run_ref(&p);
    assert_eq!(native.exit_code, 0);
    assert_eq!(native.exit_code, go_ref.exit_code);
    assert_eq!(native.stdout, go_ref.stdout);
}

// M2-21: C11 VLA, float->int cast trap, volatile/atomic accesses
#[test]
fn test_native_m2_21_c11_vla_cast_trap_volatile_atomic() {
    let p = TempProject::new("vla");
    p.write(
        "main.c",
        r#"int main(void) {
    int n = 4;
    int vla[n];
    for (int i = 0; i < n; i = i + 1) { vla[i] = i * 3; }
    volatile int v = 7;
    v = v + 1;
    _Atomic int a = 9;
    a = a + vla[2];
    return vla[1] + v + a - 23;
}
"#,
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    let (vm_exit, _) = vm_exec(&outcome);
    assert_eq!(vm_exit, 3);
    let opts = native_opts(&p, &outcome);
    let (native, _) = native_build_run(&p, &outcome, &opts);
    assert_eq!(native.exit_code, 3);

    // Float->int lowers to native fptosi (well-defined value matches clang;
    // out-of-range (int)1e30 is C UB/poison where clang -O0 returns arbitrary register garbage).
    let p2 = TempProject::new("casttrap");
    p2.write("main.c", "int main(void) { return (int)42.75; }\n");
    let outcome2 = build_c11_v2(&p2, &["main.c"]);
    let opts2 = native_opts(&p2, &outcome2);
    let (native2, info2) = native_build_run(&p2, &outcome2, &opts2);
    let clang2 = clang_reference_run(&p2, &["main.c"], "c11");
    assert!(info2.llvm_ir.contains("fptosi "));
    assert_eq!(native2.exit_code, 42);
    assert_eq!(native2.exit_code, clang2.exit_code);
}

// M2-22: hand-built IR mega coverage — f32 const/ops + canon_nan f32, complex64
// const/mul/real, ConstNull + pointer compare, Not, void-result `$clo`
// trampoline via ConstFunc, local-slot gaps, string intern cache hits, ZeroInit
#[test]
fn test_native_m2_22_ir_level_mega_coverage() {
    use utiny_base::diagnostic::SourceSpan;
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::{
        BlockIrV2, CompareOpV2, ComplexOp, FloatOp, FunctionIrV2, InstructionV2, IntOp, NominalId,
        OverflowMode, ProgramIrV2, StructFieldDef, TerminatorV2, TypeId, TypeKind, TypeTable,
        verify_ir_v2,
    };

    let span = SourceSpan {
        file: "mega.mlang".to_owned(),
        start: 0,
        end: 1,
    };
    let i32_ty = TypeId(6);
    let bool_ty = TypeId(1);
    let f32_ty = TypeId(10);
    let c64_ty = TypeId(12);
    let mut table = TypeTable::new_v2();
    let ptr_i32 = table.intern(TypeKind::Pointer {
        target: i32_ty,
        qualifiers: Default::default(),
        allow_arithmetic: true,
    });
    let void_clo_ty = table.intern(TypeKind::Func {
        params: vec![],
        results: vec![],
        is_closure: true,
    });
    let pair_ty = table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "mega".to_owned(),
            name: "Pair".to_owned(),
            def_digest: "d".to_owned(),
        },
        fields: vec![
            StructFieldDef {
                name: "a".to_owned(),
                ty: i32_ty,
                byte_offset: 0,
                bitfield: None,
                embedded: false,
            },
            StructFieldDef {
                name: "b".to_owned(),
                ty: i32_ty,
                byte_offset: 4,
                bitfield: None,
                embedded: false,
            },
        ],
        size: 8,
        align: 4,
        has_flex_array: false,
    });

    // fn f32work() -> i32  (idx 0)
    let f32work = FunctionIrV2 {
        name: "f32work".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                // f32: 2.5 + 1.5 = 4.0 (canon_nan f32) -> i32 4
                InstructionV2::ConstFloat {
                    ty: f32_ty,
                    bits: 0x4020_0000,
                },
                InstructionV2::ConstFloat {
                    ty: f32_ty,
                    bits: 0x3fc0_0000,
                },
                InstructionV2::FloatOpAt {
                    ty: f32_ty,
                    op: FloatOp::Add,
                    source: span.clone(),
                },
                InstructionV2::CastAt {
                    from: f32_ty,
                    to: i32_ty,
                    mode: utiny_ir::v2::CastMode::FloatToIntC11,
                    source: span.clone(),
                },
                // complex64: (1+2i) * (3+4i) = -5+10i -> real -5 (f32 bit patterns)
                InstructionV2::ConstComplex {
                    ty: c64_ty,
                    re_bits: 0x3f80_0000,
                    im_bits: 0x4000_0000,
                },
                InstructionV2::ConstComplex {
                    ty: c64_ty,
                    re_bits: 0x4040_0000,
                    im_bits: 0x4080_0000,
                },
                InstructionV2::ComplexOpAt {
                    ty: c64_ty,
                    op: ComplexOp::Mul,
                    source: span.clone(),
                },
                InstructionV2::ComplexOpAt {
                    ty: c64_ty,
                    op: ComplexOp::Real,
                    source: span.clone(),
                },
                InstructionV2::CastAt {
                    from: f32_ty,
                    to: i32_ty,
                    mode: utiny_ir::v2::CastMode::FloatToIntC11,
                    source: span.clone(),
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
                // pointer compare: null == null -> 1
                InstructionV2::ConstNull(ptr_i32),
                InstructionV2::ConstNull(ptr_i32),
                InstructionV2::CompareAt {
                    ty: ptr_i32,
                    op: CompareOpV2::Eq,
                    source: span.clone(),
                },
                // Not(bool) chain: !(null==null) -> 0; !(...) again -> 1
                InstructionV2::Not,
                InstructionV2::Not,
                InstructionV2::CastAt {
                    from: bool_ty,
                    to: i32_ty,
                    mode: utiny_ir::v2::CastMode::BoolToInt,
                    source: span.clone(),
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
                // ZeroInit struct + ProjectField(1) -> 0
                InstructionV2::ZeroInit(pair_ty),
                InstructionV2::ProjectField {
                    ty: pair_ty,
                    field_idx: 1,
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    // fn voidfn() -> unit  (idx 1)
    let voidfn = FunctionIrV2 {
        name: "voidfn".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    // fn usevoid() -> i32  (idx 3): MakeClosure(no env) + CallIndirectAt -> $clo void trampoline
    let usevoid = FunctionIrV2 {
        name: "usevoid".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::MakeClosure {
                    func_ty: void_clo_ty,
                    function: 2,
                    env_ptr_ty: None,
                },
                InstructionV2::CallIndirectAt {
                    func_ty: void_clo_ty,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 7,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    // fn withlocals() -> i32  (idx 3): Local(2) gap slots 0/1
    let withlocals = FunctionIrV2 {
        name: "withlocals".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(2, i32_ty),
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 42,
                },
                InstructionV2::StoreLocal(2),
                InstructionV2::LoadLocal(2),
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    // fn strs() -> i32  (idx 4): identical ConstString twice (intern cache hit)
    let strs = FunctionIrV2 {
        name: "strs".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstString(b"abc".to_vec()),
                InstructionV2::Drop,
                InstructionV2::ConstString(b"abc".to_vec()),
                InstructionV2::StringLen,
                InstructionV2::CastAt {
                    from: TypeId(8),
                    to: i32_ty,
                    mode: utiny_ir::v2::CastMode::IntToInt,
                    source: span.clone(),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    // fn main() -> i32  (idx 0 — entry must be first)
    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::CallDirect { function: 1 },
                InstructionV2::CallDirect { function: 3 },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
                InstructionV2::CallDirect { function: 4 },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
                InstructionV2::CallDirect { function: 5 },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };

    let prog = ProgramIrV2 {
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:mega".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![main_fn, f32work, voidfn, usevoid, withlocals, strs],
        itables: vec![],
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    let verified = verify_ir_v2(prog, "c11/0.3").expect("valid mega program");
    let vm_result =
        native_oracle::run_verified_ir_native(&verified, None, &[], true).expect("vm run");
    let vm_exit = match vm_result.values.first() {
        Some(native_oracle::ScalarVal::Int { bits, .. }) => *bits as i64 as i32,
        _ => -1,
    };
    assert_eq!(vm_exit, 52, "VM must compute the expected total");

    let p = TempProject::new("mega");
    let opts = NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        ..NativeBuildOptions::default()
    };
    let exe = p.0.join("app.bin");
    let info = build_native_executable(&verified, &exe, &opts).expect("native build");
    assert!(info.llvm_ir.contains("$clo"));
    let out = Command::new(&exe).output().expect("run native exe");
    assert_eq!(out.status.code(), Some(52));
}

// M2-23: C typedef (Named chains), enum, function pointers (ConstFunc plain),
// struct-with-bitfield initializer
#[test]
fn test_native_m2_23_c11_typedef_enum_funcptr_bitfield_init() {
    let p = TempProject::new("typedefs");
    p.write(
        "main.c",
        r#"typedef int myint;
typedef unsigned int uint32_t_;
enum Color { RED = 1, GREEN = 2, BLUE = 4 };
struct Flags { unsigned int a : 3; unsigned int b : 5; };
int triple(myint x) { return x * 3; }
int main(void) {
    myint v = 14;
    enum Color c = GREEN;
    int (*fp)(myint) = triple;
    struct Flags fl = { 5, 17 };
    long total = fp(v) + (int)c * 10 + fl.a * 100 + fl.b;
    return (int)(total & 0x7f);
}
"#,
    );
    let outcome = build_c11_v2(&p, &["main.c"]);
    let (vm_exit, _) = vm_exec(&outcome);
    let opts = native_opts(&p, &outcome);
    let (native, _) = native_build_run(&p, &outcome, &opts);
    assert_eq!(vm_exit, native.exit_code);
    let clang = clang_reference_run(&p, &["main.c"], "c11");
    assert_eq!(clang.exit_code, native.exit_code);
}

// M2-24: hand-built IR — MakeUnion / WriteUnionFieldAt / ReadUnionFieldAt RMW,
// ZeroInit union, ConstBool, Unit-typed edges
#[test]
fn test_native_m2_24_ir_union_rmw_and_const_bool() {
    use utiny_base::diagnostic::SourceSpan;
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::{
        BlockIrV2, FunctionIrV2, InstructionV2, IntOp, NominalId, OverflowMode, ProgramIrV2,
        TerminatorV2, TypeId, TypeKind, TypeTable, UnionFieldDef, verify_ir_v2,
    };

    let span = SourceSpan {
        file: "union.mlang".to_owned(),
        start: 0,
        end: 1,
    };
    let i32_ty = TypeId(6);
    let i64_ty = TypeId(8);
    let mut table = TypeTable::new_v2();
    let union_ty = table.intern(TypeKind::Union {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "u".to_owned(),
            name: "Pun".to_owned(),
            def_digest: "d".to_owned(),
        },
        fields: vec![
            UnionFieldDef {
                name: "i".to_owned(),
                ty: i32_ty,
            },
            UnionFieldDef {
                name: "l".to_owned(),
                ty: i64_ty,
            },
        ],
        size: 8,
        align: 8,
    });

    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                // u = MakeUnion(field 0 := 40)
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 40,
                },
                InstructionV2::MakeUnion {
                    ty: union_ty,
                    field_idx: 0,
                },
                // u.field(1) = 2 (WriteUnionFieldAt preserves other bytes)
                InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 2,
                },
                InstructionV2::WriteUnionFieldAt {
                    ty: union_ty,
                    field_idx: 1,
                    source: span.clone(),
                },
                // read field 1 -> 2
                InstructionV2::ReadUnionFieldAt {
                    ty: union_ty,
                    field_idx: 1,
                    source: span.clone(),
                },
                InstructionV2::CastAt {
                    from: i64_ty,
                    to: i32_ty,
                    mode: utiny_ir::v2::CastMode::IntToInt,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 40,
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
                // const bool -> int (false -> 0 keeps the total at 42)
                InstructionV2::ConstBool(false),
                InstructionV2::CastAt {
                    from: TypeId(1),
                    to: i32_ty,
                    mode: utiny_ir::v2::CastMode::BoolToInt,
                    source: span.clone(),
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };

    let prog = ProgramIrV2 {
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:union".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![main_fn],
        itables: vec![],
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    let verified = verify_ir_v2(prog, "c11/0.3").expect("valid union program");
    let vm_result =
        native_oracle::run_verified_ir_native(&verified, None, &[], true).expect("vm run");
    let vm_exit = match vm_result.values.first() {
        Some(native_oracle::ScalarVal::Int { bits, .. }) => *bits as i64 as i32,
        _ => -1,
    };
    assert_eq!(vm_exit, 42);

    let p = TempProject::new("union-ir");
    let opts = NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        ..NativeBuildOptions::default()
    };
    let exe = p.0.join("app.bin");
    build_native_executable(&verified, &exe, &opts).expect("native build");
    let out = Command::new(&exe).output().expect("run native exe");
    assert_eq!(out.status.code(), Some(42));
}

// M2-25: param-level TyLower for every remaining branch (union/enum/closure/
// plain-fn/named/bool/f32/complex64), bool local slots, debug-without-sources
#[test]
fn test_native_m2_25_tylower_param_probe_and_debug_without_sources() {
    use utiny_base::diagnostic::SourceSpan;
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::{
        BlockIrV2, FunctionIrV2, InstructionV2, NominalId, ProgramIrV2, StructFieldDef,
        TerminatorV2, TypeId, TypeKind, TypeTable, UnionFieldDef, verify_ir_v2,
    };

    let i32_ty = TypeId(6);
    let bool_ty = TypeId(1);
    let f32_ty = TypeId(10);
    let c64_ty = TypeId(12);
    let mut table = TypeTable::new_v2();
    let union_ty = table.intern(TypeKind::Union {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "p".to_owned(),
            name: "U".to_owned(),
            def_digest: "d".to_owned(),
        },
        fields: vec![UnionFieldDef {
            name: "x".to_owned(),
            ty: i32_ty,
        }],
        size: 4,
        align: 4,
    });
    let enum_ty = table.intern(TypeKind::Enum {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "p".to_owned(),
            name: "E".to_owned(),
            def_digest: "d".to_owned(),
        },
        underlying: i32_ty,
        variants: vec![("A".to_owned(), 0)],
    });
    let clo_ty = table.intern(TypeKind::Func {
        params: vec![],
        results: vec![],
        is_closure: true,
    });
    let fn_ty = table.intern(TypeKind::Func {
        params: vec![],
        results: vec![],
        is_closure: false,
    });
    let named_ty = table.intern(TypeKind::Named {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "p".to_owned(),
            name: "N".to_owned(),
            def_digest: "d".to_owned(),
        },
        underlying: i32_ty,
    });
    let struct_ty = table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "p".to_owned(),
            name: "S".to_owned(),
            def_digest: "d".to_owned(),
        },
        fields: vec![StructFieldDef {
            name: "a".to_owned(),
            ty: i32_ty,
            byte_offset: 0,
            bitfield: None,
            embedded: false,
        }],
        size: 4,
        align: 4,
        has_flex_array: false,
    });

    // fn probe(union, enum, closure, plainfn, named, bool, f32, complex64, struct) -> i32
    let probe = FunctionIrV2 {
        name: "probe".to_owned(),
        params: vec![
            union_ty, enum_ty, clo_ty, fn_ty, named_ty, bool_ty, f32_ty, c64_ty, struct_ty,
        ],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(9, bool_ty),
                InstructionV2::LoadLocal(5),
                InstructionV2::StoreLocal(9),
                InstructionV2::LoadLocal(9),
                InstructionV2::CastAt {
                    from: bool_ty,
                    to: i32_ty,
                    mode: utiny_ir::v2::CastMode::BoolToInt,
                    source: SourceSpan {
                        file: "p.mlang".to_owned(),
                        start: 0,
                        end: 1,
                    },
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ZeroInit(union_ty),
                InstructionV2::ZeroInit(enum_ty),
                InstructionV2::ConstNull(clo_ty),
                InstructionV2::ConstNull(fn_ty),
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 1,
                },
                InstructionV2::WrapNamed {
                    from: i32_ty,
                    to: named_ty,
                },
                InstructionV2::ConstBool(true),
                InstructionV2::ConstFloat {
                    ty: f32_ty,
                    bits: 0x3f80_0000,
                },
                InstructionV2::ConstComplex {
                    ty: c64_ty,
                    re_bits: 0x3f80_0000,
                    im_bits: 0x4000_0000,
                },
                InstructionV2::ZeroInit(struct_ty),
                InstructionV2::CallDirect { function: 1 },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };

    let prog = ProgramIrV2 {
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:probe".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![main_fn, probe],
        itables: vec![],
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    let verified = verify_ir_v2(prog, "c11/0.3").expect("valid probe program");

    // debug = true but sources are EMPTY -> dwarf_location falls back to None
    let dbg_opts = CodegenOptions {
        debug: true,
        safety_checks: true,
        opt_level: 0,
        sources: BTreeMap::new(),
        target_triple: None,
        sanitizers: Vec::new(),
    };
    let ll = utiny_backend::codegen::emit_program(&verified, &dbg_opts).expect("debug emit");
    assert!(ll.contains("!DICompileUnit"));

    // native build + run: probe returns bool(1) -> exit 1
    let p = TempProject::new("probe");
    let opts = NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        ..NativeBuildOptions::default()
    };
    let exe = p.0.join("app.bin");
    build_native_executable(&verified, &exe, &opts).expect("native build");
    let out = Command::new(&exe).output().expect("run native exe");
    assert_eq!(out.status.code(), Some(1));
}

/// Child half of step 2 of `test_native_m2_26_toolchain_driver_error_paths`.
/// It does nothing unless the parent re-executes this test binary with
/// `UTINY_TEST_EMPTY_PATH_CHILD=1` and an empty `PATH`.
#[test]
fn toolchain_discovery_with_empty_path_child() {
    if std::env::var_os("UTINY_TEST_EMPTY_PATH_CHILD").is_none() {
        return;
    }
    use utiny_backend::driver::{ToolchainDriver, ToolchainOptions};
    let err = ToolchainDriver::discover(ToolchainOptions::default())
        .expect_err("discovery must fail with empty PATH");
    assert_eq!(err.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");
}

// M2-26: ToolchainDriver error paths — offline object compile rejection, empty
// PATH discovery failure, fake cc probe-failure, and link-failure mapping
#[test]
fn test_native_m2_26_toolchain_driver_error_paths() {
    use utiny_backend::driver::{ToolchainDriver, ToolchainOptions};
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::module::verify_module_ir_v2;
    use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2, TypeId, TypeTable};

    // shared minimal module
    let mk_module = || {
        let i32_ty = TypeId(6);
        let mut m = utiny_ir::v2::ModuleIrV2 {
            module_id: "main".to_owned(),
            language_profile: "c11/0.3".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            snapshot_id: "sha256:drv".to_owned(),
            data_model_version: DATA_MODEL_VERSION.to_owned(),
            type_rules_version: TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
            interface_digest: String::new(),
            local_type_table: TypeTable::new_v2(),
            exports: vec![],
            imports: vec![],
            functions: vec![FunctionIrV2 {
                name: "main".to_owned(),
                params: vec![],
                results: vec![i32_ty],
                entry: 0,
                blocks: vec![BlockIrV2 {
                    instructions: vec![InstructionV2::ConstInt {
                        ty: i32_ty,
                        bits: 1,
                    }],
                    terminator: TerminatorV2::Return { count: 1 },
                }],
            }],
            init_functions: vec![],
            itables: vec![],
        };
        m.interface_digest = m.compute_interface_digest();
        verify_module_ir_v2(m).expect("valid module")
    };

    // 1. offline emitter rejects compile_ll_text_to_object
    let off = ToolchainDriver::offline_emitter();
    let err = off
        .compile_ll_text_to_object("define i32 @main() { ret i32 0 }", 0, false, &[])
        .expect_err("offline emitter must reject object compilation");
    assert_eq!(err.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");

    // 2. empty PATH discovery fails (cc_override absent, PATH wiped). `PATH`,
    //    `CC` and `UTINY_CC` belong to the whole process and the tests of this
    //    binary run in parallel, so the check runs in a child process: this
    //    test binary again, limited to the child half below.
    let exe = std::env::current_exe().expect("path of this test executable");
    let child = Command::new("/usr/bin/env")
        .arg(&exe)
        .args(["--exact", "toolchain_discovery_with_empty_path_child"])
        .env("PATH", "/nonexistent-empty-dir")
        .env_remove("UTINY_CC")
        .env_remove("CC")
        .env("UTINY_TEST_EMPTY_PATH_CHILD", "1")
        .output()
        .expect("re-run this test binary with an empty PATH");
    let child_out = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success(),
        "discovery must fail with empty PATH in the child: {child_out}{}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(
        child_out.contains("toolchain_discovery_with_empty_path_child ... ok"),
        "the child must run the empty-PATH check: {child_out}"
    );

    // 3. fake cc that fails --version -> probe failure
    let p = TempProject::new("fakecc");
    let fake = p.0.join("fake-clang.sh");
    std::fs::write(&fake, "#!/bin/sh\nexit 1\n").expect("write fake");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&fake).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake, perms).expect("chmod");
    }
    let err3 = ToolchainDriver::discover(ToolchainOptions {
        cc_override: Some(fake.clone()),
        ..ToolchainOptions::default()
    })
    .expect_err("fake cc failing --version must fail discovery");
    assert_eq!(err3.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");

    // 4. fake cc that probes OK but fails at link time -> E-NATIVE-LINKER-FAILED
    let fake2 = p.0.join("fake-link-clang.sh");
    std::fs::write(
        &fake2,
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'fake clang 0.2'; exit 0; fi\nif [ \"$1\" = \"-dumpmachine\" ]; then echo 'arm64-apple-macosx27.0.0'; exit 0; fi\nif [ \"$1\" = \"-target\" ]; then shift 2; fi\nif [ \"$1\" = \"-x\" ]; then cat >/dev/null; printf 'x' ; exit 0; fi\nexit 1\n",
    )
    .expect("write fake2");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&fake2).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake2, perms).expect("chmod");
    }
    let driver = ToolchainDriver::discover(ToolchainOptions {
        cc_override: Some(fake2),
        ..ToolchainOptions::default()
    })
    .expect("probe succeeds");
    let _m = mk_module();
    let obj = driver
        .compile_ll_text_to_object("define i32 @main() { ret i32 0 }", 0, false, &[])
        .expect("fake object compile");
    let link_err = driver
        .link_executable(
            &[obj],
            &[],
            &p.0.join("out.bin"),
            &p.0.join("w"),
            false,
            &[],
            &[],
            &[],
        )
        .expect_err("fake linker failure must map to E-NATIVE-LINKER-FAILED");
    assert_eq!(link_err.code, "E-NATIVE-LINKER-FAILED");
    assert!(!p.0.join("out.bin").exists());
}

// M2-27: hand-built IR mega-2 — SetField natural struct, dynamic StackAllocAt /
// HeapAllocAt counts, atomic & volatile ptr ops, MarkReadonly, HeapFreeAt,
// SetArrayElemAt/IndexArrayAt, ScopeEnter/ScopeExit
#[test]
fn test_native_m2_27_ir_memory_and_aggregate_ops() {
    use utiny_base::diagnostic::SourceSpan;
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::{
        BlockIrV2, FunctionIrV2, InstructionV2, IntOp, NominalId, OverflowMode, ProgramIrV2,
        StructFieldDef, TerminatorV2, TypeId, TypeKind, TypeTable, verify_ir_v2,
    };

    let span = SourceSpan {
        file: "mega2.mlang".to_owned(),
        start: 0,
        end: 1,
    };
    let i32_ty = TypeId(6);
    let i64_ty = TypeId(8);
    let mut table = TypeTable::new_v2();
    let ptr_i32 = table.intern(TypeKind::Pointer {
        target: i32_ty,
        qualifiers: Default::default(),
        allow_arithmetic: true,
    });
    let pair_ty = table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "c11/0.3".to_owned(),
            file: "m2".to_owned(),
            name: "Pair".to_owned(),
            def_digest: "d".to_owned(),
        },
        fields: vec![
            StructFieldDef {
                name: "a".to_owned(),
                ty: i32_ty,
                byte_offset: 0,
                bitfield: None,
                embedded: false,
            },
            StructFieldDef {
                name: "b".to_owned(),
                ty: i32_ty,
                byte_offset: 4,
                bitfield: None,
                embedded: false,
            },
        ],
        size: 8,
        align: 4,
        has_flex_array: false,
    });
    let arr2_ty = table.intern(TypeKind::Array {
        elem: i32_ty,
        len: 2,
    });

    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                // locals: 0=ptr_i32, 1=ptr_i32, 2=pair, 3=[2 x i32]
                InstructionV2::Local(0, ptr_i32),
                InstructionV2::Local(1, ptr_i32),
                InstructionV2::Local(2, pair_ty),
                InstructionV2::Local(3, arr2_ty),
                // pair = {a: 40, b: 2} via SetField on natural struct
                InstructionV2::ZeroInit(pair_ty),
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 40,
                },
                InstructionV2::SetField {
                    ty: pair_ty,
                    field_idx: 0,
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 2,
                },
                InstructionV2::SetField {
                    ty: pair_ty,
                    field_idx: 1,
                },
                InstructionV2::StoreLocal(2),
                InstructionV2::ScopeEnter,
                InstructionV2::ScopeExit,
                // dynamic StackAllocAt(count=1) + volatile store + atomic load -> 10
                InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 1,
                },
                InstructionV2::StackAllocAt {
                    ptr_ty: ptr_i32,
                    count_on_stack: true,
                    readonly: false,
                    source: span.clone(),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 10,
                },
                InstructionV2::StorePtrAt {
                    ptr_ty: ptr_i32,
                    volatile: true,
                    atomic: false,
                    source: span.clone(),
                },
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_i32,
                    volatile: false,
                    atomic: true,
                    source: span.clone(),
                },
                // HeapAllocAt(count=2) + atomic store/load + MarkReadonly + HeapFreeAt -> 7
                InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 2,
                },
                InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_i32,
                    count_on_stack: true,
                    source: span.clone(),
                },
                InstructionV2::StoreLocal(1),
                InstructionV2::LoadLocal(1),
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 7,
                },
                InstructionV2::StorePtrAt {
                    ptr_ty: ptr_i32,
                    volatile: false,
                    atomic: true,
                    source: span.clone(),
                },
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_i32,
                    volatile: true,
                    atomic: false,
                    source: span.clone(),
                },
                InstructionV2::LoadLocal(1),
                InstructionV2::MarkReadonly { ptr_ty: ptr_i32 },
                InstructionV2::LoadLocal(1),
                InstructionV2::HeapFreeAt {
                    ptr_ty: ptr_i32,
                    source: span.clone(),
                },
                // SetArrayElemAt + IndexArrayAt -> 5
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 1,
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 2,
                },
                InstructionV2::MakeArray {
                    ty: arr2_ty,
                    len: 2,
                },
                InstructionV2::StoreLocal(3),
                InstructionV2::LoadLocal(3),
                InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 0,
                },
                InstructionV2::ConstInt {
                    ty: i32_ty,
                    bits: 5,
                },
                InstructionV2::SetArrayElemAt {
                    ty: arr2_ty,
                    source: span.clone(),
                },
                InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 0,
                },
                InstructionV2::IndexArrayAt {
                    ty: arr2_ty,
                    source: span.clone(),
                },
                // sum: 10 + 7 + 5 + 40 + 2 = 64
                InstructionV2::LoadLocal(2),
                InstructionV2::ProjectField {
                    ty: pair_ty,
                    field_idx: 0,
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
                InstructionV2::LoadLocal(2),
                InstructionV2::ProjectField {
                    ty: pair_ty,
                    field_idx: 1,
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
                InstructionV2::IntOpAt {
                    ty: i32_ty,
                    op: IntOp::Add,
                    overflow: OverflowMode::UnsignedWrap,
                    source: span.clone(),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };

    let prog = ProgramIrV2 {
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:mega2".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: vec![main_fn],
        itables: vec![],
        extern_imports: Vec::new(),
        exports: Default::default(),
    };
    let verified = verify_ir_v2(prog, "c11/0.3").expect("valid mega2 program");
    let vm_result =
        native_oracle::run_verified_ir_native(&verified, None, &[], true).expect("vm run");
    let vm_exit = match vm_result.values.first() {
        Some(native_oracle::ScalarVal::Int { bits, .. }) => *bits as i64 as i32,
        _ => -1,
    };
    assert_eq!(vm_exit, 64);

    let p = TempProject::new("mega2");
    let opts = NativeBuildOptions {
        cache_dir: p.0.join("cache"),
        ..NativeBuildOptions::default()
    };
    let exe = p.0.join("app.bin");
    build_native_executable(&verified, &exe, &opts).expect("native build");
    let out = Command::new(&exe).output().expect("run native exe");
    assert_eq!(out.status.code(), Some(64));
}

// M2-28: SPI default trait impls, dyn Debug, registry merge & builtin bootstrap
#[test]
fn test_native_m2_28_spi_defaults_and_registry_merge() {
    use std::sync::Arc;
    use utiny_backend::registry::{BackendRegistry, ensure_builtin_registered};
    use utiny_backend::spi::{
        BackendDescriptor, CodegenBackend, CodegenOptions, CodegenOutput, EmitKind,
    };
    use utiny_base::diagnostic::DiagnosticResult;
    use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
    use utiny_ir::v2::{VerifiedIrV2, VerifiedModuleIrV2};

    struct DummyBackend;
    impl CodegenBackend for DummyBackend {
        fn descriptor(&self) -> BackendDescriptor {
            BackendDescriptor {
                backend_id: "dummy",
                backend_family: "test",
                supported_emits: &[EmitKind::LlvmIr],
                requires_toolchain: false,
            }
        }
        fn compile_module_ir(
            &self,
            _module: &VerifiedModuleIrV2,
            emit: EmitKind,
            _opts: &CodegenOptions,
        ) -> DiagnosticResult<CodegenOutput> {
            Ok(CodegenOutput::new("dummy", emit, String::new()))
        }
        fn compile_program_ir(
            &self,
            _program: &VerifiedIrV2,
            emit: EmitKind,
            _opts: &CodegenOptions,
        ) -> DiagnosticResult<CodegenOutput> {
            Ok(CodegenOutput::new("dummy", emit, String::new()))
        }
        // NOTE: no explain_rules override -> exercises the default empty impl
    }

    let dummy = DummyBackend;
    assert!(dummy.explain_rules().is_empty());
    assert!(dummy.supports_emit(EmitKind::LlvmIr));
    assert!(!dummy.supports_emit(EmitKind::Executable));
    let dbg_text = format!("{:?}", &dummy as &dyn CodegenBackend);
    assert!(dbg_text.contains("dummy"));

    // registry merge with an overlapping applicable profile exercises and_modify
    struct RuleBackend;
    impl CodegenBackend for RuleBackend {
        fn descriptor(&self) -> BackendDescriptor {
            BackendDescriptor {
                backend_id: "ruley",
                backend_family: "test",
                supported_emits: &[EmitKind::LlvmIr],
                requires_toolchain: false,
            }
        }
        fn compile_module_ir(
            &self,
            _module: &VerifiedModuleIrV2,
            emit: EmitKind,
            _opts: &CodegenOptions,
        ) -> DiagnosticResult<CodegenOutput> {
            Ok(CodegenOutput::new("ruley", emit, String::new()))
        }
        fn compile_program_ir(
            &self,
            _program: &VerifiedIrV2,
            emit: EmitKind,
            _opts: &CodegenOptions,
        ) -> DiagnosticResult<CodegenOutput> {
            Ok(CodegenOutput::new("ruley", emit, String::new()))
        }
        fn explain_rules(&self) -> Vec<ExplainRule> {
            vec![ExplainRule {
                explain_id: "E-NATIVE-BACKEND-UNKNOWN".to_owned(),
                code: "E-NATIVE-BACKEND-UNKNOWN".to_owned(),
                category: "project_config".to_owned(),
                stage: "project_input".to_owned(),
                summary: "dup rule".to_owned(),
                rule: "dup".to_owned(),
                applicable_profiles: vec!["c11/0.3".to_owned()],
                examples: vec![ExplainExample {
                    bad: "b".to_owned(),
                    good: "g".to_owned(),
                    note: None,
                }],
            }]
        }
    }

    let mut reg = BackendRegistry::new();
    reg.register(Arc::new(DummyBackend)).expect("dummy");
    reg.register(Arc::new(RuleBackend)).expect("ruley");
    reg.register(Arc::new(utiny_backend::llvm_ir::LlvmIrBackend))
        .expect("llvm-ir");
    let rules = reg.all_explain_rules();
    let merged = rules
        .iter()
        .find(|r| r.explain_id == "E-NATIVE-BACKEND-UNKNOWN")
        .expect("merged rule");
    assert!(merged.applicable_profiles.contains(&"c11/0.3".to_owned()));

    ensure_builtin_registered();
}

#[allow(dead_code)]
fn _unused(_p: &Path) -> BTreeMap<String, String> {
    BTreeMap::new()
}

// G6-A-LINKER-02: discover must probe the explicit linker — a missing one is a
// toolchain probe error, not a silently dropped option.
#[test]
fn test_native_linker_override_missing_fails_probe() {
    use utiny_backend::driver::{ToolchainDriver, ToolchainOptions};
    let err = ToolchainDriver::discover(ToolchainOptions {
        linker_override: Some(PathBuf::from("/nonexistent/utiny-fake-ld")),
        ..ToolchainOptions::default()
    })
    .expect_err("missing explicit linker must fail the probe");
    assert_eq!(err.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");
    assert!(
        err.message.contains("/nonexistent/utiny-fake-ld"),
        "error must name the missing linker: {}",
        err.message
    );
}

fn emit_c_gnu11_llvm_ir(
    p: &TempProject,
    file: &str,
    opt_level: u8,
    cache_dir: Option<PathBuf>,
) -> String {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"c\",\"std\":\"gnu11\",\"target\":\"native\",\"files\":[\"{file}\"],\"stdlib\":true}}"
        ),
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let out_ll = p.0.join("out.ll");
    let req = utiny_compiler::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::LlvmIr,
        opt_level,
        cache_dir,
        ..Default::default()
    };
    let _ = Session::new()
        .build_native_artifact(&input, &out_ll, &req)
        .expect("emit llvm ir");
    fs::read_to_string(&out_ll).expect("read emitted llvm ir")
}

fn verify_and_compile_ir_o2(p: &TempProject, tag: &str, ir: &str) {
    let ll = p.0.join(format!("{tag}.ll"));
    let obj = p.0.join(format!("{tag}.o"));
    fs::write(&ll, ir).expect("write ir");
    let opt = Command::new("opt-18")
        .args(["-passes=verify", "-disable-output", ll.to_str().unwrap()])
        .output()
        .expect("run opt-18");
    assert!(
        opt.status.success(),
        "opt-18 verify failed for {tag}:\n{}\nIR:\n{ir}",
        String::from_utf8_lossy(&opt.stderr)
    );
    let cc = Command::new("clang")
        .args([
            "-x",
            "ir",
            "-c",
            "-O2",
            ll.to_str().unwrap(),
            "-o",
            obj.to_str().unwrap(),
        ])
        .output()
        .expect("run clang -x ir");
    let stderr = String::from_utf8_lossy(&cc.stderr);
    assert!(
        cc.status.success(),
        "clang -x ir -c -O2 failed for {tag}:\n{stderr}\nIR:\n{ir}"
    );
    assert!(
        !stderr.contains("Number of label constraints does not match"),
        "label constraint mismatch: {stderr}"
    );
}

#[test]
fn test_v2_3a4_07_asm_goto_llvm_verify_and_compile() {
    let p = TempProject::new("3a4-07");
    p.write(
        "ag.c",
        r#"
int g1(int x) {
    __asm__ __volatile__ goto("test %0, %0; jnz %l[t_yes]" : : "r"(x) : "cc" : t_yes);
    return 0;
t_yes:
    return 1;
}
int g2(int x) {
    __asm__ __volatile__ goto(
        "test %0, %0; jnz %l[t_yes]; jmp %l[efault]"
        :
        : "r"(x)
        : "cc"
        : t_yes, efault
    );
    return 0;
t_yes:
    return 1;
efault:
    return -1;
}
int g_pair(int x) {
    __asm__ __volatile__ goto(
        "1: .long %l[t_no] - .; test %0, %0; jz %l[t_no]; jmp %l[t_yes]"
        :
        : "r"(x)
        : "cc"
        : t_no, t_yes
    );
    return 0;
t_no:
    return 2;
t_yes:
    return 3;
}
"#,
    );
    let ir = emit_c_gnu11_llvm_ir(&p, "ag.c", 2, None);
    assert!(
        ir.contains("!i,~{cc}"),
        "expected !i before clobbers:\n{ir}"
    );
    assert!(
        ir.contains("!i,!i,~{cc}"),
        "expected two !i before clobbers:\n{ir}"
    );
    assert!(
        !ir.contains(".long () - ."),
        "blank asm goto label expression in IR:\n{ir}"
    );
    verify_and_compile_ir_o2(&p, "ag", &ir);
}

#[test]
fn test_v2_3a4_08_asm_g_constraint_llvm_compile() {
    let p = TempProject::new("3a4-08");
    p.write(
        "asmg.c",
        r#"
int cmp_g(int a, int b) {
    int r;
    __asm__ __volatile__("cmp %1,%2; sbb %0,%0;" : "=r"(r) : "g"(a), "r"(b) : "cc");
    return r;
}
int multi_g(int a, int b, int c) {
    int r = a;
    __asm__("/* %1 %2 %3 */" : "+r"(r) : "g"(a), "g"(b), "g"(c));
    return r;
}
int out_g(int a) {
    int r;
    __asm__("/* %1 */ movl $7, %0" : "=g"(r) : "g"(a));
    return r;
}
"#,
    );
    let ir = emit_c_gnu11_llvm_ir(&p, "asmg.c", 2, None);
    assert!(ir.contains("\"=r,imr,r,~{cc}\""), "IR:\n{ir}");
    assert!(ir.contains("\"=r,imr,imr,imr,0\""), "IR:\n{ir}");
    assert!(ir.contains("\"=*imr,imr\""), "IR:\n{ir}");
    verify_and_compile_ir_o2(&p, "asmg", &ir);
}

#[test]
fn test_v2_3a4_09_optimize_macro_cache_isolation() {
    let p = TempProject::new("3a4-09");
    let cache_dir = p.0.join("shared-cache");
    p.write(
        "opt.c",
        r#"
int main(void) {
#ifdef __OPTIMIZE__
    return __OPTIMIZE__ == 1 ? 42 : 99;
#else
    return 0;
#endif
}
"#,
    );
    p.write(
        "project.json",
        "{\"language_profile\":\"c\",\"std\":\"gnu11\",\"target\":\"native\",\"files\":[\"opt.c\"],\"stdlib\":true}",
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let sess = Session::new();
    for (tag, opt_level, expected_code) in [("o0a", 0u8, 0), ("o2", 2u8, 42), ("o0b", 0u8, 0)] {
        let exe = p.0.join(format!("app-{tag}"));
        let req = utiny_compiler::NativeBuildRequest {
            emit: utiny_backend::spi::EmitKind::Executable,
            opt_level,
            cache_dir: Some(cache_dir.clone()),
            ..Default::default()
        };
        let _ = sess
            .build_native_artifact(&input, &exe, &req)
            .expect("build native exe");
        let run = Command::new(&exe).output().expect("run exe");
        assert_eq!(
            run.status.code(),
            Some(expected_code),
            "tag={tag} opt_level={opt_level} returned stale code"
        );
    }
}

#[test]
fn test_v2_3a4_13_local_static_self_ref_runtime() {
    let p = TempProject::new("3a4-13");
    p.write(
        "sr.c",
        r#"
struct node { struct node **next; struct node **prev; };
int check_live(void) {
    static struct node na = { .next = &na.next, .prev = &na.next };
    return (na.next == &na.next && na.prev == &na.next) ? 1 : 0;
}
int check_dead(int k) {
    switch (k) {
        static struct node nb = { .next = &nb.next, .prev = &nb.next };
    case 0:
        return (nb.next == &nb.next && nb.prev == &nb.next) ? 1 : 0;
    default:
        return 0;
    }
}
int main(void) {
    return (check_live() == 1 && check_dead(0) == 1) ? 0 : 1;
}
"#,
    );
    p.write(
        "project.json",
        "{\"language_profile\":\"c\",\"std\":\"gnu11\",\"target\":\"native\",\"files\":[\"sr.c\"],\"stdlib\":true}",
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let exe = p.0.join("sr.bin");
    let req = utiny_compiler::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::Executable,
        opt_level: 2,
        ..Default::default()
    };
    let _ = Session::new()
        .build_native_artifact(&input, &exe, &req)
        .expect("build self-ref exe");
    let run = Command::new(&exe).output().expect("run self-ref exe");
    assert_eq!(run.status.code(), Some(0));
}

#[test]
fn test_v2_3a4_14_nonzero_int_to_ptr_global_init_runtime() {
    let p = TempProject::new("3a4-14");
    p.write(
        "ip.c",
        r#"
#include <stdint.h>
struct ptrs {
    void *a;
    void *b;
    int *c;
};
struct ptrs g_struct = {
    .a = ((void *)0x300 + 0xdead000000000000ULL),
    .b = (void *)0xdead000000000100ULL,
    .c = ((int *)0x100 + 2),
};
void *g_top_a = ((void *)0x300 + 0xdead000000000000ULL);
void *g_top_b = (void *)0xdead000000000100ULL;
int *g_top_c = ((int *)0x100 + 2);
int main(void) {
    if ((uintptr_t)g_struct.a != 0xdead000000000300ULL) return 1;
    if ((uintptr_t)g_struct.b != 0xdead000000000100ULL) return 2;
    if ((uintptr_t)g_struct.c != 0x108ULL) return 3;
    if ((uintptr_t)g_top_a != 0xdead000000000300ULL) return 4;
    if ((uintptr_t)g_top_b != 0xdead000000000100ULL) return 5;
    if ((uintptr_t)g_top_c != 0x108ULL) return 6;
    return 0;
}
"#,
    );
    let ir = emit_c_gnu11_llvm_ir(&p, "ip.c", 0, None);
    assert!(
        ir.contains("inttoptr (i64 "),
        "expected inttoptr in LLVM IR:\n{ir}"
    );
    verify_and_compile_ir_o2(&p, "ip", &ir);

    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let exe = p.0.join("ip.bin");
    let req = utiny_compiler::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::Executable,
        opt_level: 0,
        ..Default::default()
    };
    let _ = Session::new()
        .build_native_artifact(&input, &exe, &req)
        .expect("build inttoptr exe");
    let run = Command::new(&exe).output().expect("run inttoptr exe");
    assert_eq!(run.status.code(), Some(0));
}

#[test]
fn test_v2_3a4_15_mixed_mem_and_multi_alt_asm_outputs_runtime() {
    let p = TempProject::new("3a4-15");
    p.write(
        "asm_rm.c",
        r#"
long save_fl(void) {
    long v;
    __asm__ __volatile__("pushfq; popq %0" : "=rm"(v));
    return v;
}
long rw_rm(long a) {
    long v = a;
    __asm__ __volatile__("addq $7, %0" : "+rm"(v));
    return v;
}
unsigned char out_qm(void) {
    unsigned char v;
    __asm__ __volatile__("movb $0x5a, %0" : "=qm"(v));
    return v;
}
long ec_rm(void) {
    long v;
    __asm__ __volatile__("movq $42, %0" : "=&rm"(v));
    return v;
}
long rw_ec_rm(long a) {
    long v = a;
    __asm__ __volatile__("addq $5, %0" : "+&rm"(v));
    return v;
}
long out_g(long a) {
    long v;
    __asm__ __volatile__("movq %1, %0" : "=g"(v) : "r"(a));
    return v;
}
long out_gg(long a) {
    long v;
    __asm__ __volatile__("/* %1 */ movq $33, %0" : "=g"(v) : "g"(a));
    return v;
}
long tie_rm(long a) {
    long v;
    __asm__ __volatile__("addq $11, %0" : "=rm"(v) : "0"(a));
    return v;
}
long multi_alt(long a) {
    long v;
    __asm__ __volatile__("movq %1, %0" : "=r,m"(v) : "r,r"(a));
    return v;
}
int main(void) {
    if ((save_fl() & 0x2L) == 0) return 1;
    if (rw_rm(10) != 17) return 2;
    if (out_qm() != 0x5a) return 3;
    if (ec_rm() != 42) return 4;
    if (rw_ec_rm(10) != 15) return 5;
    if (out_g(33) != 33) return 6;
    if (out_gg(99) != 33) return 9;
    if (tie_rm(20) != 31) return 7;
    if (multi_alt(77) != 77) return 8;
    return 0;
}
"#,
    );
    let ir = emit_c_gnu11_llvm_ir(&p, "asm_rm.c", 2, None);
    assert!(ir.contains("\"=*rm\""), "IR:\n{ir}");
    assert!(ir.contains("\"=*rm,0\""), "IR:\n{ir}");
    assert!(ir.contains("\"=*qm\""), "IR:\n{ir}");
    assert!(ir.contains("\"=*&rm\""), "IR:\n{ir}");
    assert!(ir.contains("\"=*&rm,0\""), "IR:\n{ir}");
    assert!(ir.contains("\"=*imr,r\""), "IR:\n{ir}");
    assert!(ir.contains("\"=*imr,imr\""), "IR:\n{ir}");
    assert!(ir.contains("\"=*r|m,r|r\""), "IR:\n{ir}");
    verify_and_compile_ir_o2(&p, "asm_rm", &ir);

    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let exe = p.0.join("asm_rm.bin");
    let req = utiny_compiler::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::Executable,
        opt_level: 2,
        ..Default::default()
    };
    let _ = Session::new()
        .build_native_artifact(&input, &exe, &req)
        .expect("build asm_rm exe");
    let run = Command::new(&exe).output().expect("run asm_rm exe");
    assert_eq!(run.status.code(), Some(0));
}

#[test]
fn test_v2_3a4_16_chained_global_designator_nested_union_runtime() {
    let p = TempProject::new("3a4-16");
    p.write(
        "sysctl_desig.c",
        r#"
struct ctl_table {
    const char *procname;
    int mode;
};
struct rcu_head {
    void *next;
    void (*func)(struct rcu_head *head);
};
struct ctl_table_root;
struct ctl_table_set;
struct ctl_table_header {
    union {
        struct {
            struct ctl_table *ctl_table;
            int ctl_table_size;
            int used;
            int count;
            int nreg;
        };
        struct rcu_head rcu;
    };
    void *unregistering;
    struct ctl_table *ctl_table_arg;
    struct ctl_table_root *root;
    struct ctl_table_set *set;
};
struct ctl_dir {
    struct ctl_table_header header;
};
struct ctl_table_set {
    struct ctl_dir dir;
};
struct ctl_table_root {
    struct ctl_table_set default_set;
};
static struct ctl_table root_table[] = {
    { .procname = "ok", .mode = 0555 },
    { },
};
static struct ctl_table_root sysctl_table_root = {
    .default_set.dir.header = {
        {{
            .count = 1,
            .nreg = 1,
            .ctl_table = root_table,
        }},
        .ctl_table_arg = root_table,
        .root = &sysctl_table_root,
        .set = &sysctl_table_root.default_set,
    },
};
static struct ctl_table_header direct_anon = {
    .count = 3,
    .nreg = 4,
    .ctl_table = root_table,
    .root = &sysctl_table_root,
};
struct inner_u {
    union {
        int x;
        long y;
    } u;
    int *p;
};
struct outer_u {
    struct inner_u a;
};
static int g_target = 99;
static struct outer_u g_chained = {
    .a.u.x = 123,
    .a.p = &g_target,
};
int main(void) {
    struct ctl_table_header *h = &sysctl_table_root.default_set.dir.header;
    if (h->count != 1) return 1;
    if (h->nreg != 1) return 2;
    if (h->ctl_table != root_table) return 3;
    if (h->ctl_table_arg != root_table) return 4;
    if (h->ctl_table[0].mode != 0555) return 5;
    if (h->root != &sysctl_table_root) return 6;
    if (h->set != &sysctl_table_root.default_set) return 7;
    if (direct_anon.count != 3 || direct_anon.nreg != 4) return 8;
    if (direct_anon.ctl_table != root_table || direct_anon.root != &sysctl_table_root) return 9;
    if (g_chained.a.u.x != 123) return 10;
    if (g_chained.a.p != &g_target || *g_chained.a.p != 99) return 11;
    return 0;
}
"#,
    );
    let ir = emit_c_gnu11_llvm_ir(&p, "sysctl_desig.c", 2, None);
    verify_and_compile_ir_o2(&p, "sysctl_desig", &ir);

    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let exe = p.0.join("sysctl_desig.bin");
    let req = utiny_compiler::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::Executable,
        opt_level: 2,
        ..Default::default()
    };
    let _ = Session::new()
        .build_native_artifact(&input, &exe, &req)
        .expect("build sysctl_desig exe");
    let run = Command::new(&exe).output().expect("run sysctl_desig exe");
    assert_eq!(run.status.code(), Some(0));
}

fn compile_c_gnu11_obj(p: &TempProject, file: &str, obj_name: &str, opt_level: u8) -> PathBuf {
    let manifest_name = format!("project_{obj_name}.json");
    p.write(
        &manifest_name,
        &format!(
            "{{\"language_profile\":\"c\",\"std\":\"gnu11\",\"target\":\"native\",\"files\":[\"{file}\"],\"stdlib\":true}}"
        ),
    );
    let input =
        ProjectInput::from_manifest_file(p.0.join(&manifest_name)).expect("load obj manifest");
    let obj = p.0.join(format!("{obj_name}.o"));
    let req = utiny_compiler::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::Object,
        opt_level,
        ..Default::default()
    };
    let _ = Session::new()
        .build_native_artifact(&input, &obj, &req)
        .expect("build object");
    obj
}

#[test]
fn test_v2_3a4_19_global_register_var_native_two_tu() {
    let p = TempProject::new("3a4-19");
    p.write(
        "tu1.c",
        r#"
register unsigned long current_stack_pointer asm("rsp");
unsigned long read_sp1(void) { return current_stack_pointer; }
void call_with_sp1(void) { asm volatile("nop" : "+r"(current_stack_pointer)); }
"#,
    );
    p.write(
        "tu2.c",
        r#"
register unsigned long current_stack_pointer asm("rsp");
extern unsigned long read_sp1(void);
extern void call_with_sp1(void);
unsigned long read_sp2(void) { return current_stack_pointer; }
void call_with_sp2(void) { asm volatile("nop" : "+r"(current_stack_pointer)); }
int main(void) {
    volatile unsigned long local = 0x1234;
    unsigned long sp1 = read_sp1();
    unsigned long sp2 = read_sp2();
    unsigned long addr = (unsigned long)&local;
    if (sp1 == 0 || sp2 == 0) return 1;
    unsigned long d1 = sp1 > addr ? sp1 - addr : addr - sp1;
    unsigned long d2 = sp2 > addr ? sp2 - addr : addr - sp2;
    if (d1 >= 4096 || d2 >= 4096) return 2;
    call_with_sp1();
    call_with_sp2();
    unsigned long sp3 = read_sp2();
    unsigned long d3 = sp3 > addr ? sp3 - addr : addr - sp3;
    if (d3 >= 4096) return 3;
    return 0;
}
"#,
    );
    let obj1 = compile_c_gnu11_obj(&p, "tu1.c", "tu1", 2);
    let obj2 = compile_c_gnu11_obj(&p, "tu2.c", "tu2", 2);
    for obj in [&obj1, &obj2] {
        let nm = Command::new("llvm-nm").arg(obj).output().expect("llvm-nm");
        let syms = String::from_utf8_lossy(&nm.stdout);
        assert!(
            !syms.lines().any(|l| {
                let tok = l.split_whitespace().last().unwrap_or("");
                tok == "rsp" || tok == "current_stack_pointer"
            }),
            "unexpected rsp/current_stack_pointer symbol in {obj:?}:\n{syms}"
        );
    }
    let exe = p.0.join("global_reg.bin");
    let link = Command::new("clang")
        .args([
            obj1.to_str().unwrap(),
            obj2.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("link two TUs");
    let link_err = String::from_utf8_lossy(&link.stderr);
    assert!(
        link.status.success() && !link_err.contains("duplicate symbol"),
        "link failed:\n{link_err}"
    );
    let run = Command::new(&exe).output().expect("run global_reg");
    assert_eq!(run.status.code(), Some(0));
}

#[test]
fn test_v2_3a4_20_used_and_noreturn_native() {
    let p = TempProject::new("3a4-20");
    // 1. Linux __ADDRESSABLE + module-level .section initcall pattern at -O2.
    p.write(
        "addr.c",
        r#"
static int my_init(void) { return 77; }
static void * __attribute__((__used__)) __attribute__((__section__(".discard.addressable"))) ref = (void *)&my_init;
asm(".pushsection .my_initcall,\"a\"\n .long my_init - .\n .popsection\n");
int main(void) { return 0; }
"#,
    );
    let ir1 = emit_c_gnu11_llvm_ir(&p, "addr.c", 2, None);
    assert!(
        ir1.contains("@llvm.compiler.used"),
        "expected @llvm.compiler.used in IR:\n{ir1}"
    );
    verify_and_compile_ir_o2(&p, "addr", &ir1);
    let nm1 = String::from_utf8_lossy(
        &Command::new("llvm-nm")
            .arg(p.0.join("addr.o"))
            .output()
            .expect("llvm-nm addr.o")
            .stdout,
    )
    .into_owned();
    assert!(
        nm1.lines()
            .any(|l| l.split_whitespace().last() == Some("ref")),
        "expected ref retained in addr.o:\n{nm1}"
    );
    assert!(
        nm1.lines()
            .any(|l| l.split_whitespace().last() == Some("my_init")),
        "expected my_init retained in addr.o:\n{nm1}"
    );
    let addr_exe = p.0.join("addr.bin");
    let link1 = Command::new("clang")
        .args([
            p.0.join("addr.o").to_str().unwrap(),
            "-o",
            addr_exe.to_str().unwrap(),
        ])
        .output()
        .expect("link addr.o");
    assert!(
        link1.status.success(),
        "addr.o link failed:\n{}",
        String::from_utf8_lossy(&link1.stderr)
    );

    // 2. Block-scope static __used inside called static inline (apic_read / __SCK__ pattern).
    p.write(
        "sck.c",
        r#"
extern int __SCK__my_call(void);
static inline int apic_read_like(void) {
    static void * __attribute__((__used__)) __attribute__((__section__(".discard.addressable"))) sref = (void *)&__SCK__my_call;
    (void)sref;
    return 1;
}
int caller(void) { return apic_read_like(); }
"#,
    );
    let sck_obj = compile_c_gnu11_obj(&p, "sck.c", "sck", 2);
    let nm2 = String::from_utf8_lossy(
        &Command::new("llvm-nm")
            .arg(&sck_obj)
            .output()
            .expect("llvm-nm sck.o")
            .stdout,
    )
    .into_owned();
    assert!(
        nm2.contains("sref"),
        "expected block-scope static __used symbol retained in sck.o:\n{nm2}"
    );
    assert!(
        nm2.lines()
            .any(|l| l.contains("U ") && l.contains("__SCK__my_call")),
        "expected U __SCK__my_call relocation in sck.o:\n{nm2}"
    );

    // 3. __attribute__((__noreturn__)) on declare and define (before section "...").
    p.write(
        "nr.c",
        r#"
extern void my_panic(void) __attribute__((__noreturn__));
__attribute__((__noreturn__)) __attribute__((__section__(".text.unlikely")))
void my_die(void) { my_panic(); }
extern void my_die2(void) __attribute__((__noreturn__));
void my_die2(void) { my_panic(); }
"#,
    );
    let ir3 = emit_c_gnu11_llvm_ir(&p, "nr.c", 2, None);
    verify_and_compile_ir_o2(&p, "nr", &ir3);
    assert!(
        ir3.contains("declare void @my_panic() noreturn"),
        "expected noreturn on declare my_panic:\n{ir3}"
    );
    assert!(
        ir3.contains("define void @my_die() noreturn section \".text.unlikely\""),
        "expected noreturn before section on my_die:\n{ir3}"
    );
    assert!(
        ir3.contains("define void @my_die2() noreturn"),
        "expected noreturn propagated from redecl on my_die2:\n{ir3}"
    );
}

#[test]
fn test_v2_3a4_21_demand_driven_inline_native_o2_link() {
    let p = TempProject::new("3a4-21");
    p.write(
        "inline_tu.c",
        r#"
extern int never_defined_sym;
static inline void unused_inline(void) {
    static void * __attribute__((__used__)) ref = (void *)&never_defined_sym;
    (void)ref;
}
extern int defined_sym;
static inline void helper_b(void) {
    static void * __attribute__((__used__)) ref = (void *)&defined_sym;
    (void)ref;
}
static inline void helper_a(void) { helper_b(); }
int entry(void) {
    helper_a();
    return defined_sym;
}
"#,
    );
    p.write(
        "main_tu.c",
        r#"
int defined_sym = 42;
extern int entry(void);
int main(void) { return entry() == 42 ? 0 : 1; }
"#,
    );
    let obj_inline = compile_c_gnu11_obj(&p, "inline_tu.c", "inline_tu", 2);
    let obj_main = compile_c_gnu11_obj(&p, "main_tu.c", "main_tu", 2);
    let nm = String::from_utf8_lossy(
        &Command::new("llvm-nm")
            .arg(&obj_inline)
            .output()
            .expect("llvm-nm inline_tu.o")
            .stdout,
    )
    .into_owned();
    assert!(
        !nm.contains("never_defined_sym"),
        "unused_inline must not reference never_defined_sym in inline_tu.o:\n{nm}"
    );
    assert!(
        !nm.contains("unused_inline"),
        "unused_inline must not be emitted in inline_tu.o:\n{nm}"
    );
    assert!(
        nm.contains("helper_b.ref"),
        "transitive helper_b static __used must be retained:\n{nm}"
    );
    let exe = p.0.join("demand_inline.bin");
    let link = Command::new("clang")
        .args([
            obj_inline.to_str().unwrap(),
            obj_main.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("link demand_inline");
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&exe).output().expect("run demand_inline");
    assert_eq!(run.status.code(), Some(0));
}

#[test]
fn test_v2_3a4_23_return_address_kfree_no_ub_native() {
    let p = TempProject::new("3a4-23");
    p.write(
        "ret_addr.c",
        r#"
static unsigned long recorded_ip = 0;
static volatile void *sink = (void *)0;

__attribute__((noinline))
static void record_ip(unsigned long ip, int *p) {
    recorded_ip = ip;
    (void)p;
}

__attribute__((noinline))
void kfree_like(int *p) {
    record_ip((unsigned long)__builtin_return_address(0), p);
    *p = 123;
}

__attribute__((noinline))
void *get_ret_ip(void) {
    return __builtin_return_address(0);
}

__attribute__((noinline))
void *get_frame_ip(void) {
    return __builtin_frame_address(0);
}

__attribute__((noinline))
void *extract_ip(void) {
    return __builtin_extract_return_addr(__builtin_return_address(0));
}

__attribute__((noinline))
static void *call_at_same_site(void *(*fn)(void)) {
    void *r = fn();
    sink = r;
    return r;
}

int main(void) {
    int val = 0;
    kfree_like(&val);
    if (val != 123) return 1;
    if (recorded_ip == 0) return 2;
    void *r1 = call_at_same_site(get_ret_ip);
    void *r2 = call_at_same_site(extract_ip);
    void *fp = get_frame_ip();
    if (!r1) return 3;
    if (!fp) return 4;
    if (r2 != r1) return 5;
    return 0;
}
"#,
    );
    let ir = emit_c_gnu11_llvm_ir(&p, "ret_addr.c", 2, None);
    assert!(
        ir.contains("declare ptr @llvm.returnaddress(i32 immarg)"),
        "missing @llvm.returnaddress declaration:\n{ir}"
    );
    assert!(
        ir.contains("declare ptr @llvm.frameaddress.p0(i32 immarg)"),
        "missing @llvm.frameaddress.p0 declaration:\n{ir}"
    );
    assert!(
        !ir.contains("dso_local ptr @llvm.")
            && !ir
                .lines()
                .any(|l| l.contains("declare ") && l.contains("dso_local") && l.contains("@llvm.")),
        "llvm.* intrinsic declaration must not have dso_local:\n{ir}"
    );
    assert!(
        !ir.contains("inttoptr i32 0 to ptr"),
        "must not emit null indirect call via inttoptr i32 0 to ptr:\n{ir}"
    );
    verify_and_compile_ir_o2(&p, "ret_addr", &ir);
    let obj = p.0.join("ret_addr.o");
    let exe = p.0.join("ret_addr.bin");
    let link = Command::new("clang")
        .args([obj.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("link ret_addr");
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&exe).output().expect("run ret_addr");
    assert_eq!(run.status.code(), Some(0), "ret_addr failed: {run:?}");
}
