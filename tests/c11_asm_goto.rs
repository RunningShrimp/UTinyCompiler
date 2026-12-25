//! AG-2 card: `asm goto` frontend parsing, IR representation and flow
//! semantics (c11-native profile). The 14 source shapes mirror the r8 probe
//! corpus `/home/admi/utiny-work/orch-probe/snip/ag_01..14.c` (all accepted by
//! clang 21). Contract under test:
//!
//! - `check` accepts every shape (no error-level diagnostics);
//! - each labeled asm block ends in an `asm_goto` terminator whose `labels`
//!   carry the source label table next to the bound `targets` (asserted on
//!   the serialized artifact — the same bytes the incremental/parallel gates
//!   hash);
//! - undefined labels in the label table are a structured compile-time error;
//! - artifacts stay byte-stable: parallel jobs=4 equals `--full --jobs 1`,
//!   and plain asm keeps the pre-goto IR text;
//! - the VM refuses execution (`E-VM-ASM`) and the native LIR channel refuses
//!   lowering (`E-C11-ASM-GOTO`) with structured diagnostics, never panics.
//!
//! Strict TDD: on the pre-card baseline every acceptance assertion here
//! fails at runtime because r8 rejected `asm goto` outright at parse
//! (`E-C11-ASM-GOTO` before any IR exists).

use std::fs;
use std::path::PathBuf;

use serde_json::Value;
use utiny_compiler::driver::lower_to_lir;
use utiny_compiler::ir::v2::analysis::ControlFlowGraph;
use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::ir::v2::{FunctionIrV2, ProgramIrV2, TerminatorV2, verify_ir_v2};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-asm-goto-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    fn manifest_path(&self) -> PathBuf {
        self.0.join("project.json")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn project(p: &TempProject, src: &str) -> ProjectInput {
    // The vm64 target requires an exported `main` entry symbol. The probe
    // corpus shapes are free-standing `f`/`g` functions, so give sources that
    // lack one a minimal wrapper (ag_04 already spells its own `main`).
    let full = if src.contains("int main(") {
        src.to_owned()
    } else {
        format!("{src}\nint main(void) {{ return 0; }}\n")
    };
    p.write("main.c", &full);
    p.write(
        "project.json",
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}",
    );
    ProjectInput::from_manifest_file(p.manifest_path()).expect("load manifest")
}

fn build(p: &TempProject, src: &str) -> Result<BuildOutcome, String> {
    let input = project(p, src);
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn v2(outcome: &BuildOutcome) -> &utiny_compiler::ir::v2::VerifiedIrV2 {
    match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    }
}

fn ir_json(outcome: &BuildOutcome) -> Value {
    // Non-entry functions can live in the lazy side table of the built
    // program; materialize first so every function body is inspectable.
    let materialized = utiny_compiler::ir::v2::materialize_lazy_functions(v2(outcome).clone())
        .expect("materialize lazy functions");
    serde_json::to_value(materialized.program()).expect("serialize IR v2 program")
}

fn fn_json<'a>(program: &'a Value, name: &str) -> &'a Value {
    let names: Vec<String> = program["functions"]
        .as_array()
        .expect("functions array")
        .iter()
        .map(|f| f["name"].as_str().expect("fn name").to_owned())
        .collect();
    program["functions"]
        .as_array()
        .expect("functions array")
        .iter()
        // The module linker prefixes module-internal symbols (`f` -> `__m0_f`)
        // when nothing references them across modules; match the suffix.
        .find(|f| {
            f["name"] == *name
                || f["name"]
                    .as_str()
                    .map(|n| n.ends_with(&format!("_{name}")))
                    .unwrap_or(false)
        })
        .unwrap_or_else(|| panic!("function {name} not in IR (have: {names:?})"))
}

/// (source labels, block terminator) of the first asm site of `name`, read
/// from the serialized IR artifact bytes. The labels live on the `AsmGoto`
/// terminator next to their bound targets.
fn asm_site(outcome: &BuildOutcome, name: &str) -> (Vec<String>, Value) {
    let program = ir_json(outcome);
    let func = fn_json(&program, name);
    for block in func["blocks"].as_array().expect("blocks array") {
        for inst in block["instructions"]
            .as_array()
            .expect("instructions array")
        {
            if inst["kind"] == "asm_at" {
                let term = block["terminator"].clone();
                let labels = term["labels"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|v| v.as_str().expect("label string").to_owned())
                            .collect()
                    })
                    .unwrap_or_else(|| panic!("asm_goto terminator carries labels: {term}"));
                return (labels, term);
            }
        }
    }
    panic!("function {name} carries no AsmAt instruction");
}

