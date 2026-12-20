//! r18 card 2: `-I.` (project-root include directory) is a normal host-tool
//! build input (Linux vdso objects include `"lib/vdso/..."` against the
//! project root). Manifests must accept `"."` in `include_dirs` while still
//! rejecting `".."` traversal.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-root-inc-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("src")).expect("create src dir");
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

fn check(p: &TempProject) -> utiny_compiler::CheckOutcome {
    p.write("project.json", r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","include_dirs":["."],"files":["src/main.c"],"stdlib":false}"#);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().check(&input)
}

#[test]
fn root_include_dir_resolves_project_root_header() {
    let p = TempProject::new("ok");
    p.write(
        "src/main.c",
        "#include <root_header.h>\nint main(void) { return ROOT_VALUE - 9; }\n",
    );
    p.write("root_header.h", "#define ROOT_VALUE 9\n");
    let out = check(&p);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(
        out.ok,
        "include_dirs [\".\"] must resolve root header, got: {msgs:?}"
    );
}

#[test]
fn parent_include_dir_is_still_rejected() {
    let p = TempProject::new("escape");
    p.write("src/main.c", "int main(void) { return 0; }\n");
    p.write("project.json", r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","include_dirs":[".."],"files":["src/main.c"],"stdlib":false}"#);
    let err = ProjectInput::from_manifest_file(p.0.join("project.json"))
        .expect_err("parent include dir must stay rejected");
    assert_eq!(err.code, "E-PROJECT-INVALID-PATH");
}
