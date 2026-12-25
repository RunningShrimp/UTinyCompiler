//! r18-c95: fix-forward blockers B1-B4 from the r18-c94 independent review.
//!
//! B1 const cells must not capture a mutable replay cell's private entry
//! address; B2 compound-literal/frame initializers must not classify as safe
//! literals; B3 literal/index bounds must be constant, non-negative and within
//! the recorded `MakeArray` length; B4 only strictly named synthetic
//! `__utiny_globals_init[_<digits>]()` functions are init functions.
//!
//! Test IDs: C95-B1-01..08, C95-B2-01..03, C95-B3-01..12, C95-B4-01..06,
//! C95-ALLOW-01..10, C95-DYN-01..03, C95-MODULE-01.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{
    C11_BACKEND, LLVM_IR_BACKEND, NativeOutcome, expect_run, native_for, native_outcome,
    native_request,
};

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

fn vm_run(tag: &str, src: &str) -> (i32, String) {
    let p = project(tag, src);
    let input =
        ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest");
    let outcome = Session::new().build(&input).unwrap_or_else(|report| {
        let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
        panic!(
            "{tag}: VM build failed: {codes:?}\n{:#?}",
            report.diagnostics
        )
    });
    let CompiledProgram::V2(verified) = &outcome.program else {
        panic!("{tag}: expected a V2 program");
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default())
        .map_err(|d| format!("{}: {}", d.code, d.message))
        .unwrap_or_else(|e| panic!("{tag}: VM run failed: {e}"));
    let exit = match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    };
    (exit, String::from_utf8(exec.stdout).expect("utf8 stdout"))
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

fn native_ok(tag: &str, src: &str, backend: &str) -> (i32, String) {
    let p = project(tag, src);
    let run = expect_run(native_for(&p, backend, 0, true, tag), tag);
    (
        run.exit_code,
        String::from_utf8_lossy(&run.stdout).into_owned(),
    )
}

fn expect_c11_rejected(tag: &str, src: &str, cell: Option<&str>) {
    let p = project(&format!("{tag}-c11"), src);
    let out = p.path().join("app.bin");
    let cache = p.path().join("cache");
    let outcome = native_outcome(&p, &native_request(C11_BACKEND, 0, true, &cache), &out);
    match outcome {
        NativeOutcome::Failed(diag) => {
            assert_eq!(
                diag.code, "E-LIR-UNSUPPORTED-INST",
                "{tag}: expected E-LIR-UNSUPPORTED-INST, got {}",
                diag.code
            );
            if let Some(cell) = cell {
                let needle = format!("mutable file-scope global cell \"{cell}\"");
                assert!(
                    diag.message.contains(&needle),
                    "{tag}: expected {needle:?} in {:?}",
                    diag.message
                );
            }
            assert!(!out.exists(), "{tag}: refused build must publish nothing");
        }
        NativeOutcome::Run(run) => panic!(
            "{tag}: c11-emit must reject the program, ran exit={} stdout={:?}",
            run.exit_code,
            String::from_utf8_lossy(&run.stdout)
        ),
    }
}

/// r18-c96 D3: strict synthetic initializer names (`__utiny_globals_init` and
/// `__utiny_globals_init_<digits>`) are refused by the C frontend before
/// IR/LIR exists (E-C11-DECLARATION, reserved by the implementation).
fn expect_c11_reserved_rejected(tag: &str, src: &str) {
    let p = project(&format!("{tag}-c11"), src);
    let out = p.path().join("app.bin");
    let cache = p.path().join("cache");
    match native_outcome(&p, &native_request(C11_BACKEND, 0, true, &cache), &out) {
        NativeOutcome::Failed(diag) => {
            assert_eq!(
                diag.code, "E-C11-DECLARATION",
                "{tag}: expected E-C11-DECLARATION, got {}",
                diag.code
            );
            let needle = "reserved by the implementation (synthetic globals initializer)";
            assert!(
                diag.message.contains(needle),
                "{tag}: expected {needle:?} in {:?}",
                diag.message
            );
            assert!(!out.exists(), "{tag}: refused build must publish nothing");
        }
        NativeOutcome::Run(run) => panic!(
            "{tag}: strict init name must be rejected, ran exit={} stdout={:?}",
            run.exit_code,
            String::from_utf8_lossy(&run.stdout)
        ),
    }
}