/// The r8 probe corpus: 14 `asm goto` shapes, all clang-21-accepted.
const SHAPES: [(&str, &str); 14] = [
    (
        "ag_01_single_label",
        "int f(void) {\n\tasm goto(\"jmp %l[l_done];\" : : : : l_done);\n\treturn 0;\nl_done:\n\treturn 1;\n}\n",
    ),
    (
        "ag_02_jump_label",
        "int f(int key, int branch) {\n\tasm goto(\"1:\\n\\t.long %l[l_yes] - .\\n\\t.quad %c0 + %c1 - .\\n\\t\" : : \"i\"(key), \"i\"(branch) : : l_yes);\n\treturn 0;\nl_yes:\n\treturn 1;\n}\n",
    ),
    (
        "ag_03_clobbers",
        "int f(void) {\n\tasm goto(\"nop\\n\\tnop\" : : : \"memory\", \"cc\" : l_out);\n\treturn 0;\nl_out:\n\treturn 1;\n}\n",
    ),
    (
        "ag_04_volatile_goto",
        "int main(void) {\n\tasm volatile goto(\"jmp %l[l1];\" : : : : l1);\n\treturn 0;\nl1:\n\treturn 1;\n}\n",
    ),
    (
        "ag_05_tied_output",
        "int f(int x) {\n\tint out = x;\n\tasm volatile goto(\"addl %1, %0\\n\\tjmp %l[l1];\" : \"+r\"(out) : \"r\"(x) : \"cc\" : l1);\n\treturn out;\nl1:\n\treturn out + 1;\n}\n",
    ),
    (
        "ag_06_two_labels",
        "int f(int x) {\n\tasm goto(\"jmp %l[a];\\n\\tjmp %l[b];\" : : \"r\"(x) : : a, b);\n\treturn 0;\na:\n\treturn 1;\nb:\n\treturn 2;\n}\n",
    ),
    (
        "ag_07_named_refs",
        "int f(int x) {\n\tasm goto(\"testl %0, %0\\n\\tjz %l[l_zero]\\n\\tjmp %l[l_nz];\" : : \"r\"(x) : : l_zero, l_nz);\n\treturn 0;\nl_zero:\n\treturn 1;\nl_nz:\n\treturn 2;\n}\n",
    ),
    (
        "ag_08_numeric_ref",
        "int f(void) {\n\tasm goto(\"jmp %l0;\" : : : : lab0);\n\treturn 0;\nlab0:\n\treturn 1;\n}\n",
    ),
    (
        "ag_09_backward",
        "int f(int x) {\n\tint n = 0;\nback:\n\tif (x) {\n\t\tasm goto(\"jmp %l[back];\" : : : : back);\n\t}\n\tn = 1;\n\treturn n;\n}\n",
    ),
    (
        "ag_10_infinite_loop",
        "int f(int x) {\n\tfor (;;) {\n\t\tasm goto(\"jmp %l[l_out];\" : : : : l_out);\n\t}\n\treturn -1;\nl_out:\n\treturn 0;\n}\n",
    ),
    (
        "ag_11_two_functions",
        "int g(void) {\n\tasm goto(\"jmp %l[z];\" : : : : z);\n\treturn 0;\nz:\n\treturn 1;\n}\nint f(void) {\n\tasm goto(\"jmp %l[y];\" : : : : y);\n\treturn 2;\ny:\n\treturn 3;\n}\n",
    ),
    (
        "ag_12_typeof_prefix",
        "int f(int x) {\n\t__typeof__(x) t = x;\n\tasm goto(\"jmp %l[l1];\" : : : : l1);\n\treturn (int)t;\nl1:\n\treturn 2;\n}\n",
    ),
    (
        "ag_13_static_branch",
        "int f(int key, int branch) {\n\tasm volatile goto(\"1:\\n\\t.byte 0xe9\\n\\t.long %l[l_yes] - 2f\\n\\t.long %c0 - 1b\\n\\t.byte %c1\\n\\t.pushsection __jump_table, \\\"aw\\\"\\n\\t.balign 8\\n\\t.long 1b - ., %l[l_yes] - .\\n\\t.quad %c0 + %c1 - .\\n\\t.popsection\\n\\t2:\\n\\t\" : : \"i\"(key), \"i\"(branch) : : l_yes);\n\treturn 0;\nl_yes:\n\treturn 1;\n}\n",
    ),
    (
        "ag_14_extable",
        "unsigned long f(unsigned long val, unsigned long addr) {\n\tasm volatile goto(\"1:\\n\\t.pushsection __ex_table, \\\"a\\\"\\n\\t.balign 4\\n\\t.long (1b) - .\\n\\t.long (%l[bad]) - .\\n\\t.popsection\\n\\t\" : : [val] \"r\"(val), [addr] \"r\"(addr) : \"memory\" : bad);\n\treturn val;\nbad:\n\treturn 0;\n}\n",
    ),
];

