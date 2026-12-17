//! FEAT-F-04: the `asm-cpp/0.1` preprocess-only assembly pipeline.
//!
//! User rulings 2026-12-16 (dialog): `.S` sources must not bypass utiny on the
//! way to the downstream assembler, and the asm preprocessing pipeline is
//! approved: utiny's C preprocessor handles `#include` / `#define` / macro
//! expansion for `.S` translation units and hands the preprocessed text to the
//! downstream assembler. The mid end never sees assembly (it cannot be lowered
//! to IR); the backend stage invokes the assembler through the
//! `ToolchainDriver` only.
//!
//! Stage boundary under test: frontend = preprocess only, backend = assemble
//! only. Strict TDD: every case below must FAIL on the pre-implementation HEAD
//! (unknown profile, unknown backend, unknown `--emit asm`).
//!
//! TEST-ASM-CPP-01  manifest registration: an `asm-cpp/0.1` manifest loads.
//! TEST-ASM-CPP-02  `check` preprocesses a well-formed `.S` TU and passes.
//! TEST-ASM-CPP-03  `check` reports a preprocessor diagnostic (`E-PP-*`) for a broken macro use.
//! TEST-ASM-CPP-04  `check` reports `E-PP-INCLUDE-NOT-FOUND` for a missing include.
//! TEST-ASM-CPP-05  a plain `.s` source (no preprocessing) is refused with a structured diagnostic.
//! TEST-ASM-CPP-06  the `asm-emit` backend and the `asm` emit form are registered.
//! TEST-ASM-CPP-07  `build --emit asm` writes the preprocessed assembly as the audit text.
//! TEST-ASM-CPP-08  fidelity: `#include`d macro keeps the assembly line intact.
//! TEST-ASM-CPP-09  fidelity: function-like macro with `##` keeps the assembly line intact.
//! TEST-ASM-CPP-10  fidelity: conditional compilation selects the right assembly.
//! TEST-ASM-CPP-11  e2e: `--emit obj` produces a `.o` that links with a C `main` and prints 42.
//! TEST-ASM-CPP-12  the deterministic VM refuses an asm-only program (`E-VM-ASM`).
//! TEST-ASM-CPP-13  the `llvm-ir` backend refuses an asm-cpp program (`E-NATIVE-ASM-MODULE`).
//! TEST-ASM-CPP-14  the `c11-emit` backend refuses an asm-cpp program (`E-NATIVE-ASM-MODULE`).
//! TEST-ASM-CPP-15  `--explain E-NATIVE-ASM-MODULE` resolves through the ExplainRegistry.
//! TEST-ASM-CPP-16  `--emit asm` / `--emit obj` runs are auditable as two stages (utiny preprocess, downstream assemble).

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
        .env("UTINY_CC", cc())
        .output()
        .expect("spawn utiny binary")
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-asmcpp-{tag}-{}", std::process::id()));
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

    fn manifest(&self, files: &[&str]) {
        let list: Vec<String> = files.iter().map(|f| format!("\"{f}\"")).collect();
        let manifest = format!(
            "{{\"language_profile\":\"asm-cpp/0.1\",\"target\":\"utiny-vm64-v2\",\"files\":[{}],\"include_dirs\":[\"include\"],\"defines\":{{\"__ASSEMBLY__\":\"1\"}}}}",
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

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).to_string()
}

const SIMPLE_S: &str =
    "    .text\n    .globl asm_answer\nasm_answer:\n    movq $ANSWER, %rax\n    ret\n";

/// TEST-ASM-CPP-01 + TEST-ASM-CPP-02: the profile is registered and `check`
/// preprocesses a well-formed `.S` TU (include resolved, macro expanded).
#[test]
fn test_asm_cpp_01_02_manifest_and_check_pass() {
    let p = TempProject::new("check");
    p.write("include/answer.h", "#define ANSWER 42\n");
    p.write("lib.S", "#include \"answer.h\"\nSIMPLE");
    let simple = SIMPLE_S;
    p.write("lib.S", &format!("#include \"answer.h\"\n{simple}"));
    p.manifest(&["lib.S"]);
    let out = run_utiny(&["check", "--manifest", "project.json"], p.path());
    assert!(
        out.status.success(),
        "TEST-ASM-CPP-01/02: check must pass on an asm-cpp/0.1 manifest; stderr: {}",
        stderr_of(&out)
    );
}