fn assert_four_channel_parity(tag: &str, src: &str, exit: i32) {
    let (vm_exit, vm_stdout) = vm_run(&format!("{tag}-vm"), src);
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
    let (llvm_exit, llvm_stdout) = native_ok(&format!("{tag}-llvm"), src, LLVM_IR_BACKEND);
    assert_eq!(llvm_exit, exit, "{tag}: llvm-ir exit");
    assert_eq!(llvm_stdout, "", "{tag}: llvm stdout");
    let (clang_exit, clang_stdout) = clang_run(&format!("{tag}-clang"), src);
    assert_eq!(clang_exit, exit, "{tag}: clang exit");
    assert_eq!(clang_stdout, "", "{tag}: clang stdout");
}

#[test]
fn c95_b1_const_init_referencing_mutable_rejected() {
    let direct = [
        (
            "b1-q-addr",
            r#"static const char *m = "abc";
static const char ** const q = &m;
int main(void) { return (int)(long)q; }
"#,
        ),
        (
            "b1-q-content",
            r#"static const char *m = "abc";
static const char ** const q = &m;
int main(void) { return (int)(long)(*q); }
"#,
        ),
        (
            "b1-const-array",
            r#"static const char *m = "abc";
static const char * const arr[1] = { (const char *)&m };
int main(void) { return (int)(long)arr[0]; }
"#,
        ),
        (
            "b1-const-ulong",
            r#"static const char *m = "abc";
static const unsigned long addr = (unsigned long)&m;
int main(void) { return (int)addr; }
"#,
        ),
        (
            "b1-const-struct",
            r#"struct S { const char **p; };
static const char *m = "abc";
static const struct S st = { &m };
int main(void) { return (int)(long)*st.p; }
"#,
        ),
        (
            "b1-const-chain",
            r#"static const char *m = "abc";
static const char ** const p = &m;
static const char ** const * const q = &p;
int main(void) { return (int)(long)*q; }
"#,
        ),
    ];
    for (tag, src) in direct {
        expect_c11_rejected(tag, src, Some("m"));
    }
    // Mutable intermediate: q (const) captures a mutable cell that itself
    // captured m's address.
    expect_c11_rejected(
        "b1-mutable-chain",
        r#"static const char *m = "abc";
static const char **mid = &m;
static const char *** const q = &mid;
int main(void) { return (int)(long)**q; }
"#,
        Some("mid"),
    );
}

#[test]
fn c95_b2_stack_address_initializer_rejected() {
    expect_c11_rejected(
        "b2-compound-struct",
        r#"struct P { const char *s; };
static const char *p = (const char *)&(struct P){"abc"};
int main(void) { return (unsigned char)p[0]; }
"#,
        Some("p"),
    );
    expect_c11_rejected(
        "b2-compound-nested",
        r#"struct P { const char *s; };
static const char *p = (const char *)&(struct P){ (const char *)&(struct P){"abc"} };
int main(void) { return (unsigned char)p[0]; }
"#,
        Some("p"),
    );
    expect_c11_rejected(
        "b2-compound-array",
        r#"static const char *p = (const char *)&(char[]){"abc"};
int main(void) { return (unsigned char)p[0]; }
"#,
        Some("p"),
    );
}

#[test]
fn c95_b3_unsafe_index_bounds_rejected() {
    let cases = [
        (
            "b3-p-neg-const",
            r#"static const char *p = "abcd";
int main(void) { return (unsigned char)p[-1]; }
"#,
            "p",
        ),
        (
            "b3-p-oob-const",
            r#"static const char *p = "abcd";
int main(void) { return (unsigned char)p[8]; }
"#,
            "p",
        ),
        (
            "b3-p-dyn-ok",
            r#"static const char *p = "abc";
int main(void) { int i = 1; return (unsigned char)p[i]; }
"#,
            "p",
        ),
        (
            "b3-p-dyn-oob",
            r#"static const char *p = "abc";
int main(void) { int i = 8; return (unsigned char)p[i]; }
"#,
            "p",
        ),
        (
            "b3-arr-dyn-neg",
            r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { int i = -1; return (unsigned char)arr[i][0]; }
"#,
            "arr",
        ),
        (
            "b3-arr-dyn-oob",
            r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { int i = 2; return (unsigned char)arr[i][0]; }
"#,
            "arr",
        ),
        (
            "b3-t-elem-oob",
            r#"static const char *t[2] = {"abcd", "e"};
int main(void) { return (unsigned char)t[1][3]; }
"#,
            "t",
        ),
        (
            "b3-p-dyn-expr",
            r#"static const char *p = "abc";
int main(void) { return p[p[0] - 'a']; }
"#,
            "p",
        ),
        (
            "b3-arr-dyn-expr",
            r#"static const char *names[2] = {"a", "b"};
int main(void) { return names[names[0][0] - 'a'][0]; }
"#,
            "names",
        ),
    ];
    for (tag, src, cell) in cases {
        expect_c11_rejected(tag, src, Some(cell));
    }
}

