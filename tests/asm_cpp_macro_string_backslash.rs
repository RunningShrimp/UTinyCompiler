//! A-02F regression: `#` stringize must keep backslash bytes in `asm-cpp/0.1`.
//!
//! Attribution (A-02, 2026-12-18): C macros that stringize (`#x`, the kernel's
//! `__stringify`) doubled the backslashes of the raw argument spelling
//! (`\nr` -> `\\nr`), so `nospec-branch.h` ALTERNATIVE lines assembled with
//! `unknown token in expression` and the `entry.o`/`entry_64.o` utiny objects
//! could not be produced at all. clang 21.1.8 `-x assembler-with-cpp`
//! (measured 2026-12-18) keeps backslashes verbatim while stringizing and
//! still escapes embedded quotes (`"q"` -> `"\"q\""`). C11 modes keep the
//! C11 6.10.3.2p2 escaping (backslash doubled) — locked here as well.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn cc() -> &'static str {
    "/usr/bin/clang"
}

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

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-a02f-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        if let Some(parent) = Path::new(rel).parent() {
            fs::create_dir_all(self.0.join(parent)).expect("create subdir");
        }
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    fn manifest(&self, profile: &str, files: &[&str]) {
        let list: Vec<String> = files.iter().map(|f| format!("\"{f}\"")).collect();
        let manifest = format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[{}],\"include_dirs\":[\"include\"],\"defines\":{{}}}}",
            list.join(",")
        );
        self.write("project.json", &manifest);
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

/// A-02F-1: the stage-1 audit text must keep the stringized argument's
/// backslashes byte for byte (plain `#x`, kernel-style two-level
/// `__stringify`, a doubled `\\` argument) while still escaping quotes.
#[test]
fn a02f_asm_stringize_keeps_backslash_bytes() {
    let p = TempProject::new("str");
    p.write(
        "lib.S",
        concat!(
            "#define STR(x) #x\n",
            "#define __stringify_1(x...) #x\n",
            "#define __stringify(x...) __stringify_1(x)\n",
            "\t.ascii STR(\\nr)\n",
            "\t.ascii __stringify(mov $(\\nr/2), \\reg)\n",
            "\t.ascii STR(a\\\\b)\n",
            "\t.ascii STR(\"q\")\n",
        ),
    );
    p.manifest("asm-cpp/0.1", &["lib.S"]);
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
        "A-02F-1: --emit asm must succeed; stderr: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(p.path().join("lib.asm")).expect("read lib.asm");
    assert!(
        text.contains("\"\\nr\""),
        "A-02F-1: the stringized backslash must stay one backslash: {text}"
    );
    assert!(
        !text.contains("\"\\\\nr\""),
        "A-02F-1: stringize must not double the backslash: {text}"
    );
    assert!(
        text.contains("\"mov $(\\nr/2), \\reg\""),
        "A-02F-1: kernel-style __stringify must keep both backslashes: {text}"
    );
    assert!(
        text.contains("\"a\\\\b\""),
        "A-02F-1: a doubled backslash argument must stay doubled: {text}"
    );
    assert!(
        text.contains("\\\"q\\\""),
        "A-02F-1: stringize must still escape embedded quotes (clang parity): {text}"
    );
}

/// A-02F-2: end to end, the assembled `.text` bytes must match what clang
/// produces directly from the same `.S` source (LF + `n`, not `\` + `n`).
#[test]
fn a02f_asm_stringize_object_section_matches_clang() {
    let p = TempProject::new("obj");
    p.write(
        "lib.S",
        "#define STR(x) #x\n\t.text\nstr_lit:\n\t.ascii STR(\\nr)\n\t.byte 1\n",
    );
    p.manifest("asm-cpp/0.1", &["lib.S"]);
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
            "obj",
            "--cc",
            cc(),
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--out",
            "lib.o",
        ],
        p.path(),
    );
    assert!(
        out.status.success(),
        "A-02F-2: --emit obj must succeed; stderr: {}",
        stderr_of(&out)
    );
    let utiny_obj = p.path().join("lib.o");
    let ref_obj = p.path().join("ref.o");
    let direct = Command::new(cc())
        .args([
            "-x",
            "assembler-with-cpp",
            "-c",
            "lib.S",
            "-o",
            ref_obj.to_str().unwrap(),
        ])
        .current_dir(p.path())
        .output()
        .expect("spawn cc for reference object");
    assert!(
        direct.status.success(),
        "A-02F-2: the reference clang assemble must succeed: {}",
        String::from_utf8_lossy(&direct.stderr)
    );
    let utiny_dump = Command::new("objdump")
        .args(["-s", "-j", ".text"])
        .arg(utiny_obj.to_str().unwrap())
        .output()
        .expect("spawn objdump on utiny object");
    let ref_dump = Command::new("objdump")
        .args(["-s", "-j", ".text"])
        .arg(ref_obj.to_str().unwrap())
        .output()
        .expect("spawn objdump on reference object");
    let utiny_text = String::from_utf8_lossy(&utiny_dump.stdout).into_owned();
    let ref_text = String::from_utf8_lossy(&ref_dump.stdout).into_owned();
    let utiny_bytes = utiny_text
        .split_once("Contents of section .text:")
        .expect("utiny object must have a .text section")
        .1;
    let ref_bytes = ref_text
        .split_once("Contents of section .text:")
        .expect("reference object must have a .text section")
        .1;
    assert_eq!(
        utiny_bytes, ref_bytes,
        "A-02F-2: the .text section must match the clang-direct object byte for byte"
    );
}

/// A-02F-3: C11 keeps its own semantics — stringize doubles the backslash
/// (C11 6.10.3.2p2) and a macro-body string literal keeps `\n` meaning LF.
#[test]
fn a02f_c11_stringize_and_literals_keep_c11_semantics() {
    let p = TempProject::new("c11");
    p.write(
        "m.c",
        concat!(
            "#define STR(x) #x\n",
            "#define LIT \"a\\nb\"\n",
            "int main(void) {\n",
            "\tchar s[] = STR(a\\nb);\n",
            "\tchar l[] = LIT;\n",
            "\tif (s[1] != '\\\\' || s[2] != 'n') return 1;\n",
            "\tif (l[1] != '\\n') return 2;\n",
            "\treturn 42;\n",
            "}\n",
        ),
    );
    p.manifest("c11/0.3", &["m.c"]);
    let out = run_utiny(
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--emit",
            "exe",
            "--cc",
            cc(),
            "--out",
            "prog",
        ],
        p.path(),
    );
    assert!(
        out.status.success(),
        "A-02F-3: the C build must succeed; stderr: {}",
        stderr_of(&out)
    );
    let prog = p.path().join("prog");
    let run = Command::new(&prog).output().expect("run C program");
    assert_eq!(
        run.status.code(),
        Some(42),
        "A-02F-3: stringize must escape (s = a\\nb verbatim) and the literal must mean LF"
    );
}
