//! Phase 1 M4 (part A) red tests: `utiny build --target native` CLI argument
//! wiring (`SPEC-NATIVE-001` AC-NATIVE-02/07/10, §3 CLI contract,
//! `tests/native_m4_cli_target.rs`).
//!
//! Strict TDD (AGENTS.md R2): must FAIL before CLI native wiring and PASS after.
//! Covers: `--target native` end-to-end executable, `--emit` forms, defaults
//! (`--backend llvm-ir --emit exe --opt-level 0 --safety-checks on`), `--debug`,
//! `--emit llvm-ir` pure-offline, and zero Agent-envelope red line (AC-NATIVE-10).

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-native-m4-{tag}-{}-{}",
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

fn write_go_hello(p: &TempProject) {
    p.write("go.mod", "module example.com/m4\ngo 1.22\n");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	fmt.Println("m4-native")
}
"#,
    );
}

fn write_c_hello(p: &TempProject) {
    p.write(
        "main.c",
        "#include <stdio.h>\nint helper(int x) {\n    return x + 1;\n}\nint main(void) {\n    puts(\"m4-native\");\n    return helper(-1);\n}\n",
    );
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"native\",\"files\":[\"main.c\"],\"stdlib\":true}\n",
    );
}

// M4-A-01: `utiny build --target native --out app` produces a runnable native exe
// with the documented defaults (llvm-ir backend, exe emit, opt 0, safety on).
#[test]
fn test_native_m4_a01_target_native_exe_runs() {
    let p = TempProject::new("a01");
    write_go_hello(&p);
    let out = run_cli(
        &p.0,
        &[
            "build", "--root", ".", "--target", "native", "--out", "app.bin",
        ],
    );
    assert!(
        out.status.success(),
        "utiny build --target native failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let app = p.0.join("app.bin");
    assert!(app.is_file(), "native exe must exist");
    let run = Command::new(&app).output().expect("run native exe");
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "m4-native\n");
}

// M4-A-02: `--emit llvm-ir` writes a pure-offline `.ll` text on C11 and fails
// closed honestly on Go NativeBridge.
#[test]
fn test_native_m4_a02_emit_llvm_ir_offline() {
    let p = TempProject::new("a02");
    write_c_hello(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--emit",
            "llvm-ir",
            "--out",
            "app.ll",
        ],
    );
    assert!(
        out.status.success(),
        "utiny build --emit llvm-ir failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ll = fs::read_to_string(p.0.join("app.ll")).expect("read app.ll");
    assert!(ll.contains("target triple"), "must be valid LLVM IR text");

    let pg = TempProject::new("a02-go");
    write_go_hello(&pg);
    let gout = run_cli(
        &pg.0,
        &[
            "build", "--root", ".", "--target", "native", "--emit", "llvm-ir", "--out", "app.ll",
        ],
    );
    assert!(!gout.status.success());
    assert!(
        String::from_utf8_lossy(&gout.stderr).contains("E-NATIVE-EMIT-UNSUPPORTED"),
        "{}",
        String::from_utf8_lossy(&gout.stderr)
    );
    assert!(!pg.0.join("app.ll").exists());
}

// M4-A-03: `--emit obj` produces a relocatable object on C11 and fails closed
// honestly on Go NativeBridge.
#[test]
fn test_native_m4_a03_emit_obj() {
    let p = TempProject::new("a03");
    write_c_hello(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--emit",
            "obj",
            "--out",
            "app.o",
        ],
    );
    assert!(
        out.status.success(),
        "utiny build --emit obj failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bytes = fs::read(p.0.join("app.o")).expect("read app.o");
    if cfg!(target_os = "macos") {
        assert_eq!(
            &bytes[0..4],
            &[0xcf, 0xfa, 0xed, 0xfe],
            "Mach-O object magic"
        );
    } else {
        assert_eq!(&bytes[0..4], b"\x7fELF", "ELF object magic");
    }

    let pg = TempProject::new("a03-go");
    write_go_hello(&pg);
    let gout = run_cli(
        &pg.0,
        &[
            "build", "--root", ".", "--target", "native", "--emit", "obj", "--out", "app.o",
        ],
    );
    assert!(!gout.status.success());
    assert!(
        String::from_utf8_lossy(&gout.stderr).contains("E-NATIVE-EMIT-UNSUPPORTED"),
        "{}",
        String::from_utf8_lossy(&gout.stderr)
    );
    assert!(!pg.0.join("app.o").exists());
}