/// Every probe shape parses, checks and builds clean (no error diagnostics).
#[test]
fn asm_goto_14_shapes_are_accepted() {
    for (name, src) in SHAPES {
        let p = TempProject::new(name);
        let outcome = build(&p, src).unwrap_or_else(|e| panic!("{name} must build: {e}"));
        let input = project(&p, src);
        let check = Session::new().check(&input);
        assert_eq!(
            check.error_count,
            0,
            "{name} must check clean, got {:?}",
            check
                .diagnostics
                .iter()
                .map(|d| d.code.clone())
                .collect::<Vec<_>>()
        );
        let fn_name = match name {
            "ag_04_volatile_goto" => "main",
            "ag_11_two_functions" => "g",
            _ => "f",
        };
        let (_, term) = asm_site(&outcome, fn_name);
        assert_eq!(
            term["kind"], "asm_goto",
            "{name}: labeled asm must end its block in an asm_goto terminator, got {term}"
        );
    }
}

/// The IR carries the source label table next to the terminator targets: one
/// target per label, labels verbatim, targets valid block numbers.
#[test]
fn asm_goto_ir_carries_labels_and_targets() {
    let p = TempProject::new("ir");
    let outcome = build(&p, SHAPES[0].1).expect("ag_01 must build");
    let (labels, term) = asm_site(&outcome, "f");
    assert_eq!(
        labels,
        vec!["l_done".to_owned()],
        "labels must match source"
    );
    assert_eq!(term["kind"], "asm_goto", "terminator: {term}");
    assert_eq!(
        term["targets"].as_array().expect("targets array").len(),
        1,
        "one target per label"
    );

    let p = TempProject::new("ir2");
    let outcome = build(&p, SHAPES[5].1).expect("ag_06 must build");
    let (labels, term) = asm_site(&outcome, "f");
    assert_eq!(labels, vec!["a".to_owned(), "b".to_owned()]);
    assert_eq!(term["kind"], "asm_goto", "terminator: {term}");
    let targets = term["targets"].as_array().expect("targets array");
    assert_eq!(targets.len(), 2, "one target per label");
    let program = ir_json(&outcome);
    let block_count = fn_json(&program, "f")["blocks"]
        .as_array()
        .expect("blocks array")
        .len();
    assert!(
        targets.iter().all(|t| t
            .as_u64()
            .map(|n| (n as usize) < block_count)
            .unwrap_or(false)),
        "targets must be valid block numbers: {targets:?}"
    );
}

/// Qualifiers and `goto` combine in any order (clang 21 accepts all three).
#[test]
fn asm_goto_qualifier_orders_are_accepted() {
    for (tag, qual) in [
        ("q1", "asm goto volatile"),
        ("q2", "asm inline goto"),
        ("q3", "asm volatile inline goto"),
    ] {
        let src = format!(
            "int f(void) {{\n\t{qual}(\"jmp %l[l1];\" : : : : l1);\n\treturn 0;\nl1:\n\treturn 1;\n}}\n"
        );
        let p = TempProject::new(tag);
        build(&p, &src).unwrap_or_else(|e| panic!("{qual} must build: {e}"));
    }
}

/// An undefined label in the label table is a structured compile-time error
/// with a span pointing at the offending identifier.
#[test]
fn asm_goto_undefined_label_is_structured_error() {
    let src = "int f(void) {\n\tasm goto(\"jmp %l[ghost];\" : : : : ghost);\n\treturn 0;\n}\n";
    let p = TempProject::new("undef");
    let input = project(&p, src);
    let check = Session::new().check(&input);
    assert!(check.error_count > 0, "undefined asm goto label must error");
    let hit = check
        .diagnostics
        .iter()
        .find(|d| d.code == "E-C11-ASM-GOTO-LABEL")
        .expect("E-C11-ASM-GOTO-LABEL must be reported");
    let span = hit.primary.as_ref().expect("primary span on the error");
    // The reference site is the identifier in the label table (the template
    // text `%l[ghost]` stays verbatim and is never interpreted).
    let offset = src.rfind("ghost").expect("label in source");
    assert_eq!(span.start, offset, "error must point at the label name");
}

