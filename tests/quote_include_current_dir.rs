//! Quoted `#include` must search the including file's directory first
//! (A-01 fix 2).
//!
//! C11 6.10.2p4 / gcc & clang quoted-include search: the directory of the
//! file containing the directive is searched before the `-I` include dirs
//! (`#include "b.inc"` from `sub/a.S` resolves to `sub/b.inc`; `#include
//! "../c.inc"` normalizes against the includer directory). Measured against
//! clang 21.1.8 on 2026-12-18 (L2-ASM whole-tree stats: `arch/x86/kernel/
//! head_64.o` `#include "verify_cpu.S"`, `arch/x86/realmode/rm/
//! trampoline_common.S` `#include "../../kernel/verify_cpu.S"`).
//!
//! TEST-ASM-CPP-19  asm-cpp resolves a same-directory quoted include and a
//!                  `..`-relative quoted include without any `-I` help.
//! TEST-ASM-CPP-20  when a same-named file also exists in an `-I` dir, the
//!                  including file's directory wins (asm-cpp).
//! TEST-ASM-CPP-21  C mode keeps the same rule (regression guard).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT_ID: AtomicU32 = AtomicU32::new(0);

fn utiny_bin() -> PathBuf {
    if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
        return PathBuf::from(p);
    }
    let exe = std::env::current_exe().expect("current_exe");
    let profile_dir = exe.parent().and_then(Path::parent).expect("profile dir");
    profile_dir.join("utiny")
}

fn run_utiny(args: &[&str], cwd: &Path) -> Output {
    Command::new(utiny_bin())
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("spawn utiny binary")
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

struct TempProject {
    dir: PathBuf,
}

impl TempProject {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "utiny-quote-inc-{}-{}-{}",
            tag,
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&dir).expect("create temp project dir");
        Self { dir }
    }

    fn write(&self, rel: &str, contents: &str) {
        let path = self.dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(path, contents).expect("write file");
    }

    /// `include_dirs` parameterizes the `-I` set so no included file under
    /// test is reachable through it unless placed there on purpose.
    fn manifest(&self, profile: &str, files: &[&str], include_dirs: &[&str]) {
        let listed = files
            .iter()
            .map(|f| format!("\"{f}\""))
            .collect::<Vec<_>>()
            .join(",");
        let dirs = include_dirs
            .iter()
            .map(|d| format!("\"{d}\""))
            .collect::<Vec<_>>()
            .join(",");
        let manifest = format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[{listed}],\"include_dirs\":[{dirs}],\"defines\":{{\"__ASSEMBLY__\":\"1\"}}}}"
        );
        self.write("project.json", &manifest);
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn emit_asm(p: &TempProject) -> String {
    let out = run_utiny(
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--backend",
            "asm-emit",
            "--emit",
            "asm",
            "--out",
            "lib.asm",
        ],
        p.path(),
    );
    assert!(
        out.status.success(),
        "build --emit asm must succeed; stderr: {}",
        stderr_of(&out)
    );
    fs::read_to_string(p.path().join("lib.asm")).expect("read lib.asm")
}

/// TEST-ASM-CPP-19: same-directory and `..`-relative quoted includes resolve
/// against the including file's directory, with no matching `-I` entry.
#[test]
fn test_asm_cpp_19_quote_include_resolves_includer_dir() {
    let p = TempProject::new("incdir");
    p.write("sub/b.inc", "#define BVAL 2\n");
    p.write("c.inc", "#define CVAL 3\n");
    p.write("incdir/other.inc", "#define OTHER 9\n");
    p.write(
        "sub/a.S",
        "#include \"b.inc\"\n#include \"../c.inc\"\n    .text\n    movq $BVAL, %rax\n    movq $CVAL, %rbx\n    ret\n",
    );
    p.manifest("asm-cpp/0.1", &["sub/a.S"], &["incdir"]);
    let text = emit_asm(&p);
    assert!(
        text.lines().any(|line| line.contains("movq $2, %rax")),
        "TEST-ASM-CPP-19: `sub/b.inc` must resolve via the includer dir: {text}"
    );
    assert!(
        text.lines().any(|line| line.contains("movq $3, %rbx")),
        "TEST-ASM-CPP-19: `../c.inc` must resolve against the includer dir: {text}"
    );
    assert!(
        !text.contains("#include"),
        "TEST-ASM-CPP-19: include directives must not survive: {text}"
    );
}

/// TEST-ASM-CPP-20: shadowing — the includer dir beats the `-I` dir when
/// both carry a same-named include.
#[test]
fn test_asm_cpp_20_includer_dir_shadows_include_dir() {
    let p = TempProject::new("shadow");
    p.write("sub/b.inc", "#define BVAL 2\n");
    p.write("incdir/b.inc", "#define BVAL 99\n");
    p.write(
        "sub/a.S",
        "#include \"b.inc\"\n    .text\n    movq $BVAL, %rax\n    ret\n",
    );
    p.manifest("asm-cpp/0.1", &["sub/a.S"], &["incdir"]);
    let text = emit_asm(&p);
    assert!(
        text.lines().any(|line| line.contains("movq $2, %rax")),
        "TEST-ASM-CPP-20: the includer dir must win over -I: {text}"
    );
    assert!(
        !text.contains("movq $99"),
        "TEST-ASM-CPP-20: the -I copy must not be picked: {text}"
    );
}

/// TEST-ASM-CPP-21: C mode keeps the includer-dir-first rule (the C path
/// already resolved same-directory headers; pin it against regressions).
#[test]
fn test_asm_cpp_21_c_mode_quote_include_includer_dir_first() {
    let p = TempProject::new("cmode");
    p.write("sub/b.h", "#define BVAL 2\n");
    p.write("incdir/b.h", "#define BVAL 99\n");
    p.write(
        "sub/a.c",
        "#include \"b.h\"\n#if BVAL != 2\n#error wrong b.h picked\n#endif\nint answer(void) { return BVAL; }\n",
    );
    p.manifest("c11/0.3", &["sub/a.c"], &["incdir"]);
    let out = run_utiny(&["check", "--manifest", "project.json"], p.path());
    assert!(
        out.status.success(),
        "TEST-ASM-CPP-21: C quoted include must resolve from the includer dir; stderr: {}",
        stderr_of(&out)
    );
}