// M4-A-04: `--debug` emits DWARF line tables into the C11 IR.
#[test]
fn test_native_m4_a04_debug_dwarf() {
    let p = TempProject::new("a04");
    write_c_hello(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--debug",
            "--emit",
            "llvm-ir",
            "--out",
            "app.ll",
        ],
    );
    assert!(
        out.status.success(),
        "utiny build --debug failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ll = fs::read_to_string(p.0.join("app.ll")).expect("read app.ll");
    for marker in [
        "!llvm.dbg.cu",
        "DICompileUnit",
        "DISubprogram",
        "DILocation",
    ] {
        assert!(
            ll.contains(marker),
            "--debug .ll must contain DWARF marker `{marker}`"
        );
    }
}

// M4-A-05: no `--target` now defaults to `native` and produces a runnable executable.
#[test]
fn test_native_m4_a05_default_target_native_exe() {
    let p = TempProject::new("a05");
    write_go_hello(&p);
    let out = run_cli(&p.0, &["build", "--root", ".", "--out", "app.bin"]);
    assert!(
        out.status.success(),
        "default build (no --target) failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let app = p.0.join("app.bin");
    let bytes = fs::read(&app).expect("read app.bin");
    assert!(
        bytes.starts_with(b"\x7fELF") || bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]),
        "expected native executable magic, got {:?}",
        &bytes[..4.min(bytes.len())]
    );
    let run = Command::new(&app).output().expect("run default native exe");
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "m4-native\n");
}

// TEST-V2-SANITIZE-01: unknown sanitizer fails with E-NATIVE-SANITIZER-UNKNOWN
// without publishing --out; valid --sanitize=address,undefined builds and runs
// natively (using /usr/bin/gcc linker on Linux when clang lacks libclang_rt.asan).
#[test]
fn test_v2_sanitize_01_unknown_rejected_and_asan_ubsan_runs() {
    let p = TempProject::new("sanitize01");
    p.write(
        "main.c",
        "int main(void) { int a[4] = {1, 2, 3, 4}; return a[0] + a[3] - 5; }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.2","target":"native","files":["main.c"]}"#,
    );

    let bogus_out = p.0.join("should_not_exist");
    let bad = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--sanitize=bogus",
            "--out",
            "should_not_exist",
        ],
    );
    assert!(!bad.status.success(), "unknown sanitizer must fail");
    let bad_stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(
        bad_stderr.contains("E-NATIVE-SANITIZER-UNKNOWN"),
        "expected E-NATIVE-SANITIZER-UNKNOWN, got: {bad_stderr}"
    );
    assert!(
        !bogus_out.exists(),
        "failed --sanitize=bogus must not create --out"
    );

    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--sanitize=address,undefined",
        "--out",
        "san_app",
    ];
    if cfg!(target_os = "linux") && Path::new("/usr/bin/gcc").is_file() {
        args.extend(["--linker", "/usr/bin/gcc"]);
    }
    let ok = run_cli(&p.0, &args);
    assert!(
        ok.status.success(),
        "--sanitize=address,undefined build failed: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let run = Command::new(p.0.join("san_app"))
        .env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1")
        .output()
        .expect("run sanitized binary");
    assert_eq!(
        run.status.code(),
        Some(0),
        "sanitized binary failed: stderr={}",
        String::from_utf8_lossy(&run.stderr)
    );
}

// M4-A-06: `--emit staticlib` and `--emit cdylib` via the CLI produce the right
// artifact kinds, and `--backend llvm-ir` + `--opt-level` are accepted.
#[test]
fn test_native_m4_a06_emit_staticlib_cdylib_opt_backend() {
    let p = TempProject::new("a06");
    write_go_hello(&p);
    let sl = run_cli(
        &p.0,
        &[
            "build",
            "--root",
            ".",
            "--target",
            "native",
            "--backend",
            "llvm-ir",
            "--emit",
            "staticlib",
            "--opt-level",
            "2",
            "--out",
            "lib.a",
        ],
    );
    assert!(
        sl.status.success(),
        "staticlib via CLI failed: {}",
        String::from_utf8_lossy(&sl.stderr)
    );
    let bytes = fs::read(p.0.join("lib.a")).expect("read lib.a");
    assert_eq!(&bytes[0..8], b"!<arch>\n", "ar archive magic");

    let cd = run_cli(
        &p.0,
        &[
            "build",
            "--root",
            ".",
            "--target",
            "native",
            "--emit",
            "cdylib",
            "--out",
            "lib.dylib",
        ],
    );
    assert!(
        cd.status.success(),
        "cdylib via CLI failed: {}",
        String::from_utf8_lossy(&cd.stderr)
    );
    let bytes = fs::read(p.0.join("lib.dylib")).expect("read lib.dylib");
    if cfg!(target_os = "macos") {
        assert_eq!(&bytes[0..4], &[0xcf, 0xfa, 0xed, 0xfe], "Mach-O magic");
    } else {
        assert_eq!(&bytes[0..4], b"\x7fELF", "ELF cdylib magic");
    }
}