/// The 4th asm section is a comma-separated identifier list.
#[test]
fn asm_goto_label_table_rejects_non_identifiers() {
    let src = "int f(void) {\n\tasm goto(\"jmp %l0;\" : : : : 1);\n\treturn 0;\n}\n";
    let p = TempProject::new("nonident");
    let input = project(&p, src);
    let check = Session::new().check(&input);
    assert!(
        check.diagnostics.iter().any(|d| d.code == "E-C11-SYNTAX"),
        "non-identifier label must be a syntax error, got {:?}",
        check
            .diagnostics
            .iter()
            .map(|d| d.code.clone())
            .collect::<Vec<_>>()
    );
}

/// Parallel jobs=4 and forced-full jobs=1 artifacts are byte-identical.
#[test]
fn asm_goto_parallel_parity_bytes() {
    let (_, src) = SHAPES[5];
    let p = TempProject::new("parity");
    let input = project(&p, src);
    fs::write(
        p.manifest_path(),
        serde_json::to_vec(&input.manifest).expect("manifest"),
    )
    .expect("write manifest");
    let out4 = p.0.join("j4.utir");
    let out1 = p.0.join("full1.utir");
    let par = Session::new().with_jobs(4);
    let full = Session::new()
        .with_jobs(1)
        .with_cache_mode(utiny_compiler::CacheMode::Full);
    par.build_manifest_report(&p.manifest_path(), &out4)
        .expect("jobs=4 build");
    full.build_manifest_report(&p.manifest_path(), &out1)
        .expect("full jobs=1 build");
    assert_eq!(
        fs::read(&out4).expect("j4 artifact"),
        fs::read(&out1).expect("full artifact"),
        ".utir bytes must not depend on --jobs"
    );
}

/// Plain asm (no `AsmGoto` terminator) keeps the pre-goto IR text: labeled
/// asm must not add anything to the plain `AsmAt` instruction in the
/// serialized IR, so existing artifacts stay stable.
#[test]
fn plain_asm_ir_text_stays_byte_compatible() {
    let src = "int main(void) {\n\tasm(\"nop\\n\");\n\tunsigned long v = 3;\n\tasm volatile(\"popcnt %0, %0\" : \"+r\"(v) : \"r\"(v) : \"memory\");\n\treturn 7;\n}\n";
    let p = TempProject::new("bytes");
    let outcome = build(&p, src).expect("plain asm must build");
    let text = serde_json::to_string(v2(&outcome).program()).expect("serialize IR");
    assert!(text.contains("asm_at"), "sanity: asm present in IR");
    assert!(
        !text.contains("asm_goto"),
        "plain asm programs must not carry any asm_goto construct in their IR text"
    );
}

/// The VM still refuses to execute a labeled asm block (E-VM-ASM), cleanly.
#[test]
fn asm_goto_vm_channel_refuses_cleanly() {
    let p = TempProject::new("vm");
    let outcome = build(&p, SHAPES[3].1).expect("ag_04 must build");
    let err = match execute_v2_with_output(v2(&outcome), RunLimitsV2::default()) {
        Ok(_) => panic!("the VM must refuse asm goto"),
        Err(err) => err,
    };
    assert_eq!(err.code, "E-VM-ASM");
}

/// Since c5b the native LIR channel lowers `asm goto`; a source label shaped
/// like the emitted `utiny_bb<N>` block label is still refused with the
/// structured E-C11-ASM-GOTO diagnostic instead of panicking.
#[test]
fn asm_goto_native_channel_lowers_and_refuses_generated_label_shape() {
    let p = TempProject::new("lir");
    let outcome = build(&p, SHAPES[0].1).expect("ag_01 must build");
    lower_to_lir(v2(&outcome)).expect("c5b lowers asm goto to LIR");
    let bad = "int f(void) {\n\tasm goto(\"jmp %l[utiny_bb5]\" : : : : utiny_bb5);\n\treturn 0;\nutiny_bb5:\n\treturn 1;\n}\n";
    let p_bad = TempProject::new("lir-bad");
    let outcome = build(&p_bad, bad).expect("utiny_bb5 shape must build IR");
    let err = lower_to_lir(v2(&outcome)).expect_err("utiny_bb5 label must refuse to lower");
    assert!(
        err.diagnostics.iter().any(|d| d.code == "E-C11-ASM-GOTO"),
        "expected E-C11-ASM-GOTO from the native lowering, got {:?}",
        err.diagnostics
            .iter()
            .map(|d| d.code.clone())
            .collect::<Vec<_>>()
    );
}

