// N-01 (2026-12-18): an entry-less translation unit must compile to unlinked
// artifacts. `--emit obj|llvm-ir|c11` on a program where no module exports the
// entry symbol skips IR linking (no `E-LINK-ENTRY`) and emits the single
// verified module directly (`SPEC-NATIVE-001` AC-NATIVE-12). Linked forms
// (`exe|staticlib|cdylib|utir`) keep the entry-mandatory link (AC-NATIVE-12
// last clause), and entry-bearing programs keep the whole-program path
// (AC-NATIVE-12 regression guard).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, panic};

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
        let dir = std::env::temp_dir().join(format!("utiny-n01-{tag}-{}-{n}", std::process::id()));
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
        // Temp projects run in panicking tests: ignore teardown races.
        let _ = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            let _ = fs::remove_dir_all(&self.0);
        }));
    }
}

/// An entry-less C11/0.3 translation unit: one module, public functions, one
/// static helper, and one call to a function defined nowhere in the project.
const TU_C: &str = "extern int ext_probe(int x);\n\
                    static int helper(int x) { return x * 2; }\n\
                    int add3(int a, int b, int c) { return ext_probe(a) + b + c; }\n\
                    int double_it(int v) { return helper(v); }\n";

fn write_entryless_tu(p: &TempProject) {
    p.write("tu.c", TU_C);
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","modules":[{"id":"tu.c","files":["tu.c"]}]}"#,
    );
}

