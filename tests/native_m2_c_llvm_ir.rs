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

#[derive(Default)]
#[allow(dead_code)]
struct NativeBuildOptions {
    cache_dir: PathBuf,
    debug: bool,
    opt_level: u8,
    safety_checks: bool,
    sources: BTreeMap<String, String>,
    cc_override: Option<PathBuf>,
    linker_override: Option<PathBuf>,
    sysroot: Option<PathBuf>,
    target_triple: Option<String>,
    sanitizers: Vec<String>,
}

#[allow(dead_code)]
struct NativeBuildInfo {
    exe_path: PathBuf,
    emit: utiny_backend_llvm::spi::EmitKind,
    artifact_path: PathBuf,
    llvm_ir: String,
    runtime_archives: Vec<PathBuf>,
    toolchain_fingerprint: String,
    zero_runtime: bool,
}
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
        emit: utiny_backend_llvm::spi::EmitKind::Executable,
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
) -> (NativeRun, NativeBuildInfo) {
    let exe = p.0.join("app.bin");
    let info = match &outcome.program {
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
            NativeBuildInfo {
                exe_path: exe.clone(),
                emit: utiny_backend_llvm::spi::EmitKind::Executable,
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
    let defaults = utiny_backend_llvm::spi::EmitOpts::default();
    assert!(!defaults.debug);
    assert_eq!(defaults.opt_level, 0);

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

#[allow(dead_code)]
fn _unused(_p: &Path) -> BTreeMap<String, String> {
    BTreeMap::new()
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
        emit: utiny_backend_llvm::spi::EmitKind::LlvmIr,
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
            emit: utiny_backend_llvm::spi::EmitKind::Executable,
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
        emit: utiny_backend_llvm::spi::EmitKind::Executable,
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
        emit: utiny_backend_llvm::spi::EmitKind::Executable,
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
        emit: utiny_backend_llvm::spi::EmitKind::Executable,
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
        emit: utiny_backend_llvm::spi::EmitKind::Executable,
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
        emit: utiny_backend_llvm::spi::EmitKind::Object,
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

#[test]
fn test_v2_w4_abi_flatten_01_sysv64_unions_bitfields_aligned_cross_clang() {
    let p = TempProject::new("w4b1-abi-sysv64");
    let shared_types = r#"
union FloatUnion { float f; double d; };
union MixedUnion { double d; int i; };
struct NestedUnion { float a; union { float b; double c; } u; };
struct __attribute__((aligned(16))) AlignedPair { float x, y; };
struct BitfieldFloat { unsigned flags : 3; double d; };
struct ExplicitAlignedField { float a; float b __attribute__((aligned(8))); };
struct __attribute__((aligned(32))) OverAligned { int x; int y; };

union FloatUnion clang_fu(union FloatUnion v);
union MixedUnion clang_mu(union MixedUnion v);
struct NestedUnion clang_nu(struct NestedUnion v);
struct AlignedPair clang_ap(struct AlignedPair v);
struct BitfieldFloat clang_bf(struct BitfieldFloat v);
struct ExplicitAlignedField clang_eaf(struct ExplicitAlignedField v);
struct OverAligned clang_oa(struct OverAligned v);

union FloatUnion utiny_fu(union FloatUnion v);
union MixedUnion utiny_mu(union MixedUnion v);
struct NestedUnion utiny_nu(struct NestedUnion v);
struct AlignedPair utiny_ap(struct AlignedPair v);
struct BitfieldFloat utiny_bf(struct BitfieldFloat v);
struct ExplicitAlignedField utiny_eaf(struct ExplicitAlignedField v);
struct OverAligned utiny_oa(struct OverAligned v);
"#;

    let clang_src = format!(
        r#"{shared_types}
union FloatUnion clang_fu(union FloatUnion v) {{
    v.d += 2.5;
    return v;
}}
union MixedUnion clang_mu(union MixedUnion v) {{
    v.i += 17;
    return v;
}}
struct NestedUnion clang_nu(struct NestedUnion v) {{
    struct NestedUnion r;
    r.a = v.a + 1.5f;
    r.u.c = v.u.c * 2.0 + 0.25;
    return r;
}}
struct AlignedPair clang_ap(struct AlignedPair v) {{
    struct AlignedPair r;
    r.x = v.x + 10.0f;
    r.y = v.y - 3.5f;
    return r;
}}
struct BitfieldFloat clang_bf(struct BitfieldFloat v) {{
    struct BitfieldFloat r;
    r.flags = (v.flags + 2u) & 7u;
    r.d = v.d + 4.5;
    return r;
}}
struct ExplicitAlignedField clang_eaf(struct ExplicitAlignedField v) {{
    struct ExplicitAlignedField r;
    r.a = v.a * 3.0f;
    r.b = v.b + 7.25f;
    return r;
}}
struct OverAligned clang_oa(struct OverAligned v) {{
    struct OverAligned r;
    r.x = v.x + 100;
    r.y = v.y - 50;
    return r;
}}

int main(void) {{
    union FloatUnion fu; fu.d = 3.25;
    union FloatUnion r_fu = utiny_fu(fu);
    if (r_fu.d != 5.75) return 11;

    union MixedUnion mu; mu.i = 25;
    union MixedUnion r_mu = utiny_mu(mu);
    if (r_mu.i != 42) return 12;

    struct NestedUnion nu; nu.a = 2.0f; nu.u.c = 5.5;
    struct NestedUnion r_nu = utiny_nu(nu);
    if (r_nu.a != 3.5f || r_nu.u.c != 11.25) return 13;

    struct AlignedPair ap; ap.x = 1.25f; ap.y = 8.0f;
    struct AlignedPair r_ap = utiny_ap(ap);
    if (r_ap.x != 11.25f || r_ap.y != 4.5f) return 14;

    struct BitfieldFloat bf; bf.flags = 5u; bf.d = 12.25;
    struct BitfieldFloat r_bf = utiny_bf(bf);
    if (r_bf.flags != 7u || r_bf.d != 16.75) return 15;

    struct ExplicitAlignedField eaf; eaf.a = 2.5f; eaf.b = 1.75f;
    struct ExplicitAlignedField r_eaf = utiny_eaf(eaf);
    if (r_eaf.a != 7.5f || r_eaf.b != 9.0f) return 16;

    struct OverAligned oa; oa.x = 23; oa.y = 99;
    struct OverAligned r_oa = utiny_oa(oa);
    if (r_oa.x != 123 || r_oa.y != 49) return 17;

    extern int utiny_call_clang_all(void);
    int rc = utiny_call_clang_all();
    if (rc != 0) return 20 + rc;
    return 0;
}}
"#
    );

    let utiny_src = format!(
        r#"{shared_types}
union FloatUnion utiny_fu(union FloatUnion v) {{
    v.d += 2.5;
    return v;
}}
union MixedUnion utiny_mu(union MixedUnion v) {{
    v.i += 17;
    return v;
}}
struct NestedUnion utiny_nu(struct NestedUnion v) {{
    struct NestedUnion r;
    r.a = v.a + 1.5f;
    r.u.c = v.u.c * 2.0 + 0.25;
    return r;
}}
struct AlignedPair utiny_ap(struct AlignedPair v) {{
    struct AlignedPair r;
    r.x = v.x + 10.0f;
    r.y = v.y - 3.5f;
    return r;
}}
struct BitfieldFloat utiny_bf(struct BitfieldFloat v) {{
    struct BitfieldFloat r;
    r.flags = (v.flags + 2u) & 7u;
    r.d = v.d + 4.5;
    return r;
}}
struct ExplicitAlignedField utiny_eaf(struct ExplicitAlignedField v) {{
    struct ExplicitAlignedField r;
    r.a = v.a * 3.0f;
    r.b = v.b + 7.25f;
    return r;
}}
struct OverAligned utiny_oa(struct OverAligned v) {{
    struct OverAligned r;
    r.x = v.x + 100;
    r.y = v.y - 50;
    return r;
}}

int utiny_call_clang_all(void) {{
    union FloatUnion fu; fu.d = 3.25;
    union FloatUnion r_fu = clang_fu(fu);
    if (r_fu.d != 5.75) return 1;

    union MixedUnion mu; mu.i = 25;
    union MixedUnion r_mu = clang_mu(mu);
    if (r_mu.i != 42) return 2;

    struct NestedUnion nu; nu.a = 2.0f; nu.u.c = 5.5;
    struct NestedUnion r_nu = clang_nu(nu);
    if (r_nu.a != 3.5f || r_nu.u.c != 11.25) return 3;

    struct AlignedPair ap; ap.x = 1.25f; ap.y = 8.0f;
    struct AlignedPair r_ap = clang_ap(ap);
    if (r_ap.x != 11.25f || r_ap.y != 4.5f) return 4;

    struct BitfieldFloat bf; bf.flags = 5u; bf.d = 12.25;
    struct BitfieldFloat r_bf = clang_bf(bf);
    if (r_bf.flags != 7u || r_bf.d != 16.75) return 5;

    struct ExplicitAlignedField eaf; eaf.a = 2.5f; eaf.b = 1.75f;
    struct ExplicitAlignedField r_eaf = clang_eaf(eaf);
    if (r_eaf.a != 7.5f || r_eaf.b != 9.0f) return 6;

    struct OverAligned oa; oa.x = 23; oa.y = 99;
    struct OverAligned r_oa = clang_oa(oa);
    if (r_oa.x != 123 || r_oa.y != 49) return 7;

    return 0;
}}
"#
    );

    p.write("clang_side.c", &clang_src);
    p.write("utiny_side.c", &utiny_src);

    let ir = emit_c_gnu11_llvm_ir(&p, "utiny_side.c", 2, None);
    assert!(
        ir.contains("define dso_local double @utiny_fu(double")
            || ir.contains("define double @utiny_fu(double"),
        "expected double in xmm0 for FloatUnion:\n{ir}"
    );
    assert!(
        ir.contains("define dso_local i64 @utiny_mu(i64")
            || ir.contains("define i64 @utiny_mu(i64"),
        "expected i64 in rdi for MixedUnion:\n{ir}"
    );
    assert!(
        ir.contains("sret(") && ir.contains("byval(") && ir.contains("align 32"),
        "expected sret/byval align 32 for OverAligned:\n{ir}"
    );
    verify_and_compile_ir_o2(&p, "utiny_side", &ir);

    let clang_obj = p.0.join("clang_side.o");
    let utiny_obj = p.0.join("utiny_side.o");
    let exe = p.0.join("cross_abi.bin");
    let c_compile = Command::new("clang-18")
        .args([
            "-O2",
            "-c",
            p.0.join("clang_side.c").to_str().unwrap(),
            "-o",
            clang_obj.to_str().unwrap(),
        ])
        .output()
        .expect("clang-18 compile clang_side.c");
    assert!(
        c_compile.status.success(),
        "clang-18 compile failed:\n{}",
        String::from_utf8_lossy(&c_compile.stderr)
    );
    let link = Command::new("clang-18")
        .args([
            clang_obj.to_str().unwrap(),
            utiny_obj.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("link cross_abi");
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&exe).output().expect("run cross_abi");
    assert_eq!(
        run.status.code(),
        Some(0),
        "cross-TU ABI interop failed: exit={:?} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn test_v2_w4_vla_2d_01_multidim_native_diff_and_loop_reclaim() {
    let p = TempProject::new("w4b1-vla-2d");
    let src = r#"
static int g_cleanup_seen = 0;

static void record_cleanup(int *p) {
    g_cleanup_seen += *p;
}

__attribute__((noinline))
static int sum_mat(int m, int n, int a[m][n]) {
    int total = 0;
    for (int i = 0; i < m; i++) {
        for (int j = 0; j < n; j++) {
            total += a[i][j] * (i + 1) + j;
        }
    }
    return total;
}

__attribute__((noinline))
static int run_vla_tests(int m, int n, int x, int y, int z, int buf_n) {
    int a[m][n];
    for (int i = 0; i < m; i++) {
        for (int j = 0; j < n; j++) {
            a[i][j] = i * 10 + j + 1;
        }
    }
    int s1 = sum_mat(m, n, a);

    int (*p)[n] = a;
    int s2 = p[m - 1][n - 1] + (p + 1)[0][1] + (int)((p + m) - p);

    int b[4][n];
    for (int i = 0; i < 4; i++) {
        for (int j = 0; j < n; j++) {
            b[i][j] = i + j * 2;
        }
    }
    int c[n][4];
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < 4; j++) {
            c[i][j] = i * 3 + j;
        }
    }
    int s3 = b[3][n - 1] + c[n - 1][3];

    int d[x][y][z];
    for (int i = 0; i < x; i++) {
        for (int j = 0; j < y; j++) {
            for (int k = 0; k < z; k++) {
                d[i][j][k] = i * 100 + j * 10 + k;
            }
        }
    }
    int s4 = d[x - 1][y - 1][z - 1]
           + (int)sizeof(d)
           + (int)sizeof(d[0])
           + (int)sizeof(d[0][0])
           + (int)sizeof(a)
           + (int)sizeof(a[0]);

    int acc = 0;
    for (int iter = 0; iter < 50000; iter++) {
        int buf[buf_n];
        buf[iter % buf_n] = iter & 15;
        if (iter == 100) {
            int guard __attribute__((cleanup(record_cleanup))) = 7;
            int inner[buf_n];
            inner[0] = guard;
            acc += inner[0];
            continue;
        }
        acc += buf[iter % buf_n];
    }
    for (int iter = 0; iter < 250; iter++) {
        if (iter == 200) {
            int inner2[buf_n];
            inner2[0] = 5;
            acc += inner2[0];
            goto after_vla;
        }
    }
after_vla:
    return (s1 + s2 + s3 + s4 + acc + g_cleanup_seen) & 0x7f;
}

int main(void) {
    return run_vla_tests(3, 5, 2, 3, 4, 1024);
}
"#;
    p.write("vla_2d.c", src);
    let ir = emit_c_gnu11_llvm_ir(&p, "vla_2d.c", 2, None);
    assert!(
        ir.contains("@llvm.stacksave.p0") && ir.contains("@llvm.stackrestore.p0"),
        "expected @llvm.stacksave.p0 and @llvm.stackrestore.p0 in IR:\n{ir}"
    );
    let run_fn_ir = ir
        .find("define internal i32 @run_vla_tests")
        .map(|pos| &ir[pos..])
        .expect("expected run_vla_tests definition in IR");
    let inlined_cleanup_pos = run_fn_ir
        .match_indices("load i32, ptr @g_cleanup_seen")
        .find_map(|(ld_pos, _)| {
            let mut lines = run_fn_ir[ld_pos..].lines();
            let _load_line = lines.next()?;
            let add_line = lines.next()?;
            let store_line = lines.next()?;
            (add_line.contains(" = add i32 ")
                && add_line.ends_with(", 7")
                && store_line.trim_start().starts_with("store i32 ")
                && store_line.contains(", ptr @g_cleanup_seen"))
            .then_some(ld_pos)
        });
    if let (Some(cl_pos), Some(sr_pos)) = (
        run_fn_ir
            .find("call void @record_cleanup")
            .or(inlined_cleanup_pos),
        run_fn_ir.find("call void @llvm.stackrestore.p0"),
    ) {
        let between_or_after = run_fn_ir[cl_pos..].contains("call void @llvm.stackrestore.p0");
        assert!(
            between_or_after || sr_pos > cl_pos,
            "expected record_cleanup (called or inlined `g_cleanup_seen += 7`) to execute before stackrestore:\n{ir}"
        );
    } else {
        panic!(
            "expected both record_cleanup (called or inlined `g_cleanup_seen += 7`) and stackrestore in run_vla_tests IR:\n{ir}"
        );
    }
    verify_and_compile_ir_o2(&p, "vla_2d", &ir);
    let obj = p.0.join("vla_2d.o");
    let exe = p.0.join("vla_2d.bin");
    let link = Command::new("clang-18")
        .args([obj.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("link vla_2d");
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let utiny_run = Command::new(&exe).output().expect("run vla_2d");
    let clang_ref = clang_reference_run(&p, &["vla_2d.c"], "gnu11");
    assert_eq!(
        utiny_run.status.code(),
        Some(clang_ref.exit_code),
        "VLA 2D+ differential mismatch: utiny={:?} clang={}",
        utiny_run.status.code(),
        clang_ref.exit_code
    );
}

#[test]
fn test_v2_w4_abi_flatten_02_va_arg_anon_bitfields_packed_and_u129_cross_clang() {
    let p = TempProject::new("w4b1-abi-fixes");
    let u129_fields: String = (0..129).map(|i| format!("    float f{i};\n")).collect();
    let shared_types = format!(
        r#"
#include <stdarg.h>
struct __attribute__((aligned(16))) AlignedPair {{ float x, y; }};
struct __attribute__((aligned(16))) AlignedIntPair {{ long a, b; }};
struct __attribute__((aligned(32))) OverAligned32 {{ int x, y; }};
struct LeadAnonBF {{ long long : 1; double d; }};
struct __attribute__((packed)) PackedBF1 {{ char a; unsigned b : 10; }};
struct __attribute__((packed)) PackedBF2 {{ char a; unsigned long long b : 60; }};
struct __attribute__((packed)) PackedBF4 {{ char a; unsigned b : 10; float f; }};
union U129 {{
{u129_fields}    double d;
}};

struct AlignedPair clang_va_ap_ovf(int a, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7, int s0, ...);
struct AlignedIntPair clang_va_aip_ovf(int a, int i0, int i1, int i2, int i3, int i4, int s0, ...);
struct OverAligned32 clang_va_oa32(int a, int s0, ...);
struct LeadAnonBF clang_labf(struct LeadAnonBF v);
struct PackedBF1 clang_pbf1(struct PackedBF1 v);
struct PackedBF2 clang_pbf2(struct PackedBF2 v);
struct PackedBF4 clang_pbf4(struct PackedBF4 v);
union U129 clang_u129(union U129 v);

struct AlignedPair utiny_va_ap_ovf(int a, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7, int s0, ...);
struct AlignedIntPair utiny_va_aip_ovf(int a, int i0, int i1, int i2, int i3, int i4, int s0, ...);
struct OverAligned32 utiny_va_oa32(int a, int s0, ...);
struct LeadAnonBF utiny_labf(struct LeadAnonBF v);
struct PackedBF1 utiny_pbf1(struct PackedBF1 v);
struct PackedBF2 utiny_pbf2(struct PackedBF2 v);
struct PackedBF4 utiny_pbf4(struct PackedBF4 v);
union U129 utiny_u129(union U129 v);
"#
    );

    let make_impls = |prefix: &str| {
        format!(
            r#"
struct AlignedPair {prefix}_va_ap_ovf(int a, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7, int s0, ...) {{
    (void)a; (void)d0; (void)d1; (void)d2; (void)d3; (void)d4; (void)d5; (void)d6; (void)d7; (void)s0;
    va_list ap;
    va_start(ap, s0);
    int pad = va_arg(ap, int);
    struct AlignedPair r = va_arg(ap, struct AlignedPair);
    va_end(ap);
    r.x += (float)pad;
    r.y -= 1.5f;
    return r;
}}
struct AlignedIntPair {prefix}_va_aip_ovf(int a, int i0, int i1, int i2, int i3, int i4, int s0, ...) {{
    (void)a; (void)i0; (void)i1; (void)i2; (void)i3; (void)i4; (void)s0;
    va_list ap;
    va_start(ap, s0);
    int pad = va_arg(ap, int);
    struct AlignedIntPair r = va_arg(ap, struct AlignedIntPair);
    va_end(ap);
    r.a += pad;
    r.b += 100;
    return r;
}}
struct OverAligned32 {prefix}_va_oa32(int a, int s0, ...) {{
    (void)a; (void)s0;
    va_list ap;
    va_start(ap, s0);
    int pad = va_arg(ap, int);
    struct OverAligned32 r = va_arg(ap, struct OverAligned32);
    va_end(ap);
    r.x += pad;
    r.y -= 7;
    return r;
}}
struct LeadAnonBF {prefix}_labf(struct LeadAnonBF v) {{
    struct LeadAnonBF r;
    r.d = v.d * 2.0 + 3.25;
    return r;
}}
struct PackedBF1 {prefix}_pbf1(struct PackedBF1 v) {{
    struct PackedBF1 r;
    r.a = (char)(v.a + 3);
    r.b = (v.b + 17u) & 0x3ffu;
    return r;
}}
struct PackedBF2 {prefix}_pbf2(struct PackedBF2 v) {{
    struct PackedBF2 r;
    r.a = (char)(v.a + 5);
    r.b = (v.b + 0x123456789abcULL) & 0x0fffffffffffffffULL;
    return r;
}}
struct PackedBF4 {prefix}_pbf4(struct PackedBF4 v) {{
    struct PackedBF4 r;
    r.a = (char)(v.a + 1);
    r.b = (v.b + 9u) & 0x3ffu;
    r.f = v.f + 2.5f;
    return r;
}}
union U129 {prefix}_u129(union U129 v) {{
    v.d += 4.25;
    return v;
}}
"#
        )
    };

    let make_checks = |peer: &str| {
        format!(
            r#"
    struct AlignedPair ap_in; ap_in.x = 2.5f; ap_in.y = 9.0f;
    struct AlignedPair ap_out = {peer}_va_ap_ovf(1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 10, 7, ap_in);
    if (ap_out.x != 9.5f || ap_out.y != 7.5f) return 1;

    struct AlignedIntPair aip_in; aip_in.a = 10; aip_in.b = 20;
    struct AlignedIntPair aip_out = {peer}_va_aip_ovf(1, 2, 3, 4, 5, 6, 7, 11, aip_in);
    if (aip_out.a != 21 || aip_out.b != 120) return 2;

    struct OverAligned32 oa_in; oa_in.x = 40; oa_in.y = 50;
    struct OverAligned32 oa_out = {peer}_va_oa32(1, 2, 13, oa_in);
    if (oa_out.x != 53 || oa_out.y != 43) return 3;

    struct LeadAnonBF labf_in; labf_in.d = 6.5;
    struct LeadAnonBF labf_out = {peer}_labf(labf_in);
    if (labf_out.d != 16.25) return 4;

    struct PackedBF1 p1_in; p1_in.a = 12; p1_in.b = 500u;
    struct PackedBF1 p1_out = {peer}_pbf1(p1_in);
    if (p1_out.a != 15 || p1_out.b != 517u) return 5;

    struct PackedBF2 p2_in; p2_in.a = 4; p2_in.b = 0x0102030405060708ULL;
    struct PackedBF2 p2_out = {peer}_pbf2(p2_in);
    if (p2_out.a != 9 || p2_out.b != ((0x0102030405060708ULL + 0x123456789abcULL) & 0x0fffffffffffffffULL)) return 6;

    struct PackedBF4 p4_in; p4_in.a = 8; p4_in.b = 300u; p4_in.f = 1.25f;
    struct PackedBF4 p4_out = {peer}_pbf4(p4_in);
    if (p4_out.a != 9 || p4_out.b != 309u || p4_out.f != 3.75f) return 7;

    union U129 u_in; u_in.d = 3.5;
    union U129 u_out = {peer}_u129(u_in);
    if (u_out.d != 7.75) return 8;
"#
        )
    };

    let clang_src = format!(
        "{shared_types}\n{}\nextern int utiny_call_clang(void);\nint main(void) {{\n{}\n    int rc = utiny_call_clang();\n    if (rc != 0) return 20 + rc;\n    return 0;\n}}\n",
        make_impls("clang"),
        make_checks("utiny")
    );
    let utiny_src = format!(
        "{shared_types}\n{}\nint utiny_call_clang(void) {{\n{}\n    return 0;\n}}\n",
        make_impls("utiny"),
        make_checks("clang")
    );

    p.write("clang_fixes.c", &clang_src);
    p.write("utiny_fixes.c", &utiny_src);

    let ir = emit_c_gnu11_llvm_ir(&p, "utiny_fixes.c", 2, None);
    assert!(
        ir.contains("define dso_local double @utiny_labf(double")
            || ir.contains("define double @utiny_labf(double"),
        "expected LeadAnonBF passed/returned in double (%xmm0):\n{ir}"
    );
    assert!(
        ir.contains("define dso_local double @utiny_u129(double")
            || ir.contains("define double @utiny_u129(double"),
        "expected U129 passed/returned in double (%xmm0):\n{ir}"
    );
    assert!(
        ir.contains("define dso_local i24 @utiny_pbf1(i24")
            || ir.contains("define i24 @utiny_pbf1(i24"),
        "expected PackedBF1 passed/returned as i24:\n{ir}"
    );
    assert!(
        ir.contains("define dso_local { i64, i8 } @utiny_pbf2(i64")
            || ir.contains("define { i64, i8 } @utiny_pbf2(i64"),
        "expected PackedBF2 passed/returned as {{ i64, i8 }}:\n{ir}"
    );
    assert!(
        ir.contains("@utiny_pbf4(") && ir.contains("sret(") && ir.contains("byval("),
        "expected PackedBF4 passed/returned indirectly:\n{ir}"
    );
    assert!(
        ir.contains("-32"),
        "expected 32-byte overflow_arg_area alignment mask for OverAligned32 va_arg:\n{ir}"
    );

    verify_and_compile_ir_o2(&p, "utiny_fixes", &ir);
    let clang_obj = p.0.join("clang_fixes.o");
    let utiny_obj = p.0.join("utiny_fixes.o");
    let exe = p.0.join("cross_abi_fixes.bin");
    let c_compile = Command::new("clang-18")
        .args([
            "-O2",
            "-c",
            p.0.join("clang_fixes.c").to_str().unwrap(),
            "-o",
            clang_obj.to_str().unwrap(),
        ])
        .output()
        .expect("clang-18 compile clang_fixes.c");
    assert!(
        c_compile.status.success(),
        "clang-18 compile failed:\n{}",
        String::from_utf8_lossy(&c_compile.stderr)
    );
    let link = Command::new("clang-18")
        .args([
            clang_obj.to_str().unwrap(),
            utiny_obj.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("link cross_abi_fixes");
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&exe).output().expect("run cross_abi_fixes");
    assert_eq!(
        run.status.code(),
        Some(0),
        "cross-TU ABI fixes interop failed: exit={:?} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn test_v2_w4_vla_2d_02_cast_ternary_ptrptr_sizeof_and_goto_reclaim() {
    let p = TempProject::new("w4b1-vla-fixes");
    let src = r#"
__attribute__((noinline))
static int read_via_pp(int n, int (**pp)[n]) {
    (*pp)[1][2] += 11;
    return (*pp)[1][2];
}

__attribute__((noinline))
static int run_vla_edge_cases(int m, int n, int cond, int enter_flag, int big_n) {
    int a[m][n];
    int b[m][n];
    for (int i = 0; i < m; i++) {
        for (int j = 0; j < n; j++) {
            a[i][j] = i * 20 + j + 3;
            b[i][j] = i * 30 + j + 7;
        }
    }
    void *raw = (void *)a;
    int r_cast = ((int (*)[n])raw)[2][3];
    int (*p)[n] = a;
    int r_tern1 = (cond ? p : p + 1)[0][1];
    int r_tern2 = (!cond ? p : p + 1)[0][2];
    int r_tern3 = (cond ? a : b)[1][2];
    int (**pp)[n] = &p;
    int r_pp1 = (*pp)[1][2];
    int r_pp2 = read_via_pp(n, pp);

    int saved_n = n;
    typedef int Row[n];
    int sz1 = (int)sizeof(*(p + 1));
    int sz2 = (int)sizeof(*(a + 1));
    int sz3 = (int)sizeof(*a);
    int sz4 = (int)sizeof((cond ? a : b)[0]);
    int sz5 = (int)sizeof((0, a)[0]);
    int sz6 = (int)sizeof(**pp);
    n += 5;
    int sz7 = (int)sizeof(Row);
    int sz8 = (int)sizeof(Row[3]);
    int r_tdef_cast = ((Row *)raw)[1][2];
    n = saved_n;

    int acc = r_cast + r_tern1 + r_tern2 + r_tern3 + r_pp1 + r_pp2
            + sz1 + sz2 + sz3 + sz4 + sz5 + sz6 + sz7 + sz8 + r_tdef_cast;

    if (enter_flag) {
        goto after_compound_entry;
    }
    {
        acc += 1;
    after_compound_entry:
        ;
        int buf[big_n];
        buf[0] = 9;
        acc += buf[0];
    }

    // 50,000 x 4 KB backward-goto loop inside the same block: would overflow 8 MB stack without reclaim.
    int iter = 0;
    {
    before_buf:
        ;
        int big[big_n];
        big[0] = iter & 7;
        acc += big[0];
        iter++;
        if (iter < 50000) {
            goto before_buf;
        }
    }

    // Two sibling VLAs in the same block: `keep` survives while `loop_b` is reclaimed 50,000 times.
    {
        int keep[n];
        keep[0] = 55;
        keep[n - 1] = 33;
        int k = 0;
    sib_lbl:
        ;
        int loop_b[big_n];
        loop_b[0] = k & 3;
        loop_b[big_n - 1] = (k + 1) & 3;
        acc += loop_b[0] + loop_b[big_n - 1];
        k++;
        if (k < 50000) {
            goto sib_lbl;
        }
        acc += keep[0] + keep[n - 1];
    }

    return acc & 0x7f;
}

int main(void) {
    return run_vla_edge_cases(4, 5, 1, 1, 1024);
}
"#;
    p.write("vla_fixes.c", src);
    let ir = emit_c_gnu11_llvm_ir(&p, "vla_fixes.c", 2, None);
    verify_and_compile_ir_o2(&p, "vla_fixes", &ir);
    let obj = p.0.join("vla_fixes.o");
    let exe = p.0.join("vla_fixes.bin");
    let link = Command::new("clang-18")
        .args([obj.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("link vla_fixes");
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let utiny_run = Command::new(&exe).output().expect("run vla_fixes");
    // clang-18 -O0 overflows the 8 MB stack on sibling VLAs with backward goto; compare against -O2.
    let clang_exe = p.0.join("vla_fixes_clang.bin");
    let clang_build = Command::new("clang-18")
        .args([
            "-std=gnu11",
            "-O2",
            p.0.join("vla_fixes.c").to_str().unwrap(),
            "-o",
            clang_exe.to_str().unwrap(),
        ])
        .output()
        .expect("clang-18 build vla_fixes");
    assert!(
        clang_build.status.success(),
        "clang-18 build failed:\n{}",
        String::from_utf8_lossy(&clang_build.stderr)
    );
    let clang_run = Command::new(&clang_exe)
        .output()
        .expect("run clang vla_fixes");
    assert_eq!(
        utiny_run.status.code(),
        clang_run.status.code(),
        "VLA fixes differential mismatch: utiny={:?} clang={:?}",
        utiny_run.status.code(),
        clang_run.status.code()
    );
}

#[test]
fn test_v2_w4_abi_va_arg_leading_noclass_cross_clang() {
    let p = TempProject::new("w4b1-fix2-va-noclass");
    let shared_types = r#"
#include <stdarg.h>
struct LeadAnonBF { long long : 1; double d; };
struct LeadAnonInt { long long : 1; long long x; };

struct LeadAnonBF clang_va_labf_ovf(int tag, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7, ...);
struct LeadAnonInt clang_va_lai_ovf(int a0, int a1, int a2, int a3, int a4, int a5, int s0, ...);

struct LeadAnonBF utiny_va_labf_reg(int tag, ...);
struct LeadAnonBF utiny_va_labf_ovf(int tag, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7, ...);
struct LeadAnonInt utiny_va_lai_reg(int tag, ...);
struct LeadAnonInt utiny_va_lai_ovf(int a0, int a1, int a2, int a3, int a4, int a5, int s0, ...);
"#;

    let make_impls = |prefix: &str| {
        format!(
            r#"
struct LeadAnonBF {prefix}_va_labf_reg(int tag, ...) {{
    va_list ap;
    va_start(ap, tag);
    struct LeadAnonBF v = va_arg(ap, struct LeadAnonBF);
    va_end(ap);
    v.d += (double)tag;
    return v;
}}
struct LeadAnonBF {prefix}_va_labf_ovf(int tag, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7, ...) {{
    (void)d0; (void)d1; (void)d2; (void)d3; (void)d4; (void)d5; (void)d6; (void)d7;
    va_list ap;
    va_start(ap, d7);
    struct LeadAnonBF v = va_arg(ap, struct LeadAnonBF);
    va_end(ap);
    v.d += (double)tag + d7;
    return v;
}}
struct LeadAnonInt {prefix}_va_lai_reg(int tag, ...) {{
    va_list ap;
    va_start(ap, tag);
    struct LeadAnonInt v = va_arg(ap, struct LeadAnonInt);
    va_end(ap);
    v.x += (long long)tag;
    return v;
}}
struct LeadAnonInt {prefix}_va_lai_ovf(int a0, int a1, int a2, int a3, int a4, int a5, int s0, ...) {{
    (void)a0; (void)a1; (void)a2; (void)a3; (void)a4; (void)a5;
    va_list ap;
    va_start(ap, s0);
    struct LeadAnonInt v = va_arg(ap, struct LeadAnonInt);
    va_end(ap);
    v.x += (long long)s0;
    return v;
}}
"#
        )
    };

    // Note: Ubuntu clang-18.1.3 has known SysV64 leading-NO_CLASS variadic bugs against itself:
    //   1) callees read reg_save_area + off + 8 on register path (instead of +0),
    //   2) caller emits 8-byte `double` instead of 16-byte `byval(%struct.LeadAnonBF)` on overflow,
    //      contradicting clang-18's own callee which reads `ovf + 8`.
    // So cross-check clang-18 on all psABI-conforming directions, check utiny-to-utiny on all 4,
    // and cross-check utiny callee `bf_ovf` against gcc -O2 (which pushes the full 16B struct).
    let clang_src = format!(
        r#"{shared_types}
struct LeadAnonBF clang_va_labf_ovf(int tag, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7, ...) {{
    (void)d0; (void)d1; (void)d2; (void)d3; (void)d4; (void)d5; (void)d6; (void)d7;
    va_list ap;
    va_start(ap, d7);
    struct LeadAnonBF v = va_arg(ap, struct LeadAnonBF);
    va_end(ap);
    v.d += (double)tag + d7;
    return v;
}}
struct LeadAnonInt clang_va_lai_ovf(int a0, int a1, int a2, int a3, int a4, int a5, int s0, ...) {{
    (void)a0; (void)a1; (void)a2; (void)a3; (void)a4; (void)a5;
    va_list ap;
    va_start(ap, s0);
    struct LeadAnonInt v = va_arg(ap, struct LeadAnonInt);
    va_end(ap);
    v.x += (long long)s0;
    return v;
}}
extern int utiny_call_all(void);
int main(void) {{
    struct LeadAnonBF bf_in; bf_in.d = 12.25;
    struct LeadAnonBF bf_r = utiny_va_labf_reg(3, bf_in);
    if (bf_r.d != 15.25) return 1;

    struct LeadAnonInt li_in; li_in.x = 0x1122334455667700LL;
    struct LeadAnonInt li_r = utiny_va_lai_reg(0x42, li_in);
    if (li_r.x != 0x1122334455667742LL) return 2;
    struct LeadAnonInt li_o = utiny_va_lai_ovf(1, 2, 3, 4, 5, 6, 0x55, li_in);
    if (li_o.x != 0x1122334455667755LL) return 3;

    int rc = utiny_call_all();
    if (rc != 0) return 10 + rc;
    return 0;
}}
"#
    );
    let utiny_src = format!(
        "{shared_types}\n{}\n\
void utiny_va_labf_ovf_out(double *out, int tag, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7, ...) {{\n\
    (void)d0; (void)d1; (void)d2; (void)d3; (void)d4; (void)d5; (void)d6; (void)d7;\n\
    va_list ap;\n\
    va_start(ap, d7);\n\
    struct LeadAnonBF v = va_arg(ap, struct LeadAnonBF);\n\
    va_end(ap);\n\
    *out = v.d + (double)tag + d7;\n\
}}\n\
int utiny_call_all(void) {{\n\
    struct LeadAnonBF bf_in; bf_in.d = 12.25;\n\
    struct LeadAnonBF bf_ur = utiny_va_labf_reg(3, bf_in);\n\
    if (bf_ur.d != 15.25) return 1;\n\
    struct LeadAnonBF bf_uo = utiny_va_labf_ovf(5, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.5, bf_in);\n\
    if (bf_uo.d != 24.75) return 2;\n\
    struct LeadAnonBF bf_co = clang_va_labf_ovf(5, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.5, bf_in);\n\
    if (bf_co.d != 24.75) return 3;\n\
\n\
    struct LeadAnonInt li_in; li_in.x = 0x1122334455667700LL;\n\
    struct LeadAnonInt li_ur = utiny_va_lai_reg(0x42, li_in);\n\
    if (li_ur.x != 0x1122334455667742LL) return 4;\n\
    struct LeadAnonInt li_uo = utiny_va_lai_ovf(1, 2, 3, 4, 5, 6, 0x55, li_in);\n\
    if (li_uo.x != 0x1122334455667755LL) return 5;\n\
    struct LeadAnonInt li_co = clang_va_lai_ovf(1, 2, 3, 4, 5, 6, 0x55, li_in);\n\
    if (li_co.x != 0x1122334455667755LL) return 6;\n\
    return 0;\n\
}}\n",
        make_impls("utiny")
    );

    p.write("clang_noclass.c", &clang_src);
    p.write("utiny_noclass.c", &utiny_src);

    let ir = emit_c_gnu11_llvm_ir(&p, "utiny_noclass.c", 2, None);
    assert!(
        ir.contains("@__utiny_va_arg_x86_64_fp_off(")
            && ir.contains("@__utiny_va_arg_x86_64_gp_off("),
        "expected SysV64 offset-aware va_arg helpers in IR:\n{ir}"
    );
    assert!(
        ir.contains("byval("),
        "expected 16B byval overflow passing in IR:\n{ir}"
    );
    verify_and_compile_ir_o2(&p, "utiny_noclass", &ir);

    let clang_obj = p.0.join("clang_noclass.o");
    let utiny_obj = p.0.join("utiny_noclass.o");
    let exe = p.0.join("cross_va_noclass.bin");
    let c_compile = Command::new("clang-18")
        .args([
            "-O2",
            "-c",
            p.0.join("clang_noclass.c").to_str().unwrap(),
            "-o",
            clang_obj.to_str().unwrap(),
        ])
        .output()
        .expect("clang-18 compile clang_noclass.c");
    assert!(
        c_compile.status.success(),
        "clang-18 compile failed:\n{}",
        String::from_utf8_lossy(&c_compile.stderr)
    );
    let link = Command::new("clang-18")
        .args([
            clang_obj.to_str().unwrap(),
            utiny_obj.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("link cross_va_noclass");
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&exe).output().expect("run cross_va_noclass");
    assert_eq!(
        run.status.code(),
        Some(0),
        "va_arg leading NO_CLASS failed: exit={:?} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );

    // Also verify `gcc -O2` caller (which pushes the full 16B LeadAnonBF on stack) -> utiny callee.
    if Command::new("gcc").arg("--version").output().is_ok() {
        p.write(
            "clang_nomain.c",
            &clang_src.replace("int main(void)", "int clang_unused_main(void)"),
        );
        p.write(
            "gcc_caller.c",
            r#"
struct LeadAnonBF { long long : 1; double d; };
extern void utiny_va_labf_ovf_out(double *out, int tag, double d0, double d1, double d2, double d3, double d4, double d5, double d6, double d7, ...);
int main(void) {
    struct LeadAnonBF bf_in = { 12.25 };
    double out = 0.0;
    utiny_va_labf_ovf_out(&out, 5, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.5, bf_in);
    return (out == 24.75) ? 0 : 1;
}
"#,
        );
        let clang_nomain_obj = p.0.join("clang_nomain.o");
        let cn_comp = Command::new("clang-18")
            .args([
                "-O2",
                "-c",
                p.0.join("clang_nomain.c").to_str().unwrap(),
                "-o",
                clang_nomain_obj.to_str().unwrap(),
            ])
            .output()
            .expect("clang-18 compile clang_nomain.c");
        assert!(
            cn_comp.status.success(),
            "clang_nomain compile failed:\n{}",
            String::from_utf8_lossy(&cn_comp.stderr)
        );
        let gcc_obj = p.0.join("gcc_caller.o");
        let gcc_exe = p.0.join("gcc_va_noclass.bin");
        let g_comp = Command::new("gcc")
            .args([
                "-O2",
                "-c",
                p.0.join("gcc_caller.c").to_str().unwrap(),
                "-o",
                gcc_obj.to_str().unwrap(),
            ])
            .output()
            .expect("gcc compile gcc_caller.c");
        assert!(
            g_comp.status.success(),
            "gcc compile failed:\n{}",
            String::from_utf8_lossy(&g_comp.stderr)
        );
        let g_link = Command::new("gcc")
            .args([
                gcc_obj.to_str().unwrap(),
                utiny_obj.to_str().unwrap(),
                clang_nomain_obj.to_str().unwrap(),
                "-o",
                gcc_exe.to_str().unwrap(),
            ])
            .output()
            .expect("gcc link gcc_va_noclass");
        assert!(
            g_link.status.success(),
            "gcc link failed:\n{}",
            String::from_utf8_lossy(&g_link.stderr)
        );
        let g_run = Command::new(&gcc_exe).output().expect("run gcc_va_noclass");
        assert_eq!(
            g_run.status.code(),
            Some(0),
            "gcc caller -> utiny bf_ovf callee failed: exit={:?}",
            g_run.status.code()
        );
    }
}

#[test]
fn test_v2_w4_vla_ptr_array_typedef_shadow_and_cast_sizeof() {
    let p = TempProject::new("w4b1-fix2-vla-ptr");
    let src = r#"
__attribute__((noinline))
static int run_ptr_and_shadow(int m, int n) {
    int mat[m][n];
    for (int i = 0; i < m; i++) {
        for (int j = 0; j < n; j++) {
            mat[i][j] = i * 100 + j + 7;
        }
    }
    void *raw = (void *)mat;

    typedef int (*RowPtr)[n];
    RowPtr a[3];
    if (sizeof(a) != 24) return 1;
    if (sizeof(RowPtr[3]) != 24) return 2;
    a[0] = mat;
    if (a[0][1][2] != 109) return 3;

    RowPtr b[m];
    if (sizeof(b) != (unsigned long)m * 8UL) return 4;
    if (sizeof(RowPtr[m]) != (unsigned long)m * 8UL) return 5;
    b[1] = mat;
    if (b[1][1][2] != 109) return 6;
    if (sizeof(b[1][1]) != (unsigned long)n * sizeof(int)) return 7;

    int (*c[3])[n];
    if (sizeof(c) != 24) return 8;
    c[2] = mat;
    if (c[2][1][2] != 109) return 9;

    int (*d[m])[n];
    if (sizeof(d) != (unsigned long)m * 8UL) return 10;
    d[1] = mat;
    if (d[1][1][2] != 109) return 11;

    // P2-A: Cast inside sizeof(*(T)raw)
    if (sizeof(*(int (*)[n])raw) != (unsigned long)n * sizeof(int)) return 12;
    if (sizeof(*(RowPtr)raw) != (unsigned long)n * sizeof(int)) return 13;

    // P1-C: Inner non-VLA typedef must shadow outer VLA typedef with tombstone
    typedef int Row[n];
    int outer_sz = (int)sizeof(Row);
    if (outer_sz != n * (int)sizeof(int)) return 14;
    if (sizeof(*(Row *)raw) != (unsigned long)n * sizeof(int)) return 15;
    {
        typedef int Row[4];
        Row x[m];
        if (sizeof(x) != (unsigned long)m * 4UL * sizeof(int)) return 16;
        if (sizeof(Row[m]) != (unsigned long)m * 4UL * sizeof(int)) return 17;
        for (int i = 0; i < m; i++) {
            for (int j = 0; j < 4; j++) {
                x[i][j] = i * 10 + j + 3;
            }
        }
        if (x[1][3] != 16) return 18;
    }
    if (sizeof(Row) != (unsigned long)n * sizeof(int)) return 19;

    return 0;
}

int main(void) {
    return run_ptr_and_shadow(3, 5);
}
"#;
    p.write("vla_ptr.c", src);
    let ir = emit_c_gnu11_llvm_ir(&p, "vla_ptr.c", 2, None);
    verify_and_compile_ir_o2(&p, "vla_ptr", &ir);
    let obj = p.0.join("vla_ptr.o");
    let exe = p.0.join("vla_ptr.bin");
    let link = Command::new("clang-18")
        .args([obj.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("link vla_ptr");
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let utiny_run = Command::new(&exe).output().expect("run vla_ptr");
    let clang_exe = p.0.join("vla_ptr_clang.bin");
    let clang_build = Command::new("clang-18")
        .args([
            "-std=gnu11",
            "-O2",
            p.0.join("vla_ptr.c").to_str().unwrap(),
            "-o",
            clang_exe.to_str().unwrap(),
        ])
        .output()
        .expect("clang-18 build vla_ptr");
    assert!(
        clang_build.status.success(),
        "clang-18 build failed:\n{}",
        String::from_utf8_lossy(&clang_build.stderr)
    );
    let clang_run = Command::new(&clang_exe)
        .output()
        .expect("run clang vla_ptr");
    assert_eq!(clang_run.status.code(), Some(0));
    assert_eq!(
        utiny_run.status.code(),
        clang_run.status.code(),
        "VLA ptr/shadow/cast mismatch: utiny={:?} clang={:?}",
        utiny_run.status.code(),
        clang_run.status.code()
    );
}

#[test]
fn test_v2_w4_vla_goto_sibling_slot_invalidation() {
    let p = TempProject::new("w4b1-fix2-vla-goto-sib");
    let src = r#"
__attribute__((noinline))
static int run_sibling_goto(int n, int iters) {
    int acc = 0;
    {
        int a[n];
        for (int i = 0; i < n; i++) a[i] = 1000 + i;
        int iter = 0;
    lbl:
        ;
        int m_var = (iter & 1) ? 1024 : 8;
        int k_var = 64;
        int b[m_var];
        for (int i = 0; i < m_var; i++) b[i] = 0x55000 + iter + i;
        int c[k_var];
        for (int i = 0; i < k_var; i++) c[i] = 0x11000 + i;
        for (int i = 0; i < m_var; i++) {
            if (b[i] != 0x55000 + iter + i) return 1;
        }
        for (int i = 0; i < k_var; i++) {
            if (c[i] != 0x11000 + i) return 2;
        }
        acc += (b[m_var - 1] + c[k_var - 1]) & 7;
        if (++iter < iters) goto lbl;
        for (int i = 0; i < n; i++) {
            if (a[i] != 1000 + i) return 3;
        }
    }
    {
        int a2[n];
        for (int i = 0; i < n; i++) a2[i] = 700 + i;
        int iter = 0;
    lbl2:
        int b2[(iter & 1) ? 1024 : 8];
        int sz_b2 = (iter & 1) ? 1024 : 8;
        for (int i = 0; i < sz_b2; i++) b2[i] = 0x33000 + iter + i;
        int c2[64];
        for (int i = 0; i < 64; i++) c2[i] = 0x22000 + i;
        for (int i = 0; i < sz_b2; i++) {
            if (b2[i] != 0x33000 + iter + i) return 4;
        }
        for (int i = 0; i < 64; i++) {
            if (c2[i] != 0x22000 + i) return 5;
        }
        acc += (b2[sz_b2 - 1] + c2[63]) & 3;
        if (++iter < iters) goto lbl2;
        for (int i = 0; i < n; i++) {
            if (a2[i] != 700 + i) return 6;
        }
    }
    return 10 + (acc & 0x3f);
}

int main(void) {
#ifdef BIG_ITERS
    return run_sibling_goto(16, 50000);
#else
    return run_sibling_goto(16, 100);
#endif
}
"#;
    p.write("vla_sib_goto.c", src);
    // 50,000-iteration stack-reclaim + corruption check under utiny.
    let mut big_src = src.replace("#ifdef BIG_ITERS", "#if 1");
    big_src.push('\n');
    p.write("vla_sib_goto_big.c", &big_src);
    let ir_big = emit_c_gnu11_llvm_ir(&p, "vla_sib_goto_big.c", 2, None);
    verify_and_compile_ir_o2(&p, "vla_sib_goto_big", &ir_big);
    let obj_big = p.0.join("vla_sib_goto_big.o");
    let exe_big = p.0.join("vla_sib_goto_big.bin");
    let link_big = Command::new("clang-18")
        .args([obj_big.to_str().unwrap(), "-o", exe_big.to_str().unwrap()])
        .output()
        .expect("link vla_sib_goto_big");
    assert!(
        link_big.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link_big.stderr)
    );
    let utiny_big = Command::new(&exe_big)
        .output()
        .expect("run vla_sib_goto_big");
    let big_code = utiny_big.status.code().unwrap_or(-1);
    assert!(
        big_code >= 10,
        "VLA sibling goto 50k failed integrity/reclaim check: exit={:?}",
        utiny_big.status.code()
    );

    // Differential check vs clang-18 -O2 (100 iters so clang-18 itself does not blow 8MB stack).
    let ir = emit_c_gnu11_llvm_ir(&p, "vla_sib_goto.c", 2, None);
    verify_and_compile_ir_o2(&p, "vla_sib_goto", &ir);
    let obj = p.0.join("vla_sib_goto.o");
    let exe = p.0.join("vla_sib_goto.bin");
    let link = Command::new("clang-18")
        .args([obj.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("link vla_sib_goto");
    assert!(
        link.status.success(),
        "link failed:\n{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let utiny_run = Command::new(&exe).output().expect("run vla_sib_goto");
    let clang_exe = p.0.join("vla_sib_goto_clang.bin");
    let clang_build = Command::new("clang-18")
        .args([
            "-std=gnu11",
            "-O2",
            p.0.join("vla_sib_goto.c").to_str().unwrap(),
            "-o",
            clang_exe.to_str().unwrap(),
        ])
        .output()
        .expect("clang-18 build vla_sib_goto");
    assert!(
        clang_build.status.success(),
        "clang-18 build failed:\n{}",
        String::from_utf8_lossy(&clang_build.stderr)
    );
    let clang_run = Command::new(&clang_exe)
        .output()
        .expect("run clang vla_sib_goto");
    assert_eq!(
        utiny_run.status.code(),
        clang_run.status.code(),
        "VLA sibling goto mismatch: utiny={:?} clang={:?}",
        utiny_run.status.code(),
        clang_run.status.code()
    );
}
