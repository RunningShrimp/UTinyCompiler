//! Kernel-macro-concatenated asm template and constraints (TEST-C11-ASM-MACRO,
//! gap G-L1-03 / FIX-K-03). After preprocessing, Linux 7.3.8
//! `arch/x86/include/asm/arch_hweight.h` feeds the parser: `asm_inline`
//! expands to `asm __inline` (the single-underscore `__inline` GNU spelling),
//! the template is a run of adjacent string literals expanded from
//! `ALTERNATIVE`, the output constraint `"=" REG_OUT (res)` becomes the two
//! adjacent literals `"=" "a"`, and `ASM_CALL_CONSTRAINT` becomes the whole
//! operand `"+r" (current_stack_pointer)`. C merges adjacent string literals
//! into one constant and GCC accepts the template wrapped in redundant
//! parentheses, so the parser must accept all three shapes and keep the
//! merged text in the IR. Strict TDD: these cases must FAIL before the
//! implementation.

mod common;

use std::fs;
use std::path::PathBuf;

use common::lir_testkit::lower_all;
use utiny_backend::registry::BackendRegistry;
use utiny_backend::spi::{CodegenOptions, EmitKind};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-asm-macro-{tag}-{}", std::process::id()));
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

fn build(p: &TempProject, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}";
    p.write("project.json", manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

/// The `c11-emit` C text for a built native-profile program.
fn emit_c_text(outcome: &BuildOutcome) -> String {
    let funcs = lower_all(outcome);
    BackendRegistry::builtin()
        .get("c11-emit")
        .expect("c11-emit is built in")
        .compile_lir(&funcs, EmitKind::C11, &CodegenOptions::default())
        .expect("c11-emit emits C text")
        .text
}

/// TEST-C11-ASM-MACRO-01: an output constraint built from two adjacent
/// string literals (`"=" REG_OUT (res)` after preprocessing) is one merged
/// constraint `"=a"`, not a syntax error at the second literal.
#[test]
fn constraint_from_adjacent_macro_literals_is_one_constraint() {
    let p = TempProject::new("constraint");
    let src = [
        "#define REG_OUT \"a\"",
        "static unsigned int hweight(unsigned int w) {",
        "\tunsigned int res = 0;",
        "\t__asm__(\"popcntl %[val], %[cnt\"",
        "\t\t: [cnt] \"=\" REG_OUT (res)",
        "\t\t: [val] \"D\" (w));",
        "\treturn res;",
        "}",
        "int main(void) { return hweight(7) == 3 ? 7 : 8; }",
    ]
    .join("\n");
    let outcome = build(&p, &src).unwrap_or_else(|e| {
        panic!("TEST-C11-ASM-MACRO-01: adjacent constraint literals must build: {e}")
    });
    let text = emit_c_text(&outcome);
    // r19-c1h: the template is one instruction (`popcntl`), so no `&` is
    // added; the adjacent constraint literals still merge into one `"=a"`.
    assert!(
        text.contains("\"=a\"(*"),
        "TEST-C11-ASM-MACRO-01: merged constraint must reach the C emitter:\n{text}"
    );
    assert!(
        !text.contains("\"=&a\""),
        "TEST-C11-ASM-MACRO-01: single instruction must not add early-clobber:\n{text}"
    );
    assert!(
        !text.contains("\"=\" "),
        "TEST-C11-ASM-MACRO-01: constraints must not stay split:\n{text}"
    );
}

/// TEST-C11-ASM-MACRO-02: a template of adjacent string literals wrapped in
/// redundant parentheses (`asm (("t1" "t2") ...)`, GCC accepts both) is one
/// merged template; without the parens it already concatenates.
#[test]
fn template_from_adjacent_literals_with_parens_is_one_template() {
    let p = TempProject::new("template");
    let src = [
        "int main(void) {",
        "\tunsigned long v = 3, r = 0;",
        "\t__asm__((\"popcnt %0, %0\" \" | add %1, %1\") : \"=r\"(r) : \"r\"(v));",
        "\t__asm__(\"mov %0, %0\" \" | xor %1, %1\" : \"=r\"(r) : \"r\"(v));",
        "\treturn 7;",
        "}",
    ]
    .join("\n");
    let outcome = build(&p, &src).unwrap_or_else(|e| {
        panic!("TEST-C11-ASM-MACRO-02: adjacent template literals must build: {e}")
    });
    let text = emit_c_text(&outcome);
    assert!(
        text.contains("popcnt %0, %0 | add %1, %1"),
        "TEST-C11-ASM-MACRO-02: parenthesized adjacent template must merge:\n{text}"
    );
    assert!(
        text.contains("mov %0, %0 | xor %1, %1"),
        "TEST-C11-ASM-MACRO-02: plain adjacent template must merge:\n{text}"
    );
}

/// The minimal `__arch_hweight32` replica: `asm_inline` expands to
/// `asm __inline`, `ALTERNATIVE` contributes a run of adjacent template
/// literals, `ASM_CALL_CONSTRAINT` is a whole `"+r" (...)` operand and both
/// operand constraints are macro-concatenated. Matches the Linux 7.3.8
/// preprocessed text (clang -E on kernel/bounds.c, 2026-12-16).
const KERNEL_SHAPE_SRC: &str = r##"#define REG_IN "D"
#define REG_OUT "a"
#define X86_FEATURE_POPCNT (4*32+23)
#define ALTERNATIVE(old, new, feat) "# ALT: " "771:\n\t" old "\n772:\n" "# ALT: replacement\n" "774:\n\t" new "\n775:\n"
#define ASM_CALL_CONSTRAINT "+r" (current_stack_pointer)
#define asm_inline asm __inline

unsigned long current_stack_pointer;

static unsigned int __arch_hweight32(unsigned int w)
{
	unsigned int res = 0;

	asm_inline (ALTERNATIVE("call __sw_hweight32",
				"popcntl %[val], %[cnt]", X86_FEATURE_POPCNT)
			 : [cnt] "=" REG_OUT (res), ASM_CALL_CONSTRAINT
			 : [val] REG_IN (w));

	return res;
}

int main(void) { return __arch_hweight32(7) == 3 ? 7 : 8; }
"##;

/// TEST-C11-ASM-MACRO-03: the kernel-shaped asm statement — `asm __inline`
/// qualifier spelling, multi-literal `ALTERNATIVE` template, macro-built
/// `"=" "a"` constraint and `"+r" (...)` operand — parses and builds.
#[test]
fn kernel_arch_hweight_shape_builds() {
    let p = TempProject::new("kernel-shape");
    build(&p, KERNEL_SHAPE_SRC)
        .unwrap_or_else(|e| panic!("TEST-C11-ASM-MACRO-03: kernel shape must build: {e}"));
}

/// The TEST-C11-ASM-MACRO-03 shape with the `+r` operand bound to a local:
/// LIR lowering still rejects mutable file-scope globals
/// (`E-LIR-UNSUPPORTED-INST`, a separate recorded gap), so the emission
/// check keeps every macro-concatenation feature but skips the global cell.
const EMIT_SHAPE_SRC: &str = r##"#define REG_IN "D"
#define REG_OUT "a"
#define X86_FEATURE_POPCNT (4*32+23)
#define ALTERNATIVE(old, new, feat) "# ALT: " "771:\n\t" old "\n772:\n" "# ALT: replacement\n" "774:\n\t" new "\n775:\n"
#define ASM_CALL_CONSTRAINT "+r" (current_stack_pointer)
#define asm_inline asm __inline

static unsigned int __arch_hweight32(unsigned int w)
{
	unsigned int res = 0;
	unsigned long current_stack_pointer = 0;

	asm_inline (ALTERNATIVE("call __sw_hweight32",
				"popcntl %[val], %[cnt]", X86_FEATURE_POPCNT)
			 : [cnt] "=" REG_OUT (res), ASM_CALL_CONSTRAINT
			 : [val] REG_IN (w));

	return res;
}

int main(void) { return __arch_hweight32(7) == 3 ? 7 : 8; }
"##;

/// TEST-C11-ASM-MACRO-04: the merged template and constraint reach the
/// `c11-emit` C text as single merged string constants (adjacent literals
/// merged per C rules, `%[name]` operand references preserved verbatim).
/// The `+r` operand binds to a local here because LIR lowering still rejects
/// mutable file-scope globals (`E-LIR-UNSUPPORTED-INST`, a separate recorded
/// gap); TEST-C11-ASM-MACRO-03 keeps the exact kernel shape with the global.
#[test]
fn kernel_shape_emits_merged_template_and_constraints() {
    let p = TempProject::new("kernel-emit");
    let outcome = build(&p, EMIT_SHAPE_SRC)
        .unwrap_or_else(|e| panic!("TEST-C11-ASM-MACRO-04: kernel shape must build: {e}"));
    let text = emit_c_text(&outcome);
    assert!(
        text.contains("call __sw_hweight32"),
        "TEST-C11-ASM-MACRO-04: ALTERNATIVE template must reach the emitter:\n{text}"
    );
    assert!(
        text.contains("popcntl %[val], %[cnt]"),
        "TEST-C11-ASM-MACRO-04: replacement operand reference must survive:\n{text}"
    );
    assert!(
        text.contains("\"=&a\"(*"),
        "TEST-C11-ASM-MACRO-04: merged output constraint must be emitted with the r19-c1e early-clobber prefix:\n{text}"
    );
    assert!(
        text.contains("\"+r\"(*"),
        "TEST-C11-ASM-MACRO-04: ASM_CALL_CONSTRAINT operand must be emitted:\n{text}"
    );
    assert!(
        text.contains("\"D\"(v"),
        "TEST-C11-ASM-MACRO-04: REG_IN input constraint must be emitted:\n{text}"
    );
    match &outcome.program {
        CompiledProgram::V2(_) => {}
        _ => panic!("TEST-C11-ASM-MACRO-04: expected a V2 program"),
    }
}

/// r16 card 24: input-only and clobber-only GNU extended asm need the empty
/// output section (`: :`), or clang reads the input constraints as outputs
/// and fails with "invalid output constraint 'a'" (boot outb/outl/outw).
#[test]
fn input_only_and_clobber_only_asm_keep_empty_output_colon() {
    let p = TempProject::new("input-only");
    let src = [
        "int main(void) {",
        "\tunsigned short port = 0x80;",
        "\t__asm__ __volatile__(\"outb %b0, %w1\" : : \"a\"(0), \"Nd\"(port));",
        "\t__asm__ __volatile__(\"\" : : : \"memory\");",
        "\treturn 0;",
        "}",
    ]
    .join("\n");
    let outcome = build(&p, &src).expect("input-only asm must build");
    let text = emit_c_text(&outcome);
    let outb = text
        .lines()
        .find(|l| l.contains("outb %b0"))
        .expect("outb asm line");
    assert!(
        outb.contains("\" :  : \"a\""),
        "input-only colon shape: {outb}"
    );
    let mem = text
        .lines()
        .find(|l| l.contains("\"\" :  :  : \"memory\""))
        .expect("clobber-only colon shape");
    assert!(mem.contains(":  :  : "), "clobber-only colon shape: {mem}");
}