/// Lesson (a): an earlier error in the same TU (undefined label in `g`) must
/// not panic nor add false errors when `f` lowers its own asm goto with no
/// reachable block (recovery mode).
#[test]
fn asm_goto_after_prior_error_no_panic_no_extra_diags() {
    let src = "int g(void) {\n\tasm goto(\"jmp %l[ghost];\" : : : : ghost);\n\treturn 0;\n}\nint f(void) {\n\tasm goto(\"jmp %l[y];\" : : : : y);\n\treturn 2;\ny:\n\treturn 3;\n}\n";
    let p = TempProject::new("prior-error");
    let input = project(&p, src);
    let check = Session::new().check(&input);
    let codes: Vec<_> = check.diagnostics.iter().map(|d| d.code.clone()).collect();
    assert!(
        codes.contains(&"E-C11-ASM-GOTO-LABEL".to_owned()),
        "the undefined label must be reported, got {codes:?}"
    );
    assert_eq!(
        check.error_count, 1,
        "the second asm goto must not add errors, got {codes:?}"
    );
}

/// Lesson (b), ag_10 shape: `for (;;) asm goto(...)` must not panic and the
/// code after the loop stays a warning-level unreachable, never a false error.
#[test]
fn asm_goto_infinite_loop_no_false_unreachable_error() {
    let p = TempProject::new("loop");
    let input = project(&p, SHAPES[9].1);
    let check = Session::new().check(&input);
    assert_eq!(
        check.error_count,
        0,
        "ag_10 must not produce errors, got {:?}",
        check
            .diagnostics
            .iter()
            .map(|d| d.code.clone())
            .collect::<Vec<_>>()
    );
}

/// The fall-through path of asm goto stays reachable: no unreachable warning
/// is invented for the statements that follow it.
#[test]
fn asm_goto_fallthrough_stays_reachable() {
    let src = "int f(int x) {\n\tasm goto(\"jmp %l[l1];\" : : \"r\"(x) : : l1);\n\treturn 0;\nl1:\n\treturn 1;\n}\n";
    let p = TempProject::new("fall");
    let input = project(&p, src);
    let check = Session::new().check(&input);
    let codes: Vec<_> = check.diagnostics.iter().map(|d| d.code.clone()).collect();
    assert!(
        !codes.contains(&"W-UNREACHABLE-CODE".to_owned()),
        "asm goto may fall through: no unreachable code after it, got {codes:?}"
    );
    assert_eq!(check.error_count, 0, "must stay error-free, got {codes:?}");
}

/// Lesson (b), ag_09 shape: backward jump target — no panic, no false
/// unreachable, no assumed values (checked clean plus builds).
#[test]
fn asm_goto_backward_label_no_misreport() {
    let p = TempProject::new("backward");
    let input = project(&p, SHAPES[8].1);
    let check = Session::new().check(&input);
    let codes: Vec<_> = check.diagnostics.iter().map(|d| d.code.clone()).collect();
    assert!(
        !codes.contains(&"W-UNREACHABLE-CODE".to_owned()),
        "ag_09 must not invent unreachable code, got {codes:?}"
    );
    assert_eq!(check.error_count, 0, "ag_09 must not error, got {codes:?}");
}

/// AG-2 commit 2: the asm goto jump edge makes the target label merge the
/// pre-jump init state, so a variable assigned only on the fall-through path
/// reads as "may be uninitialized" after the label.
#[test]
fn asm_goto_jump_edge_makes_label_maybe_uninit() {
    let src = "int main(void) {\n\tint x;\n\tasm goto(\"jmp %l[l1];\" : : : : l1);\n\tx = 1;\nl1:\n\treturn x;\n}\n";
    let p = TempProject::new("edge-uninit");
    let input = project(&p, src);
    let check = Session::new().check(&input);
    let codes: Vec<_> = check.diagnostics.iter().map(|d| d.code.clone()).collect();
    assert!(
        codes.contains(&"E-CHECK-UNINIT-READ".to_owned()),
        "reading x after the label must report a possible uninitialized read via the asm goto edge, got {codes:?}"
    );
}

