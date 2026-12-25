//! r18-c96: fix-forward for the r18-c95 independent review items B4-R1 (D3),
//! B4-R2 (D4) and B2-R1 (D2).
//!
//! D3: the C frontend rejects source declarations of the strict synthetic
//! globals-initializer names (`__utiny_globals_init` and
//! `__utiny_globals_init_<digits>`); D4: the frontend's `__func__`/fold paths
//! use the strict predicate, so `__utiny_globals_init_evil` is an ordinary
//! function; D2: WholeProgram const init groups containing a stack/frame
//! address producer are rejected by c11-emit and llvm-ir with
//! `E-LIR-UNSUPPORTED-INST` (the VM already rejects them).
//!
//! B3 (literal out-of-bounds read) is intentionally NOT changed here: the
//! orchestrator reclassified it as observed channel behavior from the
//! `orch-c95-b3check*` evidence (the plain non-replay program
//! `const char *q = "abcd"; return q[9];` also does not trap in the c11
//! channel with default `--safety-checks on`, while the VM reports
//! `E-VM-PTR-BOUNDS`); this card does not modify the simulator.
//!
//! Test IDs: C96-D3-01..14, C96-D4-01..04, C96-D2-01..07.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{
    C11_BACKEND, LLVM_IR_BACKEND, NativeOutcome, expect_run, is_native_object, native_for,
    native_outcome, native_request,
};

const RESERVED_NOTE: &str = "reserved by the implementation (synthetic globals initializer)";

fn manifest(stdlib: bool) -> String {
    format!(
        "{{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
    )
}

fn project(tag: &str, src: &str) -> TempProject {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    p.write("project.json", &manifest(false));
    p
}

fn utiny_bin() -> &'static Path {
    static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .parent()
            .and_then(Path::parent)
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        profile_dir.join(bin_name)
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn combined(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// No file below `dir` starts with an ELF or Mach-O magic: a refused build
/// must not leave a runnable binary behind anywhere in the project directory.
fn assert_no_native_artifact(dir: &Path, tag: &str) {
    fn walk(dir: &Path, tag: &str) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, tag);
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            assert!(
                !is_native_object(&bytes),
                "{tag}: refused build left native artifact {}",
                path.display()
            );
        }
    }
    walk(dir, tag);
}

/// VM channel through the CLI: the build must fail with the reserved-name
/// declaration diagnostic and publish no `.utir` artifact.
fn expect_vm_reserved_reject(tag: &str, src: &str) {
    let p = project(&format!("{tag}-vm"), src);
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            "vm.utir",
            "--cache-dir",
            "cache-vm",
            "--error-format",
            "short",
        ],
    );
    let text = combined(&out);
    assert!(
        !out.status.success(),
        "{tag}: VM build must reject reserved init name, got success: {text}"
    );
    assert!(
        text.contains("E-C11-DECLARATION"),
        "{tag}: expected E-C11-DECLARATION, got {text}"
    );
    assert!(
        text.contains(RESERVED_NOTE),
        "{tag}: expected reserved-name message {RESERVED_NOTE:?}, got {text}"
    );
    assert!(
        !p.path().join("vm.utir").exists(),
        "{tag}: refused VM build must publish no .utir"
    );
    assert_no_native_artifact(p.path(), &format!("{tag}-vm"));
}

/// Native channel (c11-emit / llvm-ir): the build must fail in the frontend
/// with E-C11-DECLARATION + the reserved-name message and publish nothing.
/// Block-scope recovery may report a later syntax error first, so every
/// diagnostic is inspected, not only the first one.
fn expect_native_reserved_reject(tag: &str, src: &str, backend: &str) {
    let tag = format!("{tag}-{}", backend.replace('-', "_"));
    let p = project(&tag, src);
    let out = p.path().join("app.bin");
    let cache = p.path().join("cache");
    let input =
        ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest");
    let request = native_request(backend, 0, true, &cache);
    let report = match Session::new().build_native_artifact(&input, &out, &request) {
        Ok(_) => panic!("{tag}: reserved init name must be rejected, build succeeded"),
        Err(report) => report,
    };
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "E-C11-DECLARATION" && d.message.contains(RESERVED_NOTE)),
        "{tag}: expected E-C11-DECLARATION with {RESERVED_NOTE:?}, got {:?}",
        report
            .diagnostics
            .iter()
            .map(|d| (d.code.as_str(), d.message.as_str()))
            .collect::<Vec<_>>()
    );
    assert!(!out.exists(), "{tag}: refused build must publish nothing");
    assert_no_native_artifact(p.path(), &tag);
}

