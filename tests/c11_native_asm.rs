//! GNU extended inline assembly for the `c11-native/0.5` profile (user ruling
//! 2026-12-14): the native profile accepts `asm`/`__asm__` statements so real
//! kernel headers (`asm_inline volatile (...)` in arch_hweight.h) can pass the
//! utiny frontend and mid end. The IR keeps every asm block as an opaque leaf,
//! the VM refuses to execute it (`E-VM-ASM`) and the `c11-emit` backend prints
//! it verbatim for the downstream native compiler. Anti-cheating boundary:
//! utiny still runs the whole frontend/mid-end on every TU; clang stays a
//! downstream consumer. Strict TDD: the native-profile cases must FAIL before
//! the implementation.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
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
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn vm_error(outcome: &BuildOutcome) -> String {
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    match execute_v2_with_output(verified, RunLimitsV2::default()) {
        Ok(_) => panic!("the VM must refuse to execute inline assembly"),
        Err(err) => err.code.to_string(),
    }
}

/// Basic asm (`asm("");`) parses and builds on the native profile; the VM
/// still refuses to execute the opaque block.
#[test]
fn native_profile_accepts_basic_asm() {
    let p = TempProject::new("basic");
    let src = ["int main(void) {", "\tasm(\"\");", "\treturn 7;", "}"].join("\n");
    let outcome = build(&p, "c11-native/0.5", &src).expect("basic asm must build");
    assert_eq!(vm_error(&outcome), "E-VM-ASM");
}

/// Extended asm with volatile, one read-write output, one input and a
/// clobber list parses on the native profile (arch_hweight.h shape).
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
    assert_eq!(vm_error(&outcome), "E-VM-ASM");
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
    build(&p, "c11-native/0.5", &src).expect("dunder asm must build");
}

/// An asm template string that starts with `#` is a string literal, not a
/// preprocessor directive: ALTINSTR_REPLACEMENT expands to
/// `"# ALT: replacement\n"`, and the tokenizer must classify the `#` inside
/// that string as text, not as a directive (regression for the 24k-TU L2
/// E-UNSUPPORTED-FEATURE wall).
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
    assert_eq!(vm_error(&outcome), "E-VM-ASM");
}

/// The existing c11/0.3 profile keeps rejecting asm: the acceptance is
/// profile-scoped, not global.
#[test]
fn c11_v3_profile_still_rejects_asm() {
    let p = TempProject::new("reject");
    let src = "int main(void) { asm(\"\"); return 7; }";
    let err = build(&p, "c11/0.3", src).expect_err("c11/0.3 must still reject asm");
    // `asm` stays a plain identifier outside the native profile, so the call
    // resolves against an undeclared function instead of a syntax error.
    assert!(err.contains("E-C11-DECLARATION"), "{}", err);
}

/// `asm goto` parses, builds and lowers since r19-c5b; a label shaped like
/// the generated `utiny_bb<N>` block label is still refused with a structured
/// diagnostic instead of silently colliding.
#[test]
fn asm_goto_lowers_and_refuses_generated_label_shape() {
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
    let outcome = build(&p, "c11-native/0.5", &src).expect("asm goto must parse and build");
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    utiny_compiler::driver::lower_to_lir(verified).expect("c5b lowers asm goto to LIR");
    let p_bad = TempProject::new("goto-bad");
    let bad = [
        "int f(void) {",
        "\tasm volatile goto(\"jmp %l[utiny_bb5]\" : : : : utiny_bb5);",
        "\treturn 7;",
        "utiny_bb5:",
        "\treturn 8;",
        "}",
        "int main(void) { return f(); }",
    ]
    .join("\n");
    let outcome = build(&p_bad, "c11-native/0.5", &bad).expect("utiny_bb5 shape must build");
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let err = utiny_compiler::driver::lower_to_lir(verified)
        .expect_err("utiny_bb5 label must refuse to lower");
    assert!(
        err.diagnostics.iter().any(|d| d.code == "E-C11-ASM-GOTO"),
        "{err:?}"
    );
}

/// File-scope basic asm (`asm(".text\n");` — kernel init.h
/// ____define_initcall and export.h emit these at top level) parses and
/// builds; the dropped block carries no executable content.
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
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, "6\n");
}