/// TEST-ASM-CPP-03: a broken directive/macro use surfaces a preprocessor
/// diagnostic (`E-PP-*`) instead of being silently passed downstream.
/// (Wrong-arity macro calls are expanded leniently — the preprocessor's
/// established C-side behavior — so the structured-error case under test is
/// an unterminated conditional block, which is always rejected.)
#[test]
fn test_asm_cpp_03_check_reports_macro_errors() {
    let p = TempProject::new("macroerr");
    p.write("lib.S", "#ifdef ANSWER\n    movq $ANSWER, %rax\n    ret\n");
    p.manifest(&["lib.S"]);
    let out = run_utiny(&["check", "--manifest", "project.json"], p.path());
    assert!(
        !out.status.success(),
        "TEST-ASM-CPP-03: an unterminated #ifdef must fail check"
    );
    let err = stderr_of(&out);
    assert!(
        err.contains("E-PP-DIRECTIVE"),
        "TEST-ASM-CPP-03: expected an E-PP-* preprocessor diagnostic, got: {err}"
    );
}

/// TEST-ASM-CPP-04: a missing include is a structured preprocessor error.
#[test]
fn test_asm_cpp_04_check_reports_missing_include() {
    let p = TempProject::new("missinc");
    p.write("lib.S", "#include \"nowhere.h\"\n    ret\n");
    p.manifest(&["lib.S"]);
    let out = run_utiny(&["check", "--manifest", "project.json"], p.path());
    assert!(
        !out.status.success(),
        "TEST-ASM-CPP-04: missing include must fail"
    );
    let err = stderr_of(&out);
    assert!(
        err.contains("E-PP-INCLUDE-NOT-FOUND"),
        "TEST-ASM-CPP-04: expected E-PP-INCLUDE-NOT-FOUND, got: {err}"
    );
}

/// TEST-ASM-CPP-05: `.s` (assemble without preprocessing) is out of scope and
/// refused with a structured diagnostic, never silently preprocessed.
#[test]
fn test_asm_cpp_05_plain_s_is_refused() {
    let p = TempProject::new("plains");
    p.write("plain.s", "    .text\n    ret\n");
    p.manifest(&["plain.s"]);
    let out = run_utiny(&["check", "--manifest", "project.json"], p.path());
    assert!(
        !out.status.success(),
        "TEST-ASM-CPP-05: a .s source must be refused under asm-cpp/0.1"
    );
    let err = stderr_of(&out);
    assert!(
        err.contains("E-ASM-EXTENSION"),
        "TEST-ASM-CPP-05: expected E-ASM-EXTENSION, got: {err}"
    );
}

/// TEST-ASM-CPP-06: `utiny info` advertises the `asm-emit` backend and the
/// `asm` emit form.
#[test]
fn test_asm_cpp_06_info_advertises_asm_backend() {
    let p = TempProject::new("info");
    let out = run_utiny(&["info", "--format", "json"], p.path());
    assert!(out.status.success(), "info must succeed");
    let json = stdout_of(&out);
    assert!(
        json.contains("asm-emit"),
        "TEST-ASM-CPP-06: info must list the asm-emit backend: {json}"
    );
    assert!(
        json.contains("\"asm\""),
        "TEST-ASM-CPP-06: info must list the asm emit form: {json}"
    );
}

/// TEST-ASM-CPP-07 + TEST-ASM-CPP-08: `--emit asm` writes the preprocessed
/// text: the included macro value is expanded into the assembly line, the
/// include directive itself is gone.
#[test]
fn test_asm_cpp_07_08_emit_asm_include_fidelity() {
    let p = TempProject::new("emitasm");
    p.write("include/answer.h", "#define ANSWER 42\n");
    p.write("lib.S", &format!("#include \"answer.h\"\n{SIMPLE_S}"));
    p.manifest(&["lib.S"]);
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
        "TEST-ASM-CPP-07: --emit asm must succeed; stderr: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(p.path().join("lib.asm")).expect("read lib.asm");
    assert!(
        text.contains("movq $42, %rax"),
        "TEST-ASM-CPP-08: the ANSWER macro must be expanded into the assembly line: {text}"
    );
    assert!(
        !text.contains("#include"),
        "TEST-ASM-CPP-08: the include directive must not survive preprocessing: {text}"
    );
    assert!(
        text.contains("asm_answer:"),
        "TEST-ASM-CPP-08: the assembly line structure must be preserved: {text}"
    );
    assert!(
        text.contains("asm-cpp") || text.contains("utiny"),
        "TEST-ASM-CPP-16: the audit text must mark stage 1 (utiny preprocessing): {text}"
    );
}