#[test]
fn c95_b4_marker_collision_rejected() {
    expect_c11_rejected(
        "b4-evil-write",
        r#"static const char *p = "abc";
void __utiny_globals_init_evil(void) { p = "xyz"; }
int main(void) { __utiny_globals_init_evil(); return p[0]; }
"#,
        Some("p"),
    );
    expect_c11_rejected(
        "b4-evil-address",
        r#"static const char *p = "abc";
int __utiny_globals_init_evil(void) { return (int)(long)&p; }
int main(void) { return __utiny_globals_init_evil(); }
"#,
        Some("p"),
    );
    expect_c11_rejected(
        "b4-evil-param",
        r#"static const char *p = "abc";
int __utiny_globals_init_evil(const char **q) { return (int)(long)(*q); }
int main(void) { return __utiny_globals_init_evil(&p); }
"#,
        Some("p"),
    );
    // User functions with marker-like names are ordinary functions, not
    // synthetic initializers; conservative WholeProgram rejection applies even
    // without a mutable global to name.
    for (tag, src) in [
        (
            "b4-clean-no-global",
            r#"int __utiny_globals_init_evil(int x) { return x + 1; }
int main(void) { return __utiny_globals_init_evil(2); }
"#,
        ),
        (
            "b4-evil-void-return",
            r#"void __utiny_globals_init_evil(void) { return; }
int main(void) { __utiny_globals_init_evil(); return 0; }
"#,
        ),
    ] {
        expect_c11_rejected(tag, src, None);
    }
    // r18-c96 D3: strict-name declarations are refused by the C frontend
    // before IR/LIR exists (diagnostic moved from LIR to E-C11-DECLARATION).
    for (tag, src) in [
        (
            "b4-exact-nonvoid",
            r#"int __utiny_globals_init(void) { return 3; }
int main(void) { return __utiny_globals_init(); }
"#,
        ),
        (
            "b4-digit-param",
            r#"int __utiny_globals_init_1(int x) { return x; }
int main(void) { return __utiny_globals_init_1(4); }
"#,
        ),
    ] {
        expect_c11_reserved_rejected(tag, src);
    }
}

/// VM, llvm-ir and clang still run the B4 program with the ordinary-function
/// semantics (120), while c11-emit rejects it above.
#[test]
fn c95_b4_other_channels_keep_ordinary_semantics() {
    let src = r#"static const char *p = "abc";
void __utiny_globals_init_evil(void) { p = "xyz"; }
int main(void) { __utiny_globals_init_evil(); return p[0]; }
"#;
    let (vm_exit, _) = vm_run("b4-other-vm", src);
    assert_eq!(vm_exit, 120, "B4 VM");
    let (llvm_exit, _) = native_ok("b4-other-llvm", src, LLVM_IR_BACKEND);
    assert_eq!(llvm_exit, 120, "B4 llvm-ir");
    let (clang_exit, _) = clang_run("b4-other-clang", src);
    assert_eq!(clang_exit, 120, "B4 clang");
}