/// VM, llvm-ir and c11-emit all reject at the frontend; clang keeps ordinary
/// C11 semantics and is compared separately per case.
fn expect_reserved_rejected_all_utiny(tag: &str, src: &str) {
    expect_vm_reserved_reject(tag, src);
    expect_native_reserved_reject(tag, src, C11_BACKEND);
    expect_native_reserved_reject(tag, src, LLVM_IR_BACKEND);
}

fn clang_run(tag: &str, src: &str) -> (i32, String) {
    let p = project(tag, src);
    let main = p.path().join("main.c");
    let exe = p.path().join("clang-ref.bin");
    let build = Command::new("clang")
        .args(["-std=c11", "-O0", "-o"])
        .arg(&exe)
        .arg(&main)
        .arg("-lm")
        .output()
        .expect("spawn clang");
    assert!(
        build.status.success(),
        "{tag}: clang build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&exe).output().expect("run clang binary");
    (
        run.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&run.stdout).into_owned(),
    )
}

fn vm_result(tag: &str, src: &str) -> Result<(i32, String), (String, String)> {
    let p = project(tag, src);
    let input =
        ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest");
    let outcome = match Session::new().build(&input) {
        Ok(outcome) => outcome,
        Err(report) => {
            let (code, message) = report
                .diagnostics
                .first()
                .map(|d| (d.code.clone(), d.message.clone()))
                .unwrap_or_default();
            return Err((code, message));
        }
    };
    let CompiledProgram::V2(verified) = &outcome.program else {
        panic!("{tag}: expected a V2 program");
    };
    match execute_v2_with_output(verified, RunLimitsV2::default()) {
        Ok(exec) => {
            let exit = match exec.values.first() {
                Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
                _ => 0,
            };
            Ok((exit, String::from_utf8_lossy(&exec.stdout).into_owned()))
        }
        Err(d) => Err((d.code.clone(), d.message.clone())),
    }
}

fn expect_lir_unsupported(tag: &str, src: &str, backend: &str) {
    let tag = format!("{tag}-{}", backend.replace('-', "_"));
    let p = project(&tag, src);
    let out = p.path().join("app.bin");
    let cache = p.path().join("cache");
    match native_outcome(&p, &native_request(backend, 0, true, &cache), &out) {
        NativeOutcome::Failed(diag) => {
            assert_eq!(
                diag.code, "E-LIR-UNSUPPORTED-INST",
                "{tag}: expected E-LIR-UNSUPPORTED-INST, got {}: {}",
                diag.code, diag.message
            );
            assert!(
                diag.message.contains("StackAllocAt"),
                "{tag}: expected the const-group frame-address rejection, got {:?}",
                diag.message
            );
        }
        NativeOutcome::Run(run) => panic!(
            "{tag}: const group with frame address must be rejected, ran exit={} stdout={:?}",
            run.exit_code,
            String::from_utf8_lossy(&run.stdout)
        ),
    }
    assert!(!out.exists(), "{tag}: refused build must publish nothing");
    assert_no_native_artifact(p.path(), &tag);
}