/// The merge keeps definite initialization definite: when the variable is
/// initialized before the asm goto, the label read must not be reported.
#[test]
fn asm_goto_no_false_uninit_when_initialized() {
    let src = "int main(void) {\n\tint x = 0;\n\tasm goto(\"jmp %l[l1];\" : : : : l1);\n\tx = 2;\nl1:\n\treturn x;\n}\n";
    let p = TempProject::new("edge-init");
    let input = project(&p, src);
    let check = Session::new().check(&input);
    let codes: Vec<_> = check.diagnostics.iter().map(|d| d.code.clone()).collect();
    assert!(
        !codes.contains(&"E-CHECK-UNINIT-READ".to_owned()),
        "initialized variable must not be flagged after the label, got {codes:?}"
    );
    assert_eq!(check.error_count, 0, "must stay error-free, got {codes:?}");
}

/// Materializes lazy functions and finds `name` in the verified IR (module
/// linker may prefix module-internal symbols, so match the suffix too).
fn materialized_program(outcome: &BuildOutcome) -> utiny_compiler::ir::v2::VerifiedIrV2 {
    utiny_compiler::ir::v2::materialize_lazy_functions(v2(outcome).clone())
        .expect("materialize lazy functions")
}

fn find_fn_ir<'a>(program: &'a ProgramIrV2, name: &str) -> &'a FunctionIrV2 {
    let suffix = format!("_{name}");
    program
        .functions
        .iter()
        .find(|f| f.name == name || f.name.ends_with(&suffix))
        .unwrap_or_else(|| panic!("function {name} not in IR"))
}

fn asm_goto_block(func: &FunctionIrV2) -> usize {
    func.blocks
        .iter()
        .position(|b| matches!(b.terminator, TerminatorV2::AsmGoto { .. }))
        .expect("function must carry an asm_goto block")
}

fn term_json(func: &FunctionIrV2, block: usize) -> Value {
    serde_json::to_value(&func.blocks[block].terminator).expect("serialize terminator")
}

fn target_ids(term: &Value) -> Vec<usize> {
    term["targets"]
        .as_array()
        .expect("targets array")
        .iter()
        .map(|t| t.as_u64().expect("numeric target") as usize)
        .collect()
}

/// C5A-01: the fallthrough block is an explicit IR edge, not the physical
/// next block. The shape pre-creates the forward-goto label block between the
/// asm block and its fallthrough, so physical adjacency disagrees with the
/// real edge; the CFG must see the edge and report the block reachable.
#[test]
fn c5a_01_fallthrough_is_ir_edge_not_physical_next_block() {
    let src = "int f(int c, int x) {\n\tif (c) goto after;\n\tasm volatile goto(\"jmp %l[l_done];\" : : : : l_done);\n\tx = x + 1;\nafter:\n\treturn x;\nl_done:\n\treturn 99;\n}\n";
    let p = TempProject::new("c5a-nested");
    let outcome = build(&p, src).expect("nested shape must build");
    let materialized = materialized_program(&outcome);
    let func = find_fn_ir(materialized.program(), "f");
    let asm_idx = asm_goto_block(func);
    let term = term_json(func, asm_idx);
    let fallthrough = term["fallthrough"].as_u64().unwrap_or_else(|| {
        panic!("AsmGoto terminator must serialize a numeric `fallthrough`: {term}")
    }) as usize;
    let targets = target_ids(&term);
    assert_eq!(targets.len(), 1, "one label -> one target: {term}");
    assert!(
        fallthrough < func.blocks.len(),
        "fallthrough must be a valid block id: {term}"
    );
    assert_ne!(
        fallthrough,
        asm_idx + 1,
        "the shape must place the post-asm statements away from the physical next block"
    );
    assert_ne!(fallthrough, targets[0], "fallthrough is not a label target");
    let ft = &func.blocks[fallthrough];
    assert!(
        !ft.instructions.is_empty(),
        "fallthrough block must hold the post-asm statement, got {:?}",
        ft.instructions
    );
    assert!(
        matches!(
            &ft.terminator,
            TerminatorV2::Jump { target } if *target == asm_idx + 1
        ),
        "the fallthrough block must jump into the forward-goto label block, got {:?}",
        ft.terminator
    );
    let cfg = ControlFlowGraph::build(func);
    assert!(
        cfg.reachable[fallthrough],
        "CFG must report the fallthrough block reachable"
    );
    let mut expected = targets.clone();
    expected.push(fallthrough);
    assert_eq!(
        cfg.successors[asm_idx], expected,
        "successors = label targets followed by fallthrough"
    );
    assert!(
        cfg.predecessors[fallthrough].contains(&asm_idx),
        "fallthrough edge must appear in predecessors"
    );
}