#[test]
fn c95_allowed_literal_shapes_stay_four_channel() {
    assert_four_channel_parity(
        "c95-allow-p0",
        r#"static const char *p = "abc";
int main(void) { return p[0]; }
"#,
        97,
    );
    assert_four_channel_parity(
        "c95-allow-p3",
        r#"static const char *p = "abcd";
int main(void) { return p[3]; }
"#,
        100,
    );
    assert_four_channel_parity(
        "c95-allow-names",
        r#"static const char *names[2] = {"a", "b"};
int main(void) { return names[1][0]; }
"#,
        98,
    );
    assert_four_channel_parity(
        "c95-allow-t03",
        r#"static const char *t[2] = {"abcd", "e"};
int main(void) { return t[0][3]; }
"#,
        100,
    );
    assert_four_channel_parity(
        "c95-allow-p-nul",
        r#"static const char *p = "abcd";
int main(void) { return (unsigned char)p[4]; }
"#,
        0,
    );
    assert_four_channel_parity(
        "c95-allow-p5-nul",
        r#"static const char *p = "abcde";
int main(void) { return (unsigned char)p[5]; }
"#,
        0,
    );
    assert_four_channel_parity(
        "c95-allow-const-expr",
        r#"static const char *p = "abc";
int main(void) { return p[1 - 1]; }
"#,
        97,
    );
    assert_four_channel_parity(
        "c95-allow-arr-sum",
        r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { return arr[0][0] + arr[1][1]; }
"#,
        197,
    );
    assert_four_channel_parity(
        "c95-allow-const-cell",
        r#"static const char * const s = "xyz";
int main(void) { return s[0]; }
"#,
        120,
    );
    assert_four_channel_parity(
        "c95-allow-branch",
        r#"static const char *p = "abc";
int main(void) { return p[0] == 'a' ? p[1] : p[2]; }
"#,
        98,
    );
}

/// Dynamic indices stay valid in VM/llvm-ir/clang (four-channel semantics),
/// but c11-emit now rejects them conservatively and publishes nothing.
#[test]
fn c95_dynamic_index_c11_rejected_other_channels_parity() {
    let cases = [
        (
            "c95-dyn-expr",
            r#"static const char *p = "abc";
int main(void) { return p[p[0] - 'a']; }
"#,
            97,
        ),
        (
            "c95-dyn-pointer",
            r#"static const char *p = "abc";
int main(void) { int i = 1; return (unsigned char)p[i]; }
"#,
            98,
        ),
        (
            "c95-dyn-array",
            r#"static const char *arr[2] = {"ab", "cd"};
int main(void) { int i = 1; return (unsigned char)arr[i][1]; }
"#,
            100,
        ),
    ];
    for (tag, src, exit) in cases {
        let (vm_exit, _) = vm_run(&format!("{tag}-vm"), src);
        assert_eq!(vm_exit, exit, "{tag}: VM exit");
        let (llvm_exit, _) = native_ok(&format!("{tag}-llvm"), src, LLVM_IR_BACKEND);
        assert_eq!(llvm_exit, exit, "{tag}: llvm-ir exit");
        let (clang_exit, _) = clang_run(&format!("{tag}-clang"), src);
        assert_eq!(clang_exit, exit, "{tag}: clang exit");
        expect_c11_rejected(tag, src, None);
    }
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

/// Module mode (`--emit obj`) still statically initializes a const cell that
/// points at a mutable module object. B1 only rejects the WholeProgram
/// per-function replay path.
#[test]
fn c95_module_obj_const_pointer_to_mutable_unchanged() {
    const MODULE_MANIFEST: &str = r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#;
    let p = TempProject::new("c95-module-b1");
    p.write(
        "tu.c",
        r#"static const char *m = "abc";
static const char ** const q = &m;
int get(void) { return (*q)[0]; }
"#,
    );
    p.write(
        "driver.c",
        "extern int get(void);\nint main(void) { return get(); }\n",
    );
    p.write("project.json", MODULE_MANIFEST);
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-native",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--cc-arg",
            "-O0",
            "--out",
            "c95.o",
        ],
    );
    assert!(
        out.status.success(),
        "[module-b1] build failed: {}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let link = Command::new("clang")
        .current_dir(p.path())
        .args(["-o", "c95_prog", "c95.o", "driver.c"])
        .output()
        .expect("spawn clang link");
    assert!(
        link.status.success(),
        "[module-b1] clang link failed: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(p.path().join("c95_prog"))
        .current_dir(p.path())
        .output()
        .expect("run module binary");
    assert_eq!(run.status.code(), Some(97), "module obj const q value");
}
