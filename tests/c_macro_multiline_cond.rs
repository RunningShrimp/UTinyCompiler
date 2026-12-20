//! ISO C 6.10: preprocessing directives are processed before macro
//! expansion, so a function-like macro invocation may span multiple source
//! lines *and* conditional groups (`struct_group(headers,` + `#ifdef` ... in
//! include/linux/skbuff.h). The preprocessor joins the invocation across
//! lines while resolving the directives with a join-local condition stack,
//! appending only effectively-active content lines to the invocation.
//! Strict TDD: the conditional-join cases must FAIL before the fix.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-mlcond-{tag}-{}", std::process::id()));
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

fn build_c11(p: &TempProject, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn vm_stdout(outcome: &BuildOutcome) -> String {
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    String::from_utf8(exec.stdout).expect("stdout must be utf-8")
}

/// skbuff.h shape: the invocation of `struct_group` spans lines and contains
/// an #ifdef/#else/#endif group between its arguments.
#[test]
fn struct_group_invocation_spans_conditional_group() {
    let p = TempProject::new("ifdef");
    let src = [
        "#include <stdio.h>",
        "#define GROUP(TAG, MEMBERS...) struct TAG { MEMBERS }",
        "struct packet {",
        "\tGROUP(headers,",
        "#ifdef CONFIG_WIDE",
        "\t\tint wide_a;",
        "#else",
        "\t\tint narrow;",
        "#endif",
        "\t);",
        "};",
        "int main(void) {",
        "\tstruct packet p;",
        "\tp.narrow = 7;",
        "\tprintf(\"%d\\n\", p.narrow);",
        "\treturn 0;",
        "}",
    ]
    .join("\n");
    let outcome = build_c11(&p, &src).expect("build must succeed");
    assert_eq!(vm_stdout(&outcome), "7\n");
}

/// skbuff.h shape with an #if/#elif/#else chain: only the taken branch is
/// appended to the invocation.
#[test]
fn struct_group_invocation_spans_if_elif_chain() {
    let p = TempProject::new("elif");
    let src = [
        "#include <stdio.h>",
        "#define LEVEL 2",
        "#define PICK(MEMBERS...) struct chosen { MEMBERS }",
        "struct s {",
        "\tPICK(",
        "#if LEVEL == 1",
        "\t\tint one;",
        "#elif LEVEL == 2",
        "\t\tint two;",
        "#else",
        "\t\tint other;",
        "#endif",
        "\t);",
        "};",
        "int main(void) {",
        "\tstruct s v;",
        "\tv.two = 22;",
        "\tprintf(\"%d\\n\", v.two);",
        "\treturn 0;",
        "}",
    ]
    .join("\n");
    let outcome = build_c11(&p, &src).expect("build must succeed");
    assert_eq!(vm_stdout(&outcome), "22\n");
}

/// Kernel-realistic span: include/linux/skbuff.h `struct_group(headers,`
/// closes ~118 lines later (7.3.8), far beyond the historical 64-line join
/// guard. The join cursor must survive the whole span.
#[test]
fn struct_group_invocation_spans_over_hundred_lines() {
    let p = TempProject::new("wide");
    let mut src: Vec<String> = vec![
        "#include <stdio.h>".into(),
        "#define GROUP(TAG, MEMBERS...) struct TAG { MEMBERS }".into(),
        "struct wide {".into(),
        "\tGROUP(headers,".into(),
    ];
    for i in 0..48 {
        src.push(format!("\tint f{i}_a;"));
        src.push(format!("\tint f{i}_b;"));
        if i == 10 {
            src.push("#ifdef CONFIG_WIDE_TAIL".into());
            src.push("\tint tail_extra;".into());
            src.push("#endif".into());
        }
    }
    src.push("\t);".into());
    src.push("};".into());
    src.push("int main(void) {".into());
    src.push("\tstruct wide w;".into());
    src.push("\tw.f0_a = 5;".into());
    src.push("\tw.f47_b = 47;".into());
    src.push("\tprintf(\"%d\\n\", w.f0_a + w.f47_b);".into());
    src.push("\treturn 0;".into());
    src.push("}".into());
    let src = src.join("\n");
    let outcome = build_c11(&p, &src).expect("build must succeed");
    assert_eq!(vm_stdout(&outcome), "52\n");
}

/// Nested conditionals inside one invocation must resolve with the same
/// parent/child semantics as the main loop.
#[test]
fn struct_group_invocation_spans_nested_conditionals() {
    let p = TempProject::new("nested");
    let src = [
        "#include <stdio.h>",
        "#define GROUP(TAG, MEMBERS...) struct TAG { MEMBERS }",
        "#define OUTER_ON 1",
        "struct r {",
        "\tGROUP(inner,",
        "#ifdef OUTER_ON",
        "#ifdef INNER_OFF",
        "\t\tint dead;",
        "#else",
        "\t\tint alive;",
        "#endif",
        "#endif",
        "\t);",
        "};",
        "int main(void) {",
        "\tstruct r v;",
        "\tv.alive = 5;",
        "\tprintf(\"%d\\n\", v.alive);",
        "\treturn 0;",
        "}",
    ]
    .join("\n");
    let outcome = build_c11(&p, &src).expect("build must succeed");
    assert_eq!(vm_stdout(&outcome), "5\n");
}

/// Regression: a plain multi-line invocation without directives keeps
/// working through the same join path.
#[test]
fn plain_multiline_invocation_keeps_working() {
    let p = TempProject::new("plain");
    let src = [
        "#include <stdio.h>",
        "#define ADD3(A, B, C) ((A) + (B) + (C))",
        "int main(void) {",
        "\tint v = ADD3(",
        "\t\t1,",
        "\t\t2,",
        "\t\t3);",
        "\tprintf(\"%d\\n\", v);",
        "\treturn 0;",
        "}",
    ]
    .join("\n");
    let outcome = build_c11(&p, &src).expect("build must succeed");
    assert_eq!(vm_stdout(&outcome), "6\n");
}

/// r16 card 19: the newline between a function-like macro name and its `(`
/// is whitespace (kernel wait_event_interruptible_timeout breaks the line
/// before the argument list). The macro must still expand.
#[test]
fn invocation_open_paren_on_next_line() {
    let p = TempProject::new("split-name");
    let src = [
        "#include <stdio.h>",
        "#define F(x) ((x) + 1)",
        "#define G(x) ((x) + 2)",
        "int main(void) {",
        "\tint a = F",
        "\t(2);",
        "\tint b = G",
        "",
        "\t(3);",
        "\tprintf(\"%d\", a); printf(\" %d\\n\", b);",
        "\treturn 0;",
        "}",
    ]
    .join("\n");
    let outcome = build_c11(&p, &src).expect("build must succeed");
    assert_eq!(vm_stdout(&outcome), "3 5\n");
}