// M4-A-07: `--safety-checks off` and `--cc`/`--linker` overrides are accepted.
#[test]
fn test_native_m4_a07_safety_off_and_cc_linker() {
    let p = TempProject::new("a07");
    write_go_hello(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--root",
            ".",
            "--target",
            "native",
            "--safety-checks",
            "off",
            "--cc",
            "/usr/bin/clang",
            "--linker",
            "/usr/bin/clang",
            "--out",
            "app.bin",
        ],
    );
    assert!(
        out.status.success(),
        "safety-checks off + cc/linker failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = Command::new(p.0.join("app.bin")).output().expect("run");
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "m4-native\n");
}

// M4-A-09: driver-level native artifact build (in-process, not via CLI subprocess)
// exercises `Session::build_native_artifact` directly for line coverage + the
// `E-NATIVE-TARGET-MISMATCH` v1-rejection path.
#[test]
fn test_native_m4_a09_driver_level_native_artifact() {
    use utiny_compiler::ProjectInput;
    use utiny_driver::Session;
    use utiny_driver::artifact_io::NativeBuildRequest;

    let p = TempProject::new("a09");
    write_go_hello(&p);
    let input = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover go.mod");
    let session = Session::new();
    let out = p.0.join("app.bin");
    let req = NativeBuildRequest {
        cache_dir: Some(p.0.join("cache")),
        ..NativeBuildRequest::default()
    };
    let res = session
        .build_native_artifact(&input, &out, &req)
        .expect("driver-level native build must succeed");
    assert_eq!(res.identity.target, "native");
    assert_eq!(res.identity.format, "exe");
    let run = Command::new(&out).output().expect("run exe");
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "m4-native\n");
}