fn assert_four_channel_parity(tag: &str, src: &str, exit: i32) {
    let (vm_exit, vm_stdout) = vm_result(&format!("{tag}-vm"), src).unwrap_or_else(|e| {
        panic!("{tag}: VM build/run failed: {e:?}");
    });
    assert_eq!(vm_exit, exit, "{tag}: VM exit");
    assert_eq!(vm_stdout, "", "{tag}: VM stdout");
    let c11 = expect_run(
        native_for(
            &project(&format!("{tag}-c11"), src),
            C11_BACKEND,
            0,
            true,
            &format!("{tag}-c11"),
        ),
        tag,
    );
    assert_eq!(c11.exit_code, exit, "{tag}: c11-emit exit");
    assert_eq!(
        String::from_utf8_lossy(&c11.stdout),
        "",
        "{tag}: c11 stdout"
    );
    let llvm = expect_run(
        native_for(
            &project(&format!("{tag}-llvm"), src),
            LLVM_IR_BACKEND,
            0,
            true,
            &format!("{tag}-llvm"),
        ),
        tag,
    );
    assert_eq!(llvm.exit_code, exit, "{tag}: llvm-ir exit");
    assert_eq!(
        String::from_utf8_lossy(&llvm.stdout),
        "",
        "{tag}: llvm stdout"
    );
    let (clang_exit, clang_stdout) = clang_run(&format!("{tag}-clang"), src);
    assert_eq!(clang_exit, exit, "{tag}: clang exit");
    assert_eq!(clang_stdout, "", "{tag}: clang stdout");
}

const STRICT_NAMES: [(&str, &str); 6] = [
    ("base", "__utiny_globals_init"),
    ("zero", "__utiny_globals_init_0"),
    ("one", "__utiny_globals_init_1"),
    ("two", "__utiny_globals_init_2"),
    ("zero_one", "__utiny_globals_init_01"),
    ("nine", "__utiny_globals_init_9"),
];

/// C96-D3-01..06: a user function definition under every strict synthetic
/// name is refused by VM, c11-emit and llvm-ir with the frontend reserved-name
/// diagnostic and no artifact; clang keeps the ordinary semantics (120).
#[test]
fn c96_d3_strict_init_names_called_rejected_all_channels() {
    for (tag, name) in STRICT_NAMES {
        let src = format!(
            "static const char *p = \"abc\";\nvoid {name}(void) {{ p = \"xyz\"; }}\nint main(void) {{ {name}(); return p[0]; }}\n"
        );
        expect_reserved_rejected_all_utiny(&format!("d3-called-{tag}"), &src);
        let (clang_exit, clang_stdout) = clang_run(&format!("d3-called-{tag}"), &src);
        assert_eq!(clang_exit, 120, "{tag}: clang baseline ordinary run");
        assert_eq!(clang_stdout, "", "{tag}: clang stdout");
    }
}

/// C96-D3-07..08: uncalled strict-name definitions are still refused (a
/// silent accept would let the linker/LIR treat the body as an initializer).
#[test]
fn c96_d3_strict_init_names_uncalled_rejected_all_channels() {
    for (tag, name) in [
        ("one", "__utiny_globals_init_1"),
        ("nine", "__utiny_globals_init_9"),
    ] {
        let src = format!(
            "static const char *p = \"abc\";\nvoid {name}(void) {{ p = \"xyz\"; }}\nint main(void) {{ return p[0]; }}\n"
        );
        expect_reserved_rejected_all_utiny(&format!("d3-uncalled-{tag}"), &src);
        let (clang_exit, _) = clang_run(&format!("d3-uncalled-{tag}"), &src);
        assert_eq!(clang_exit, 97, "{tag}: clang baseline uncalled");
    }
}