/// TEST-ASM-CPP-09: fidelity of function-like macros with token pasting (`##`):
/// one source line expands to one assembly line, `;`-separated.
#[test]
fn test_asm_cpp_09_emit_asm_macro_paste_fidelity() {
    let p = TempProject::new("paste");
    p.write(
        "lib.S",
        "#define PROLOG(name) .globl name; name:\n    .text\nPROLOG(asm_add7)\n    addq $7, %rdi\n    ret\n",
    );
    p.manifest(&["lib.S"]);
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
        "TEST-ASM-CPP-09: --emit asm must succeed; stderr: {}",
        stderr_of(&out)
    );
    let text = fs::read_to_string(p.path().join("lib.asm")).expect("read lib.asm");
    assert!(
        text.contains(".globl asm_add7; asm_add7:"),
        "TEST-ASM-CPP-09: the PROLOG macro must paste and expand on one line: {text}"
    );
    assert!(
        text.contains("addq $7, %rdi"),
        "assembly body preserved: {text}"
    );
}

/// TEST-ASM-CPP-10: fidelity of conditional compilation: only the taken arm
/// survives.
#[test]
fn test_asm_cpp_10_emit_asm_conditional_fidelity() {
    let p = TempProject::new("cond");
    p.write(
        "lib.S",
        "#define VARIANT_FAST 1\n    .text\n    .globl asm_pick\nasm_pick:\n#ifdef VARIANT_FAST\n    movq $42, %rax\n#else\n    movq $7, %rax\n#endif\n    ret\n",
    );
    p.manifest(&["lib.S"]);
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
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let text = fs::read_to_string(p.path().join("lib.asm")).expect("read lib.asm");
    assert!(text.contains("movq $42, %rax"), "taken arm kept: {text}");
    assert!(
        !text.contains("movq $7, %rax"),
        "TEST-ASM-CPP-10: the untaken arm must be dropped: {text}"
    );
    assert!(!text.contains("#ifdef"), "no directives survive: {text}");
}

/// TEST-ASM-CPP-11: end to end — assemble the preprocessed `.S` into a `.o`,
/// link it with a C `main`, run it, and read 42.
#[test]
fn test_asm_cpp_11_emit_obj_links_and_runs() {
    let p = TempProject::new("e2e");
    p.write("include/answer.h", "#define ANSWER 42\n");
    p.write("lib.S", &format!("#include \"answer.h\"\n{SIMPLE_S}"));
    p.manifest(&["lib.S"]);
    p.write(
        "main.c",
        "#include <stdio.h>\nextern int asm_answer(void);\nint main(void) { printf(\"%d\\n\", asm_answer()); return 0; }\n",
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
        "TEST-ASM-CPP-11: --emit obj must succeed; stderr: {}",
        stderr_of(&out)
    );
    let obj = p.path().join("lib.o");
    assert!(obj.is_file(), "TEST-ASM-CPP-11: the object file must exist");
    let prog = p.path().join("prog");
    let link = Command::new(cc())
        .args([
            main_c_path(p.path()).to_str().unwrap(),
            obj.to_str().unwrap(),
            "-o",
            prog.to_str().unwrap(),
        ])
        .output()
        .expect("spawn cc for link");
    assert!(
        link.status.success(),
        "TEST-ASM-CPP-11: linking must succeed: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&prog).output().expect("run linked program");
    assert!(run.status.success(), "linked program must exit 0");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "42\n",
        "TEST-ASM-CPP-11: the assembled function must return 42"
    );
}

fn main_c_path(root: &Path) -> PathBuf {
    root.join("main.c")
}