/// C5A-02: forward, backward, two-label, goto-shared and last-statement
/// shapes all carry `fallthrough`; CFG successor count = labels + 1 and the
/// fallthrough block is reachable. The last-statement asm goto falls through
/// into an empty block that returns to the caller.
#[test]
fn c5a_02_asm_goto_shapes_carry_fallthrough_and_cfg_edges() {
    let shapes: [(&str, &str, usize); 5] = [
        (
            "c5a-forward",
            "int f(int x) {\n\tasm goto(\"jmp %l[l1];\" : : \"r\"(x) : : l1);\n\treturn 1;\nl1:\n\treturn 2;\n}\n",
            1,
        ),
        (
            "c5a-backward",
            "int f(int x) {\n\tint n = 0;\nback:\n\tn = n + 1;\n\tif (n < 2) {\n\t\tasm goto(\"jmp %l[back];\" : : \"r\"(x) : : back);\n\t}\n\treturn n;\n}\n",
            1,
        ),
        ("c5a-two-labels", SHAPES[5].1, 2),
        (
            "c5a-plain-goto",
            "int f(int c, int x) {\n\tif (c) goto l;\n\tasm goto(\"jmp %l[l];\" : : : : l);\n\treturn 1;\nl:\n\treturn 2;\n}\n",
            1,
        ),
        (
            "c5a-last-stmt",
            "void f(int x) {\nl1:\n\tasm goto(\"jmp %l[l1];\" : : \"r\"(x) : : l1);\n}\n",
            1,
        ),
    ];
    for (tag, src, label_count) in shapes {
        let p = TempProject::new(tag);
        let outcome = build(&p, src).unwrap_or_else(|e| panic!("{tag} must build: {e}"));
        let materialized = materialized_program(&outcome);
        let func = find_fn_ir(materialized.program(), "f");
        let asm_idx = asm_goto_block(func);
        let term = term_json(func, asm_idx);
        let fallthrough = term["fallthrough"]
            .as_u64()
            .unwrap_or_else(|| panic!("{tag}: AsmGoto must serialize `fallthrough`: {term}"))
            as usize;
        assert!(
            fallthrough < func.blocks.len(),
            "{tag}: fallthrough out of range: {term}"
        );
        let targets = target_ids(&term);
        assert_eq!(
            targets.len(),
            label_count,
            "{tag}: one target per label: {term}"
        );
        let cfg = ControlFlowGraph::build(func);
        let mut expected = targets.clone();
        expected.push(fallthrough);
        assert_eq!(
            cfg.successors[asm_idx], expected,
            "{tag}: successors must be targets followed by fallthrough"
        );
        assert!(
            cfg.reachable[fallthrough],
            "{tag}: CFG must report the fallthrough block reachable"
        );
        if tag == "c5a-last-stmt" {
            let ft = &func.blocks[fallthrough];
            assert!(
                ft.instructions.is_empty(),
                "{tag}: fallthrough block after the last statement must be empty, got {:?}",
                ft.instructions
            );
            assert!(
                matches!(&ft.terminator, TerminatorV2::Return { count: 0 }),
                "{tag}: empty fallthrough block must return to the exit, got {:?}",
                ft.terminator
            );
        }
    }
}

