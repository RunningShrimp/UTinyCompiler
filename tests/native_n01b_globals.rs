// N-01b (2026-12-18): entry-less modules must support the module-level
// constructs the whole-program path supports — mutable and immutable file-scope
// globals (scalar, aggregate, array, pointer), static globals, initializers,
// const globals, pointer globals aliasing other globals, string literals, and
// functions sharing state through globals. `--emit obj|c11|llvm-ir` on the
// c11-emit backend currently dies in the LIR lowering with
// `E-LIR-UNSUPPORTED-INST` (mutable GlobalCell), and the llvm-ir backend
// loses non-zero initializers (the `__utiny_globals_init` function becomes
// dead code without an entry point). The fix models a mutable global as one
// module-level cell (matching the llvm-ir backend's `intern_global_cell`)
// plus a static initializer translated from the init segment
// (AC-NATIVE-12 extension, N-01b).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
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
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("build utiny");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn err_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("utiny-n01b-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp project dir");
        TempProject(dir)
    }

    fn write(&self, name: &str, content: &str) {
        let path = self.0.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, content).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every construct the whole-program path supports, in one entry-less unit.
const TU_C: &str = "int counter;\n\
                    static int hidden;\n\
                    int arr[4] = {1, 2, 3, 0};\n\
                    const int scale = 7;\n\
                    int *alias = &arr[1];\n\
                    static const char *msg = \"hi\";\n\
                    void bump(void) { counter++; hidden += 2; }\n\
                    int read(void) { return counter + arr[0] + scale + *alias; }\n\
                    void swap_ends(void) { int t = arr[0]; arr[0] = arr[3]; arr[3] = t; }\n";

fn write_tu(p: &TempProject) {
    p.write("tu.c", TU_C);
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#,
    );
}

fn build(p: &TempProject, extra: &[&str], out: &str) -> Output {
    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--target",
        "native",
        "--out",
        out,
    ];
    args.extend_from_slice(extra);
    run_cli(&p.0, &args)
}