/// C96-D3-09..14: objects (file/block scope, function pointer), function
/// prototypes (`extern`/plain/`static`/block `extern`), typedefs (file and
/// block scope) and enum constants under a strict name all fail closed.
#[test]
fn c96_d3_reserved_names_in_other_declarations_fail_closed() {
    let cases: [(&str, &str, i32); 13] = [
        (
            "file-var",
            "int __utiny_globals_init_1 = 3;\nint main(void) { return __utiny_globals_init_1; }\n",
            3,
        ),
        (
            "file-var-base",
            "static int __utiny_globals_init = 4;\nint main(void) { return __utiny_globals_init; }\n",
            4,
        ),
        (
            "block-var",
            "int main(void) { int __utiny_globals_init_1 = 5; return __utiny_globals_init_1; }\n",
            5,
        ),
        (
            "block-static-var",
            "int main(void) { static int __utiny_globals_init_1 = 6; return __utiny_globals_init_1; }\n",
            6,
        ),
        (
            "extern-fn",
            "extern int __utiny_globals_init_1(void);\nint main(void) { return 0; }\n",
            0,
        ),
        (
            "prototype",
            "int __utiny_globals_init_1(void);\nint main(void) { return 0; }\n",
            0,
        ),
        (
            "static-prototype",
            "static int __utiny_globals_init_1(void);\nint main(void) { return 0; }\n",
            0,
        ),
        (
            "block-extern-fn",
            "int main(void) { extern int __utiny_globals_init_1(void); return 0; }\n",
            0,
        ),
        (
            "typedef",
            "typedef int __utiny_globals_init_1;\nint main(void) { __utiny_globals_init_1 x = 4; return x; }\n",
            4,
        ),
        (
            "block-typedef",
            "int main(void) { typedef int __utiny_globals_init_1; __utiny_globals_init_1 x = 4; return x; }\n",
            4,
        ),
        (
            "enum-const",
            "enum { __utiny_globals_init_1 = 6 };\nint main(void) { return __utiny_globals_init_1; }\n",
            6,
        ),
        (
            "fn-ptr-var",
            "static int (*__utiny_globals_init_1)(void) = 0;\nint main(void) { return __utiny_globals_init_1 != 0; }\n",
            0,
        ),
        (
            "comma-declarator",
            "int ok = 1, __utiny_globals_init_1 = 2;\nint main(void) { return ok + __utiny_globals_init_1; }\n",
            3,
        ),
    ];
    for (tag, src, clang_exit) in cases {
        expect_reserved_rejected_all_utiny(&format!("d3-decl-{tag}"), src);
        let (actual, _) = clang_run(&format!("d3-decl-{tag}"), src);
        assert_eq!(actual, clang_exit, "{tag}: clang baseline exit");
    }
    // C96-D3-15: calling an undeclared strict-name function (the implicit
    // declaration form) fails closed in every utiny channel. Clang rejects
    // ISO C99+ implicit declarations too, so no clang baseline is compared.
    expect_reserved_rejected_all_utiny(
        "d3-implicit-decl",
        "int main(void) { return __utiny_globals_init_1(); }\n",
    );
}

fn module_manifest() -> &'static str {
    r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#
}

fn module_obj_exit(tag: &str, tu_src: &str, driver_src: &str, backend: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("tu.c", tu_src);
    p.write("driver.c", driver_src);
    p.write("project.json", module_manifest());
    let cache = format!("cache-{}", backend.replace('-', "_"));
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            &cache,
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            backend,
            "--emit",
            "obj",
            "--cc-arg",
            "-O0",
            "--out",
            "tu.o",
        ],
    );
    assert!(
        out.status.success(),
        "[{tag}/{backend}] module obj build failed: {}",
        combined(&out)
    );
    let exe = format!("prog-{}", backend.replace('-', "_"));
    let link = Command::new("clang")
        .current_dir(p.path())
        .args(["-o", &exe, "tu.o", "driver.c", "-lm"])
        .output()
        .expect("spawn clang link");
    assert!(
        link.status.success(),
        "[{tag}/{backend}] clang link failed: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(p.path().join(&exe))
        .current_dir(p.path())
        .output()
        .expect("run module binary");
    run.status.code().unwrap_or(-1)
}