/// C5A-03: `fallthrough` has no serde default. An artifact whose asm_goto
/// terminator lacks it must fail deserialization; an out-of-range id must
/// fail verification.
#[test]
fn c5a_03_missing_or_out_of_range_fallthrough_is_rejected() {
    let p = TempProject::new("c5a-serde");
    let outcome = build(&p, SHAPES[0].1).expect("ag_01 builds");
    let mut program_value = ir_json(&outcome);
    let func = program_value["functions"]
        .as_array_mut()
        .expect("functions array")
        .iter_mut()
        .find(|f| {
            f["name"]
                .as_str()
                .map(|n| n == "f" || n.ends_with("_f"))
                .unwrap_or(false)
        })
        .expect("function f");
    let block_count = func["blocks"].as_array().expect("blocks").len();
    let term = func["blocks"]
        .as_array_mut()
        .expect("blocks array")
        .iter_mut()
        .find(|b| b["terminator"]["kind"] == "asm_goto")
        .expect("asm_goto block")["terminator"]
        .as_object_mut()
        .expect("terminator object");
    let fallthrough = term
        .get("fallthrough")
        .cloned()
        .unwrap_or_else(|| panic!("AsmGoto terminator must serialize `fallthrough`: {term:?}"));
    assert!(
        fallthrough.as_u64().is_some(),
        "fallthrough must be a numeric block id: {fallthrough}"
    );

    let mut missing = program_value.clone();
    let term = missing["functions"]
        .as_array_mut()
        .expect("functions array")
        .iter_mut()
        .find(|f| {
            f["name"]
                .as_str()
                .map(|n| n == "f" || n.ends_with("_f"))
                .unwrap_or(false)
        })
        .expect("function f")["blocks"]
        .as_array_mut()
        .expect("blocks array")
        .iter_mut()
        .find(|b| b["terminator"]["kind"] == "asm_goto")
        .expect("asm_goto block")["terminator"]
        .as_object_mut()
        .expect("terminator object");
    term.remove("fallthrough");
    let err = serde_json::from_value::<ProgramIrV2>(missing)
        .expect_err("missing fallthrough must not deserialize (no serde default)");
    assert!(
        err.to_string().contains("fallthrough"),
        "deserialization error must name the missing field: {err}"
    );

    let mut bad = program_value.clone();
    let term = bad["functions"]
        .as_array_mut()
        .expect("functions array")
        .iter_mut()
        .find(|f| {
            f["name"]
                .as_str()
                .map(|n| n == "f" || n.ends_with("_f"))
                .unwrap_or(false)
        })
        .expect("function f")["blocks"]
        .as_array_mut()
        .expect("blocks array")
        .iter_mut()
        .find(|b| b["terminator"]["kind"] == "asm_goto")
        .expect("asm_goto block")["terminator"]
        .as_object_mut()
        .expect("terminator object");
    term.insert("fallthrough".to_owned(), Value::from(block_count as u64));
    let program: ProgramIrV2 =
        serde_json::from_value(bad).expect("out-of-range id still deserializes");
    let verify_err = verify_ir_v2(program, "c11-native/0.5")
        .expect_err("out-of-range fallthrough must fail verification");
    assert!(
        verify_err.code == "E-IR-JUMP" || verify_err.code == "E-IR-ASM-GOTO",
        "unexpected verification code: {} ({})",
        verify_err.code,
        verify_err.message
    );
    assert!(!program_value["functions"].is_null());
}

/// C5A-04: programs without asm goto keep their terminator serialization and
/// artifact bytes; `fallthrough` only appears on asm_goto terminators.
#[test]
fn c5a_04_plain_program_terminator_serialization_is_unchanged() {
    assert_eq!(
        serde_json::to_string(&TerminatorV2::Jump { target: 3 }).expect("jump"),
        r#"{"kind":"jump","target":3}"#
    );
    assert_eq!(
        serde_json::to_string(&TerminatorV2::Branch {
            if_true: 1,
            if_false: 2
        })
        .expect("branch"),
        r#"{"kind":"branch","if_true":1,"if_false":2}"#
    );
    assert_eq!(
        serde_json::to_string(&TerminatorV2::Return { count: 1 }).expect("return"),
        r#"{"kind":"return","count":1}"#
    );
    let src = "int main(void) {\n\tasm(\"nop\\n\");\n\treturn 7;\n}\n";
    let p = TempProject::new("c5a-bytes");
    let outcome = build(&p, src).expect("plain asm must build");
    let text = serde_json::to_string(v2(&outcome).program()).expect("serialize IR");
    assert!(text.contains("asm_at"), "sanity: asm present in IR");
    assert!(
        !text.contains("asm_goto") && !text.contains("fallthrough"),
        "plain asm programs must not carry asm_goto terminator fields"
    );
}

/// C5A-05: the IR shapes carrying `fallthrough` lower to LIR since c5b (the
/// c5a commit kept the refusal; the label-shape refusal is covered by
/// `asm_goto_native_channel_lowers_and_refuses_generated_label_shape`).
#[test]
fn c5a_05_native_channel_lowers_asm_goto_with_fallthrough() {
    for (tag, src) in [("c5a-refuse-1", SHAPES[0].1), ("c5a-refuse-2", SHAPES[5].1)] {
        let p = TempProject::new(tag);
        let outcome = build(&p, src).expect("shape must build");
        lower_to_lir(v2(&outcome))
            .unwrap_or_else(|e| panic!("{tag}: c5b must lower asm goto, got {e:?}"));
    }
}