fn nm_lines(obj: &Path, undefined_only: bool) -> String {
    let mut cmd = Command::new("nm");
    if undefined_only {
        cmd.arg("-u");
    } else {
        cmd.arg("--defined-only");
    }
    let out = cmd.arg(obj).output().expect("spawn nm");
    assert!(
        out.status.success(),
        "nm failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Links the emitted artifact against a driver `main` with the host clang and
/// runs it: the kernel-style semantic oracle (the .o is consumed by an
/// external linker, exactly like kernel translation units).
fn link_and_run(p: &TempProject, artifact: &str, driver: &str, expected: i32) {
    p.write(
        "driver.c",
        &format!("extern void bump(void);\nextern void swap_ends(void);\nextern int read(void);\nint main(void) {{ {driver} }}"),
    );
    // An  artifact is clang-only (gcc does not consume LLVM IR).
    let cc = if artifact.ends_with(".ll") || cfg!(target_os = "macos") {
        "clang"
    } else {
        "gcc"
    };
    let clang_args: Vec<String> = if artifact.ends_with(".ll") {
        vec![
            "-x".to_owned(),
            "ir".to_owned(),
            artifact.to_owned(),
            "-x".to_owned(),
            "none".to_owned(),
        ]
    } else {
        vec![artifact.to_owned()]
    };
    let out = Command::new(cc)
        .current_dir(&p.0)
        .args(clang_args)
        .args(["driver.c", "-o", "prog"])
        .output()
        .expect("spawn cc");
    assert!(
        out.status.success(),
        "linking {artifact} against a driver must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = Command::new(p.0.join("prog")).output().expect("run prog");
    assert_eq!(
        run.status.code(),
        Some(expected),
        "linked program must return {expected} (initializers, sharing and swap semantics)"
    );
}

// N-01B-01: the zero-initialized mutable global + all exports on the
// c11-emit object path, with no utiny runtime symbols.
#[test]
fn test_n01b_01_c11_obj_zero_global_and_symbols() {
    let p = TempProject::new("c11obj");
    write_tu(&p);
    let out = build(
        &p,
        &[
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--safety-checks",
            "off",
        ],
        "tu.o",
    );
    assert!(
        out.status.success(),
        "c11-emit obj with mutable globals must succeed: {}",
        err_of(&out)
    );
    let defined = nm_lines(&p.0.join("tu.o"), false);
    for sym in ["counter", "bump", "read", "arr", "alias"] {
        assert!(defined.contains(sym), "object must define {sym}: {defined}");
    }
    let undefined = nm_lines(&p.0.join("tu.o"), true);
    assert!(
        !undefined.contains("utiny"),
        "with --safety-checks off the object must not reference utiny runtime symbols: {undefined}"
    );
}

// N-01B-02: static globals stay module-private (not in the dynamic symbol
// set), while exported globals are visible.
#[test]
fn test_n01b_02_c11_static_global_privacy() {
    let p = TempProject::new("static");
    write_tu(&p);
    let out = build(
        &p,
        &[
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--safety-checks",
            "off",
        ],
        "tu.o",
    );
    assert!(out.status.success(), "build must succeed: {}", err_of(&out));
    let defined = nm_lines(&p.0.join("tu.o"), false);
    // A C  keeps a *local* symbol (b/d); the assert forbids the global
    // data class () for it.
    assert!(
        !defined.contains("D hidden"),
        "static global must not carry a global data symbol: {defined}"
    );
    assert!(
        !defined.contains("D msg_str"),
        "static string-literal array must stay private: {defined}"
    );
}

// N-01B-03: the initializer reaches the emitted C as a static initializer
// (`= {1, 2, 3, 0}`), and the semantics survive an external link: initial
// values, sharing across functions and the in-place swap.
#[test]
fn test_n01b_03_c11_initializer_and_runtime_semantics() {
    let p = TempProject::new("c11sem");
    write_tu(&p);
    let out = build(
        &p,
        &[
            "--backend",
            "c11-emit",
            "--emit",
            "c11",
            "--safety-checks",
            "off",
        ],
        "tu_gen.c",
    );
    assert!(
        out.status.success(),
        "c11 emit must succeed: {}",
        err_of(&out)
    );
    let text = fs::read_to_string(p.0.join("tu_gen.c")).expect("read tu_gen.c");
    assert!(
        text.contains("arr[4] = {") && text.contains("1, 2, 3, 0"),
        "initializer must be a static initializer in the C text: {text}"
    );
    assert!(
        text.contains("counter;") && text.contains("&arr[1]"),
        "zero-init global definition and pointer alias must be present: {text}"
    );
    // read() = counter(0) + arr[0](1) + scale(7) + *alias(arr[1]=2) = 10
    link_and_run(&p, "tu_gen.c", "return read();", 10);
    // bump x2 then swap: counter(2) + arr[0](0) + scale(7) + *alias(2) = 11
    link_and_run(
        &p,
        "tu_gen.c",
        "bump(); bump(); swap_ends(); return read();",
        11,
    );
}

// N-01B-04: the llvm-ir backend keeps cross-function mutable cells AND gains
// the static initializer (`@arr` must not be zeroinitialized), verified end to
// end through an external clang link of the .ll.
#[test]
fn test_n01b_04_llvm_ir_initializer_and_semantics() {
    let p = TempProject::new("llsem");
    write_tu(&p);
    let out = build(
        &p,
        &[
            "--backend",
            "llvm-ir",
            "--emit",
            "llvm-ir",
            "--safety-checks",
            "off",
        ],
        "tu.ll",
    );
    assert!(
        out.status.success(),
        "llvm-ir emit must succeed: {}",
        err_of(&out)
    );
    let ll = fs::read_to_string(p.0.join("tu.ll")).expect("read tu.ll");
    assert!(
        !ll.contains("@\"utiny.g.arr\" = global [4 x i32] zeroinitializer"),
        "arr must carry its initializer, not zeroinitializer: {ll}"
    );
    assert!(
        ll.contains("i32 1"),
        "the array initializer constants must appear in the global definition: {ll}"
    );
    // N-01c regression (2026-12-18): a const scalar initialized *after* the
    // string-literal global in the init segment used to lose its static
    // initializer (the literal-buffer store aborted the init interpreter), so
    // the shared cell fell back to zeroinitializer and read() returned 3.
    assert!(
        ll.contains("@\"utiny.g.scale\" = global i32 7, align"),
        "the const scalar initializer must land on the shared cell: {ll}"
    );
    link_and_run(&p, "tu.ll", "return read();", 10);
    link_and_run(
        &p,
        "tu.ll",
        "bump(); bump(); swap_ends(); return read();",
        11,
    );
}

// N-01B-05: the mutable global is exported on the llvm-ir object path too and
// the object carries the initialized value.
#[test]
fn test_n01b_05_llvm_ir_obj_exports_and_init() {
    let p = TempProject::new("llobj");
    write_tu(&p);
    let out = build(
        &p,
        &[
            "--backend",
            "llvm-ir",
            "--emit",
            "obj",
            "--safety-checks",
            "off",
        ],
        "tu.o",
    );
    assert!(
        out.status.success(),
        "llvm-ir obj must succeed: {}",
        err_of(&out)
    );
    let defined = nm_lines(&p.0.join("tu.o"), false);
    for sym in ["counter", "arr", "bump", "read"] {
        assert!(defined.contains(sym), "object must define {sym}: {defined}");
    }
    let undefined = nm_lines(&p.0.join("tu.o"), true);
    assert!(
        !undefined.contains("utiny"),
        "no utiny runtime symbols expected: {undefined}"
    );
}
