//! ISO C 6.10.3.1 argument pre-expansion (kconfig-shaped macros). Before
//! substitution each argument is completely macro-replaced, so a comma
//! produced by the expansion of an argument participates in the RESCAN of
//! the substituted body and re-splits the argument list of an inner
//! function-like macro (`SECOND(__ARG_PLACEHOLDER_1)` -> `TAKE(0, 1, 0)` ->
//! val = 1). This is the exact machinery `include/linux/kconfig.h` needs.
//! Strict TDD: the rescan cases must FAIL before the fix and PASS after.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-argprescan-{tag}-{}", std::process::id()));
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

fn build_c11(p: &TempProject, src: &str) -> BuildOutcome {
    p.write("main.c", src);
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect("c11 frontend build must succeed")
}

fn vm_stdout(outcome: &BuildOutcome) -> String {
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    String::from_utf8(exec.stdout).expect("stdout must be utf-8")
}

const SECOND_CHAIN: &str = "#define __ARG_PLACEHOLDER_1 0,\n\
#define __take_second_arg(__ignored, val, ...) val\n\
#define SECOND(arg1_or_junk) __take_second_arg(arg1_or_junk 1, 0)\n";

#[test]
fn kconfig_second_arg_yields_one_in_if() {
    let p = TempProject::new("if-second");
    let src = format!(
        "{SECOND_CHAIN}#if SECOND(__ARG_PLACEHOLDER_1) != 1\n#error kconfig second-arg rescan broken\n#endif\nint main(void) {{ return 0; }}\n"
    );
    build_c11(&p, &src);
}

#[test]
fn comma_from_expanded_arg_splits_at_rescan() {
    let p = TempProject::new("if-comma");
    let src = "#define N1 10,\n\
#define PICK(a, b) a\n\
#define COMBINE(p, q) PICK(p q, 99)\n\
#if COMBINE(N1, 7) != 10\n#error comma-from-expanded-arg rescan broken\n#endif\nint main(void) { return 0; }\n";
    build_c11(&p, src);
}

#[test]
fn second_arg_yields_one_in_code_context() {
    let p = TempProject::new("code-second");
    let src = format!(
        "#include <stdio.h>\n{SECOND_CHAIN}int main(void) {{ printf(\"%d\\n\", SECOND(__ARG_PLACEHOLDER_1)); return 0; }}\n"
    );
    assert_eq!(vm_stdout(&build_c11(&p, &src)), "1\n");
}

#[test]
fn stringify_uses_raw_argument() {
    let p = TempProject::new("stringify");
    let src = "#include <stdio.h>\n\
#define NAME hello\n\
#define STR(x) #x\n\
int main(void) { printf(\"%s\\n\", STR(NAME)); return 0; }\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "NAME\n");
}

#[test]
fn paste_uses_raw_arguments() {
    let p = TempProject::new("paste");
    let src = "#include <stdio.h>\n\
#define CAT(a, b) a##b\n\
int CAT(foo_, bar) = 42;\n\
int main(void) { printf(\"%d\\n\", foo_bar); return 0; }\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "42\n");
}

/// GNU named-variadic stringify: the kernel defines
/// `#define __stringify_1(x...) #x`, so after the `x` -> `__VA_ARGS__` body
/// rename the stringize operand is `#__VA_ARGS__`. The operand must resolve
/// to the joined variadic argument spelling, not leak a bare `#` into the
/// expansion (the bare `#` previously tripped the C tokenizer's
/// E-UNSUPPORTED-FEATURE directive guard across the whole L1 sample).
#[test]
fn stringizes_va_args_of_named_variadic() {
    let p = TempProject::new("vargc");
    let src = "#include <stdio.h>\n\
#define STR1(x...) #x\n\
#define STR(x) STR1(x)\n\
#define SIZE 768\n\
int main(void) {
    printf(\"%s\\n\", STR1(NAME));
    printf(\"%s\\n\", STR(SIZE));
    return 0;
}\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "NAME\n768\n");
}
