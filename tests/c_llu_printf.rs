//! R2-08 red test (decision 27 stopgap follow-up): C printf/sprintf must render
//! %llu with the unsigned 64-bit value (C11 7.21.6.1). The stdlib shims
//! utiny_sprintf_i / utiny_sprintf_iii fell through every non-hex spec to the
//! signed utiny_append_i64, so %llu printed value - 2^64. Strict TDD: this
//! suite must FAIL before the unsigned branch exists and PASS after.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-llu-{tag}-{}", std::process::id()));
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

const BIG: &str = "10995180969879677517UL"; // 0x989577C1B35DCC4D, above i64::MAX

const HDR: &str = "#include <stdio.h>\n";

#[test]
fn llu_printf_renders_unsigned_64bit() {
    let p = TempProject::new("llu");
    let src = format!("{HDR}int main(void) {{ printf(\"%llu\\n\", {BIG}); return 0; }}\n");
    assert_eq!(vm_stdout(&build_c11(&p, &src)), "10995180969879677517\n");
}

#[test]
fn ld_printf_stays_signed() {
    let p = TempProject::new("ld");
    let src = format!("{HDR}int main(void) {{ printf(\"%ld\\n\", {BIG}); return 0; }}\n");
    assert_eq!(vm_stdout(&build_c11(&p, &src)), "-7451563103829874099\n");
}

#[test]
fn llu_sprintf_renders_unsigned_64bit() {
    let p = TempProject::new("sllu");
    let src = format!(
        "{HDR}int main(void) {{ char buf[32]; sprintf(buf, \"%llu\", {BIG}); printf(\"%s\\n\", buf); return 0; }}\n"
    );
    assert_eq!(vm_stdout(&build_c11(&p, &src)), "10995180969879677517\n");
}

#[test]
fn llu_sprintf_three_values_unsigned_middle() {
    let p = TempProject::new("llu3");
    let src = format!(
        "{HDR}int main(void) {{ char buf[48]; int n = sprintf(buf, \"%d %llu %d\", 5, {BIG}, 7); (void)n; printf(\"%s\\n\", buf); return 0; }}\n"
    );
    // Five sprintf args route to utiny_sprintf_iii; the unsigned conversion sits
    // on the middle value slot.
    assert_eq!(
        vm_stdout(&build_c11(&p, &src)),
        "5 10995180969879677517 7\n"
    );
}