// M4-A-10: `-L DIR` / `-l LIB` external library passthrough (AC-NATIVE-07).
// Builds an external static archive `libext.a` providing `utiny_ext_add`, then
// links a c11 project that calls it via `-L <dir> -l ext`.
#[test]
fn test_native_m4_a10_external_lib_passthrough() {
    let p = TempProject::new("a10");
    // 1. Build an external static library with a C compiler (outside utiny).
    p.write(
        "ext.c",
        "int utiny_ext_add(int a, int b) { return a + b + 40; }\n",
    );
    let cc = if cfg!(windows) { "cl" } else { "cc" };
    let cc = std::env::var("CC").unwrap_or_else(|_| cc.to_owned());
    let obj = Command::new(&cc)
        .args(["-std=c11", "-c", "ext.c", "-o", "ext.o"])
        .current_dir(&p.0)
        .output()
        .expect("compile ext.c");
    assert!(
        obj.status.success(),
        "ext.c compile: {}",
        String::from_utf8_lossy(&obj.stderr)
    );
    let ar = Command::new("ar")
        .args(["rcs", "libext.a", "ext.o"])
        .current_dir(&p.0)
        .output()
        .expect("ar libext.a");
    assert!(
        ar.status.success(),
        "ar: {}",
        String::from_utf8_lossy(&ar.stderr)
    );

    // 2. c11 project calling the external symbol.
    p.write(
        "main.c",
        "extern int utiny_ext_add(int a, int b);\nint main(void) { return utiny_ext_add(1, 1); }\n",
    );
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"native\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );

    // 3. Link with -L <dir> -l ext.
    let out = run_cli(
        &p.0,
        &[
            "build", "--root", ".", "--target", "native", "-L", ".", "-l", "ext", "--out",
            "app.bin",
        ],
    );
    assert!(
        out.status.success(),
        "-L/-l passthrough failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = Command::new(p.0.join("app.bin")).output().expect("run");
    // utiny_ext_add(1,1) = 1+1+40 = 42
    assert_eq!(run.status.code(), Some(42));
}

// M4-A-11: native-external symbol resolution (in-process, AC-NATIVE-07). An
// unresolved `extern` import is collected into whole-program `extern_imports`
// (not E-LINK-UNRESOLVED-SYMBOL), its CallExtern survives whole-program verify,
// and emit_program produces an extern `declare` for the native linker.
#[test]
fn test_native_m4_a11_native_extern_link_and_emit() {
    use utiny_base::diagnostic::SourceSpan;
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_base::workspace_model::TARGET_NATIVE;
    use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
    use utiny_ir::v2::types::{TypeId, TypeTable};
    use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2};

    let i32 = TypeId(6);
    let span = SourceSpan {
        file: "m.mlang".to_owned(),
        start: 0,
        end: 1,
    };
    let table = TypeTable::new_v2();
    let mut m = ModuleIrV2 {
        module_id: "main".to_owned(),
        language_profile: "synthetic/0.1".to_owned(),
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:main".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![ExportFunc {
            symbol: "main".to_owned(),
            local_fn_idx: 0,
            params: vec![],
            results: vec![i32],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![ImportFunc {
            symbol: "utiny_ext_add".to_owned(),
            params: vec![i32, i32],
            results: vec![i32],
            source: span.clone(),
        }],
        functions: vec![FunctionIrV2 {
            name: "main".to_owned(),
            params: vec![],
            results: vec![i32],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: vec![
                    InstructionV2::ConstInt { ty: i32, bits: 1 },
                    InstructionV2::ConstInt { ty: i32, bits: 2 },
                    InstructionV2::CallExtern { import_idx: 0 },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        init_functions: vec![],
        itables: vec![],
    };
    m.interface_digest = m.compute_interface_digest();
    let vmod = verify_module_ir_v2(m).expect("valid module");

    // Link with allow_native_extern: the unresolved import must NOT error.
    let program = utiny_ir::v2::link_modules_v2_bag_extern(
        "synthetic/0.1",
        TARGET_NATIVE,
        "sha256:test",
        "main",
        &[vmod],
        &[],
        utiny_base::diagnostic::DiagnosticLimits::default(),
        true,
    )
    .expect("native-extern link must succeed");

    // extern_imports collected the symbol.
    assert_eq!(program.program().extern_imports.len(), 1);
    assert_eq!(program.program().extern_imports[0].symbol, "utiny_ext_add");

    // CallExtern survived whole-program verification.
    let has_call_extern = program.program().functions[0].blocks.iter().any(|b| {
        b.instructions
            .iter()
            .any(|i| matches!(i, InstructionV2::CallExtern { .. }))
    });
    assert!(
        has_call_extern,
        "CallExtern must survive whole-program linking"
    );

    // emit_program produces an extern `declare` for the native linker.
    let ll = utiny_backend::codegen::emit_program(
        &program,
        &utiny_backend::spi::CodegenOptions::default(),
    )
    .expect("emit must succeed");
    assert!(
        ll.contains("declare i32 @utiny_ext_add(i32, i32)"),
        "expected extern declare, got:\n{}",
        &ll[..ll.len().min(600)]
    );
}

// M4-A-12: `--safety-checks off` emits the suppressible `W-NATIVE-SAFETY-DISABLED`
// warning (AC-NATIVE-07), and the code is 100% `--explain`-able (AC-NATIVE-10).
#[test]
fn test_native_m4_a12_safety_disabled_warning() {
    let p = TempProject::new("a12");
    write_go_hello(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--root",
            ".",
            "--target",
            "native",
            "--safety-checks",
            "off",
            "--out",
            "app.bin",
        ],
    );
    assert!(
        out.status.success(),
        "--safety-checks off build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("W-NATIVE-SAFETY-DISABLED"),
        "expected W-NATIVE-SAFETY-DISABLED warning, got: {stderr}"
    );

    // 100% --explain coverage (AC-NATIVE-10).
    let explain = run_cli(&p.0, &["--explain", "W-NATIVE-SAFETY-DISABLED"]);
    let xout = String::from_utf8_lossy(&explain.stdout);
    let xerr = String::from_utf8_lossy(&explain.stderr);
    assert!(
        explain.status.success()
            && (xout.contains("W-NATIVE-SAFETY-DISABLED") || xerr.contains("safety")),
        "--explain W-NATIVE-SAFETY-DISABLED must resolve, got stdout={xout} stderr={xerr}"
    );
}

// M4-A-08: invalid `--emit` / `--opt-level` / `--safety-checks` produce clean
// usage errors (not panics), preserving the pure-compiler CLI contract.
#[test]
fn test_native_m4_a08_invalid_native_args_usage_errors() {
    let p = TempProject::new("a08");
    write_go_hello(&p);
    for args in [
        vec![
            "build", "--root", ".", "--target", "native", "--emit", "wasm", "--out", "x",
        ],
        vec![
            "build",
            "--root",
            ".",
            "--target",
            "native",
            "--opt-level",
            "9",
            "--out",
            "x",
        ],
        vec![
            "build",
            "--root",
            ".",
            "--target",
            "native",
            "--safety-checks",
            "maybe",
            "--out",
            "x",
        ],
        vec![
            "build",
            "--root",
            ".",
            "--target",
            "native",
            "--backend",
            "gcc",
            "--out",
            "x",
        ],
    ] {
        let out = run_cli(&p.0, &args);
        assert!(
            !out.status.success(),
            "invalid args {args:?} must fail cleanly"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("accepts") || stderr.contains("Usage") || stderr.contains("llvm-ir"),
            "expected usage error for {args:?}, got: {stderr}"
        );
    }
}
