//! r18-c59: `typeof(fn)` function-type base with a parenthesized
//! `const` function-pointer array declarator (`drivers/hid/hid-core.c`
//! `hid_parse_collections` shape). The IR verifier rejected the element
//! load at `StoreLocal` with E-IR-TYPE (expected Func, actual const
//! Pointer to that Func) because the declarator kept the const pointer
//! wrapper instead of collapsing the function-type base like an ordinary
//! function-pointer array.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "utiny-r18c59-hid-ir-type-{tag}-{}",
            std::process::id()
        ));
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

fn manifest(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#,
    );
    ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest")
}

const SOURCE: &str = r#"struct hid_parser { int depth; };
struct hid_item { unsigned int type; };
static int hid_parser_main(struct hid_parser *p, struct hid_item *item) {
    return p->depth + (int)item->type;
}
static int hid_parser_global(struct hid_parser *p, struct hid_item *item) {
    return p->depth + (int)item->type + 2;
}
int main(void) {
    static typeof(hid_parser_main) (* const dispatch_type[]) = {
        hid_parser_main,
        hid_parser_global
    };
    struct hid_parser parser = { 1 };
    struct hid_item item = { 1 };
    return dispatch_type[item.type](&parser, &item);
}
"#;

#[test]
fn typeof_function_const_pointer_array_checks_and_runs() {
    let p = TempProject::new("array");
    p.write("main.c", SOURCE);
    let input = manifest(&p);
    let checked = Session::new().check(&input);
    assert!(
        checked.ok,
        "hid-core typeof(fn) const function-pointer array must type-check and verify: {}",
        checked
            .diagnostics
            .iter()
            .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
            .collect::<Vec<_>>()
            .join("; ")
    );
    let outcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("minimal hid-core shape must build: {e:?}"));
    let CompiledProgram::V2(program) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(program, RunLimitsV2::default()).expect("VM must run");
    assert!(
        matches!(exec.values.first(), Some(VmValue::Int { bits, .. }) if *bits as i32 == 4),
        "dispatch_type[1] must call hid_parser_global and return 4, got {:?}",
        exec.values.first()
    );
}
