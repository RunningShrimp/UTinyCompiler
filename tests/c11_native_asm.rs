//! GNU extended inline assembly via `preproc` + `c_v2` -> SSA IR v3
//! (`Inst::InlineAsm` / `Term::CallBr`) + `utiny-backend-llvm`.

use std::fs;
use std::path::PathBuf;

#[path = "common/native_oracle.rs"]
mod native_oracle;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-asm-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"native\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn emitted_ssa_ll(outcome: &BuildOutcome) -> String {
    let CompiledProgram::V3 { module, .. } = &outcome.program else {
        panic!(
            "expected V3 SSA module, got {}",
            outcome.program.artifact_format()
        );
    };
    utiny_backend_llvm::emit_ssa_module(module, &utiny_backend_llvm::spi::EmitOpts::default())
        .expect("utiny-backend-llvm must emit inline asm")
        .llvm_ir
}

/// Basic asm (`asm("");`) lowers to LLVM inline asm on SSA IR v3.
#[test]
fn native_profile_accepts_basic_asm() {
    let p = TempProject::new("basic");
    let src = ["int main(void) {", "\tasm(\"\");", "\treturn 7;", "}"].join("\n");
    let outcome = build(&p, "c11-native/0.5", &src).expect("basic asm must build");
    let ll = emitted_ssa_ll(&outcome);
    assert!(
        ll.contains("asm ") || ll.contains("fence acq_rel"),
        "expected LLVM inline asm or fence barrier in:\n{ll}"
    );
}

/// Extended asm with volatile, one read-write output, one input and a
/// clobber list lowers to LLVM inline asm.
#[test]
fn native_profile_accepts_extended_asm() {
    let p = TempProject::new("ext");
    let src = [
        "int main(void) {",
        "\tunsigned long v = 3;",
        "\tasm volatile(\"popcnt %0, %0\" : \"+r\"(v) : \"r\"(v) : \"memory\");",
        "\treturn 7;",
        "}",
    ]
    .join("\n");
    let outcome = build(&p, "c11-native/0.5", &src).expect("extended asm must build");
    let ll = emitted_ssa_ll(&outcome);
    assert!(
        ll.contains("asm sideeffect") && ll.contains("popcnt"),
        "expected extended inline asm in:\n{ll}"
    );
}

/// `__asm__ __volatile__` spelling must work as well (kernel headers use it).
#[test]
fn native_profile_accepts_dunder_asm_spelling() {
    let p = TempProject::new("dunder");
    let src = [
        "static inline unsigned long hweight(unsigned long w) {",
        "\tunsigned long r = w;",
        "\t__asm__ __volatile__(\"popcnt %0, %1\" : \"=r\"(r) : \"0\"(w));",
        "\treturn r;",
        "}",
        "int main(void) { return 7; }",
    ]
    .join("\n");
    let outcome = build(&p, "c11-native/0.5", &src).expect("dunder asm must build");
    let _ = emitted_ssa_ll(&outcome);
}

/// An asm template string that starts with `#` is a string literal, not a
/// preprocessor directive.
#[test]
fn asm_template_hash_string_is_not_a_directive() {
    let p = TempProject::new("hash");
    let src = [
        "int main(void) {",
        "\tunsigned long r = 0, w = 3;",
        "\tasm(\"# ALT: replacement\\n\\tmov %0, %1\" : \"=r\"(r) : \"r\"(w));",
        "\treturn 7;",
        "}",
    ]
    .join("\n");
    let outcome = build(&p, "c11-native/0.5", &src).expect("hash-template asm must build");
    let ll = emitted_ssa_ll(&outcome);
    assert!(ll.contains("# ALT:"), "expected template text in:\n{ll}");
}

/// `asm goto` lowers via SSA `Term::CallBr` to LLVM `callbr`.
#[test]
fn asm_goto_lowers_via_callbr() {
    let p = TempProject::new("goto");
    let src = [
        "int main(void) {",
        "\tasm volatile goto(\"jmp %l0\" : : : : out);",
        "\treturn 7;",
        "out:",
        "\treturn 8;",
        "}",
    ]
    .join("\n");
    let outcome = build(&p, "c11-native/0.5", &src).expect("asm goto must lower via CallBr");
    let ll = emitted_ssa_ll(&outcome);
    assert!(ll.contains("callbr "), "expected LLVM callbr in:\n{ll}");
}

/// File-scope basic asm parses, lowers cleanly, and runs natively.
#[test]
fn file_scope_asm_statement_is_accepted() {
    let p = TempProject::new("tlasm");
    let src = [
        "#include <stdio.h>",
        "asm(\".text\\n\");",
        "__asm__(\".previous\\n\");",
        "int main(void) { printf(\"%d\\n\", 6); return 0; }",
    ]
    .join("\n");
    let outcome = build(&p, "c11-native/0.5", &src).unwrap_or_else(|e| panic!("must build: {e}"));
    let exec = native_oracle::run_compiled_program_native(&outcome.program, None, &[], true)
        .expect("native execution must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, "6\n");
}
