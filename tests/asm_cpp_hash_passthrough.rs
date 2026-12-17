//! asm-cpp passthrough of unrecognized `#` lines (A-01 fix 1).
//!
//! In assembler-with-cpp mode gcc/clang never reject an unknown `#` line:
//! kernel-style comments (`#Kernel`, `#Setup`), line markers
//! (`# 1 "x.S"`) and even misspelled directives (`#includ`) are handed to
//! the assembler verbatim (x86 treats `#`-to-EOL as a comment). Measured
//! against clang 21.1.8 `clang -x assembler-with-cpp -E` on 2026-12-18
//! (L2-ASM whole-tree stats: `arch/x86/boot/header.o` et al.).
//!
//! TEST-ASM-CPP-17  asm-cpp passes unrecognized `#` lines through verbatim
//!                  (rc=0, output `.s` contains each `#` line unchanged,
//!                  supported directives still expand).
//! TEST-ASM-CPP-18  C mode keeps rejecting unknown directives
//!                  (`E-PP-DIRECTIVE`) — the passthrough is asm-cpp only.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

/// `arch/x86/boot/header.S` shape: assembler comments spelled as `#` lines
/// interleaved with real directives, plus a line marker and a misspelled
/// directive (clang passes all of them through in asm mode).
const HEADER_LIKE_S: &str = concat!(
    "#Kernel\n",
    "#define ANSWER 42\n",
    "#Setup\n",
    "# 1 \"x.S\"\n",
    "#ifdef ANSWER\n",
    "    movq $ANSWER, %rax\n",
    "#endif\n",
    "#includ typo.h\n",
    "    ret\n",
);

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
            "utiny-asm-hash-{}-{}-{}",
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

    fn asm_manifest(&self, files: &[&str]) {
        let listed = files
            .iter()
            .map(|f| format!("\"{f}\""))
            .collect::<Vec<_>>()
            .join(",");
        let manifest = format!(
            "{{\"language_profile\":\"asm-cpp/0.1\",\"target\":\"utiny-vm64-v2\",\"files\":[{listed}],\"include_dirs\":[\"include\"],\"defines\":{{\"__ASSEMBLY__\":\"1\"}}}}"
        );
        self.write("project.json", &manifest);
    }

    fn c_manifest(&self, files: &[&str]) {
        let listed = files
            .iter()
            .map(|f| format!("\"{f}\""))
            .collect::<Vec<_>>()
            .join(",");
        let manifest = format!(
            "{{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[{listed}],\"include_dirs\":[\"include\"],\"defines\":{{}}}}"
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

/// TEST-ASM-CPP-17: unknown `#` lines survive preprocessing verbatim while
/// the supported directives still work.
#[test]
fn test_asm_cpp_17_hash_lines_pass_through_directives_still_work() {
    let p = TempProject::new("passthrough");
    p.write("include/empty.h", "#define UNUSED 0\n");
    p.write("lib.S", HEADER_LIKE_S);
    p.asm_manifest(&["lib.S"]);

    let out = run_utiny(&["check", "--manifest", "project.json"], p.path());
    assert!(
        out.status.success(),
        "TEST-ASM-CPP-17: check must pass when unknown `#` lines are present; stderr: {}",
        stderr_of(&out)
    );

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
        "TEST-ASM-CPP-17: build --emit asm must succeed; stderr: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(p.path().join("lib.asm")).expect("read lib.asm");
    for raw in ["#Kernel", "#Setup", "# 1 \"x.S\"", "#includ typo.h"] {
        assert!(
            text.lines().any(|line| line == raw),
            "TEST-ASM-CPP-17: unknown `#` line `{raw}` must reach the output verbatim:\n{text}"
        );
    }
    assert!(
        text.lines().any(|line| line.contains("movq $42, %rax")),
        "TEST-ASM-CPP-17: #define/#ifdef must keep expanding: {text}"
    );
    for directive in ["#define", "#ifdef", "#endif", "#include"] {
        assert!(
            !text.contains(directive),
            "TEST-ASM-CPP-17: supported directive `{directive}` must not survive: {text}"
        );
    }
}

/// TEST-ASM-CPP-18: C mode keeps the historical behavior — an unknown
/// directive is a structured preprocessor error.
#[test]
fn test_asm_cpp_18_c_mode_still_rejects_unknown_hash_directive() {
    let p = TempProject::new("cmode");
    p.write("include/empty.h", "#define UNUSED 0\n");
    p.write("a.c", "#Kernel\nint answer(void) { return 42; }\n");
    p.c_manifest(&["a.c"]);

    let out = run_utiny(&["check", "--manifest", "project.json"], p.path());
    assert!(
        !out.status.success(),
        "TEST-ASM-CPP-18: C mode must keep rejecting `#Kernel`"
    );
    let err = stderr_of(&out);
    assert!(
        err.contains("E-PP-DIRECTIVE"),
        "TEST-ASM-CPP-18: expected E-PP-DIRECTIVE, got: {err}"
    );
    assert!(
        err.contains("unsupported preprocessor directive #Kernel"),
        "TEST-ASM-CPP-18: expected the historical diagnostic text, got: {err}"
    );
}