fn nm_lines(obj: &Path, undefined_only: bool) -> Vec<String> {
    let mut cmd = Command::new("nm");
    if undefined_only {
        cmd.arg("-u");
    } else if cfg!(target_os = "macos") {
        cmd.arg("-gU");
    } else {
        cmd.arg("--defined-only");
    }
    let out = cmd.arg(obj).output().expect("spawn nm");
    assert!(
        out.status.success(),
        "nm failed on {}: {}",
        obj.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

fn assert_object_magic(bytes: &[u8]) {
    if cfg!(target_os = "macos") {
        assert_eq!(
            &bytes[0..4],
            &[0xcf, 0xfa, 0xed, 0xfe],
            "Mach-O object magic"
        );
    } else {
        assert_eq!(&bytes[0..4], b"\x7fELF", "ELF object magic");
        assert_eq!(
            u16::from_le_bytes([bytes[16], bytes[17]]),
            1,
            "e_type must be ET_REL"
        );
    }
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

// N-01-01 (also N-01-08): `--emit obj` on an entry-less c11/0.3 unit succeeds,
// the object carries the C ABI external names (no module prefix), and the
// unresolved import stays an undefined symbol. With `--safety-checks off` the
// object references no utiny runtime symbol (freestanding usage, AC-NATIVE-12).
#[test]
fn test_n01_01_emit_obj_noentry_c_abi_symbols() {
    let p = TempProject::new("obj");
    write_entryless_tu(&p);
    let out = build(&p, &["--emit", "obj", "--safety-checks", "off"], "tu.o");
    assert!(
        out.status.success(),
        "entry-less --emit obj must succeed: {}",
        err_of(&out)
    );
    let bytes = fs::read(p.0.join("tu.o")).expect("read tu.o");
    assert_object_magic(&bytes);
    let defined = nm_lines(&p.0.join("tu.o"), false).join("\n");
    assert!(
        defined.contains("add3"),
        "object must export C ABI name `add3` without a module prefix: {defined}"
    );
    assert!(
        defined.contains("double_it"),
        "object must export C ABI name `double_it`: {defined}"
    );
    let undefined = nm_lines(&p.0.join("tu.o"), true).join("\n");
    assert!(
        undefined.contains("ext_probe"),
        "unresolved import must survive as an undefined symbol: {undefined}"
    );
    assert!(
        !undefined.contains("utiny"),
        "with --safety-checks off the object must not reference utiny runtime symbols: {undefined}"
    );
}

// N-01-02: `--emit llvm-ir` on an entry-less unit writes the verified `.ll`
// text offline, deterministically.
#[test]
fn test_n01_02_emit_llvm_ir_noentry_offline() {
    let p = TempProject::new("ll");
    write_entryless_tu(&p);
    let out = build(&p, &["--emit", "llvm-ir"], "tu.ll");
    assert!(
        out.status.success(),
        "entry-less --emit llvm-ir must succeed: {}",
        err_of(&out)
    );
    let ll = fs::read_to_string(p.0.join("tu.ll")).expect("read tu.ll");
    assert!(ll.contains("define"), "must contain a definition: {ll}");
    assert!(
        ll.contains("declare"),
        "the unresolved import must be a declaration: {ll}"
    );
    let out2 = build(&p, &["--emit", "llvm-ir"], "tu2.ll");
    assert!(
        out2.status.success(),
        "rebuild must succeed: {}",
        err_of(&out2)
    );
    assert_eq!(
        ll,
        fs::read_to_string(p.0.join("tu2.ll")).expect("read tu2.ll"),
        "llvm-ir emission must be byte-identical across runs"
    );
}

// N-01-03: `--backend c11-emit` lowers the entry-less unit to C text with the
// definition and the extern reference, and `--emit obj` compiles it.
#[test]
fn test_n01_03_emit_c11_backend_noentry() {
    let p = TempProject::new("c11emit");
    write_entryless_tu(&p);
    let out = build(&p, &["--backend", "c11-emit", "--emit", "c11"], "tu_gen.c");
    assert!(
        out.status.success(),
        "entry-less --backend c11-emit --emit c11 must succeed: {}",
        err_of(&out)
    );
    let text = fs::read_to_string(p.0.join("tu_gen.c")).expect("read tu_gen.c");
    assert!(text.contains("add3"), "C text must define add3: {text}");
    assert!(
        text.contains("ext_probe"),
        "C text must reference the extern ext_probe: {text}"
    );
    let out = build(&p, &["--backend", "c11-emit", "--emit", "obj"], "tu_c.o");
    assert!(
        out.status.success(),
        "entry-less --backend c11-emit --emit obj must succeed: {}",
        err_of(&out)
    );
    let defined = nm_lines(&p.0.join("tu_c.o"), false).join("\n");
    assert!(
        defined.contains("add3"),
        "c11-emit object must export C ABI name add3: {defined}"
    );
}

// N-01-04 (regression guard): linked forms keep the entry-mandatory link, so an
// entry-less unit must still fail with `E-LINK-ENTRY`.
#[test]
fn test_n01_04_entryless_linked_forms_still_require_entry() {
    for emit in ["exe", "staticlib", "cdylib", "utir"] {
        let p = TempProject::new("guard");
        write_entryless_tu(&p);
        let out = build(&p, &["--emit", emit], "artifact.bin");
        assert!(
            !out.status.success(),
            "--emit {emit} on an entry-less unit must still fail"
        );
        let err = err_of(&out);
        assert!(
            err.contains("E-LINK-ENTRY"),
            "--emit {emit} must report E-LINK-ENTRY: {err}"
        );
    }
}

// N-01-05: several entry-less modules cannot be emitted unlinked through one
// `--out` path: deterministic usage error, exit code 2.
#[test]
fn test_n01_05_multi_module_noentry_is_usage_error() {
    let p = TempProject::new("multi");
    p.write("a.c", "int add_a(int x) { return x + 1; }\n");
    p.write("b.c", "int add_b(int x) { return x + 2; }\n");
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","modules":[{"id":"a.c","files":["a.c"]},{"id":"b.c","files":["b.c"]}]}"#,
    );
    let out = build(&p, &["--emit", "obj"], "app.o");
    assert_eq!(
        out.status.code(),
        Some(2),
        "multi-module entry-less obj must be a usage error: {}",
        err_of(&out)
    );
    let err = err_of(&out);
    assert!(
        err.contains("E-NATIVE-OBJ-MULTI-MODULE"),
        "usage error must name E-NATIVE-OBJ-MULTI-MODULE: {err}"
    );
}

// N-01-07 (regression guard): an entry-bearing program keeps the whole-program
// path — a linked single object at `--out`, never the multi-module usage error.
#[test]
fn test_n01_07_entry_program_obj_whole_program_unchanged() {
    let p = TempProject::new("entry");
    p.write(
        "main.c",
        "int libval(int x);\nint main(void) { return libval(2) - 2; }\n",
    );
    p.write("lib.c", "int libval(int x) { return x + 40; }\n");
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","modules":[{"id":"main.c","files":["main.c"]},{"id":"lib.c","files":["lib.c"]}]}"#,
    );
    let out = build(&p, &["--emit", "obj"], "app.o");
    assert!(
        out.status.success(),
        "entry-bearing multi-module --emit obj must keep the whole-program path: {}",
        err_of(&out)
    );
    let bytes = fs::read(p.0.join("app.o")).expect("read app.o");
    assert_object_magic(&bytes);
    let defined = nm_lines(&p.0.join("app.o"), false).join("\n");
    assert!(
        defined.contains("main"),
        "whole-program object must export main: {defined}"
    );
}

// N-01-09: the new diagnostic code is wired into `--explain` (AC-NATIVE-10).
#[test]
fn test_n01_09_explain_registry_covers_new_code() {
    let out = run_cli(Path::new("."), &["--explain", "E-NATIVE-OBJ-MULTI-MODULE"]);
    assert!(
        out.status.success(),
        "--explain E-NATIVE-OBJ-MULTI-MODULE must be registered: {}",
        err_of(&out)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("E-NATIVE-OBJ-MULTI-MODULE"),
        "explain output must name the code: {stdout}"
    );
}