fn clang_two_file_exit(tag: &str, tu_src: &str, driver_src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("tu.c", tu_src);
    p.write("driver.c", driver_src);
    let out = Command::new("clang")
        .current_dir(p.path())
        .args([
            "-std=c11",
            "-O0",
            "-o",
            "clang-ref",
            "tu.c",
            "driver.c",
            "-lm",
        ])
        .output()
        .expect("spawn clang");
    assert!(
        out.status.success(),
        "[{tag}] clang two-file build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = Command::new(p.path().join("clang-ref"))
        .current_dir(p.path())
        .output()
        .expect("run clang binary");
    run.status.code().unwrap_or(-1)
}

/// C96-D4-01..03: `__utiny_globals_init_evil` is not a strict synthetic name,
/// so `__func__` is available in its body; Module obj (`--emit obj`) runs with
/// ordinary semantics and matches the clang baseline (95 = '_').
#[test]
fn c96_d4_non_strict_marker_func_name_module_obj() {
    let tu = "int __utiny_globals_init_evil(void) { return (unsigned char)__func__[0]; }\n";
    let driver = "extern int __utiny_globals_init_evil(void);\nint main(void) { return __utiny_globals_init_evil(); }\n";
    let clang_exit = clang_two_file_exit("d4-evil-func-clang", tu, driver);
    assert_eq!(clang_exit, 95, "clang baseline first byte of __func__");
    let exit = module_obj_exit("d4-evil-func-c11", tu, driver, C11_BACKEND);
    assert_eq!(exit, 95, "c11-emit: __utiny_globals_init_evil __func__");
    // C96-D4-04: an ordinary body under the same non-strict marker name.
    let tu2 = "int __utiny_globals_init_evil(int x) { return x + 1; }\n";
    let driver2 = "extern int __utiny_globals_init_evil(int);\nint main(void) { return __utiny_globals_init_evil(2); }\n";
    assert_eq!(clang_two_file_exit("d4-evil-plain-clang", tu2, driver2), 3);
    let exit = module_obj_exit("d4-evil-plain-c11", tu2, driver2, C11_BACKEND);
    assert_eq!(exit, 3, "c11-emit: ordinary body under non-strict marker");
}

/// C96-D2-01..02: WholeProgram const groups holding a file-scope compound
/// literal (StackAllocAt) are refused by c11-emit and llvm-ir with
/// `E-LIR-UNSUPPORTED-INST` and publish nothing; the VM already rejects them.
#[test]
fn c96_d2_whole_program_const_group_frame_addr_rejected() {
    let cases: [(&str, &str, i32); 2] = [
        (
            "const-compound-struct",
            "struct P { char s[4]; };\nstatic const char * const p = (const char *)&(struct P){\"abc\"};\nint main(void) { return p[0]; }\n",
            97,
        ),
        (
            "const-compound-int",
            "static const int * const p = &(int){5};\nint main(void) { return *p; }\n",
            5,
        ),
    ];
    for (tag, src, clang_exit) in cases {
        let vm = vm_result(&format!("d2-{tag}-vm"), src);
        assert!(
            vm.is_err(),
            "d2-{tag}: VM must reject a const group with a frame address, got {vm:?}"
        );
        expect_lir_unsupported(&format!("d2-{tag}"), src, C11_BACKEND);
        expect_lir_unsupported(&format!("d2-{tag}"), src, LLVM_IR_BACKEND);
        let (actual, _) = clang_run(&format!("d2-{tag}-clang"), src);
        assert_eq!(actual, clang_exit, "d2-{tag}: clang baseline exit");
    }
}

/// C96-D2-03..07: const shapes without a stack/frame address keep working in
/// all four channels (conservative tightening must not widen its blast).
#[test]
fn c96_d2_const_shapes_without_frame_addr_still_pass() {
    assert_four_channel_parity(
        "d2-allow-pure-const-chain",
        "static const int a = 7;\nstatic const int * const p = &a;\nstatic const int * const * const q = &p;\nint main(void) { return **q; }\n",
        7,
    );
    assert_four_channel_parity(
        "d2-allow-const-ptr-to-const-cell",
        "static const char * const m = \"abc\";\nstatic const char * const * const q = &m;\nint main(void) { return (unsigned char)(*q)[0]; }\n",
        97,
    );
    assert_four_channel_parity(
        "d2-allow-const-fn-ptr-cell",
        "static int helper(int x) { return x + 1; }\nstatic int (* const f)(int) = helper;\nint main(void) { return f(2); }\n",
        3,
    );
    assert_four_channel_parity(
        "d2-allow-const-string-cell",
        "static const char * const s = \"xyz\";\nint main(void) { return (unsigned char)s[0]; }\n",
        120,
    );
    assert_four_channel_parity(
        "d2-allow-const-char-ptr",
        "static const char *p = \"abc\";\nint main(void) { return (unsigned char)p[0]; }\n",
        97,
    );
}