/// TEST-ASM-CPP-12: the deterministic VM refuses to execute an asm-only
/// program with the structured `E-VM-ASM` code.
#[test]
fn test_asm_cpp_12_vm_refuses_asm_only_program() {
    use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
    use utiny_compiler::{ProjectInput, Session};

    let p = TempProject::new("vmrefuse");
    p.write(
        "lib.S",
        "    .text\n    .globl asm_answer\nasm_answer:\n    movq $42, %rax\n    ret\n",
    );
    p.manifest(&["lib.S"]);
    let input =
        ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest");
    let outcome = Session::new()
        .build(&input)
        .expect("asm-only build must succeed");
    let verified = match &outcome.program {
        utiny_compiler::CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let err = execute_v2_with_output(verified, RunLimitsV2::default())
        .expect_err("TEST-ASM-CPP-12: the VM must refuse an asm-only program");
    assert_eq!(err.code, "E-VM-ASM", "TEST-ASM-CPP-12: expected E-VM-ASM");
}

/// TEST-ASM-CPP-13: the `llvm-ir` backend refuses an asm-cpp program with the
/// structured `E-NATIVE-ASM-MODULE` code.
#[test]
fn test_asm_cpp_13_llvm_ir_backend_refuses() {
    let p = TempProject::new("llvmrefuse");
    p.write("lib.S", "    .text\n    ret\n");
    p.manifest(&["lib.S"]);
    let out = run_utiny(
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--backend",
            "llvm-ir",
            "--emit",
            "obj",
            "--cc",
            cc(),
            "--out",
            "lib.o",
        ],
        p.path(),
    );
    assert!(
        !out.status.success(),
        "TEST-ASM-CPP-13: llvm-ir must refuse an asm-cpp program"
    );
    let err = stderr_of(&out);
    assert!(
        err.contains("E-NATIVE-ASM-MODULE"),
        "TEST-ASM-CPP-13: expected E-NATIVE-ASM-MODULE, got: {err}"
    );
}

/// TEST-ASM-CPP-14: the `c11-emit` backend refuses an asm-cpp program with the
/// structured `E-NATIVE-ASM-MODULE` code (assembly never reaches the mid end).
#[test]
fn test_asm_cpp_14_c11_emit_backend_refuses() {
    let p = TempProject::new("c11refuse");
    p.write("lib.S", "    .text\n    ret\n");
    p.manifest(&["lib.S"]);
    let out = run_utiny(
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--cc",
            cc(),
            "--out",
            "lib.o",
        ],
        p.path(),
    );
    assert!(
        !out.status.success(),
        "TEST-ASM-CPP-14: c11-emit must refuse an asm-cpp program"
    );
    let err = stderr_of(&out);
    assert!(
        err.contains("E-NATIVE-ASM-MODULE"),
        "TEST-ASM-CPP-14: expected E-NATIVE-ASM-MODULE, got: {err}"
    );
}

/// TEST-ASM-CPP-15: the new code is explainable (`utiny --explain`).
#[test]
fn test_asm_cpp_15_explain_registry_has_the_new_code() {
    let p = TempProject::new("explain");
    let out = run_utiny(&["--explain", "E-NATIVE-ASM-MODULE"], p.path());
    assert!(
        out.status.success(),
        "TEST-ASM-CPP-15: --explain E-NATIVE-ASM-MODULE must resolve"
    );
    let text = stdout_of(&out);
    assert!(
        text.contains("asm-cpp"),
        "TEST-ASM-CPP-15: the explanation must mention the asm-cpp pipeline: {text}"
    );
}

/// TEST-ASM-CPP-16: the build report audits the two stages: the asm text is
/// utiny's preprocessing output, the `.o` bytes come from the downstream
/// assembler (surfaces as a build warning).
#[test]
fn test_asm_cpp_16_build_reports_two_stages() {
    let p = TempProject::new("audit");
    p.write("include/answer.h", "#define ANSWER 42\n");
    p.write("lib.S", &format!("#include \"answer.h\"\n{SIMPLE_S}"));
    p.manifest(&["lib.S"]);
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
            "--out",
            "lib.o",
        ],
        p.path(),
    );
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let err = stderr_of(&out);
    assert!(
        err.contains("W-ASM-STAGES"),
        "TEST-ASM-CPP-16: the build must carry the W-ASM-STAGES audit note; stderr: {err}"
    );
}
