//! r18 card 14: the c11-native profile compiles freestanding kernel/domain
//! entry points such as arch/x86/boot `void main(void)` as well as hosted
//! `int main(...)` tools.

use std::fs;

use utiny_compiler::{ProjectInput, Session};

#[test]
fn c11_native_accepts_void_main() {
    let dir = std::env::temp_dir().join(format!("utiny-native-void-main-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    fs::write(dir.join("main.c"), "void main(void) { }\n").expect("write source");
    fs::write(
        dir.join("project.json"),
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}",
    )
    .expect("write manifest");
    let input = ProjectInput::from_manifest_file(dir.join("project.json")).expect("load manifest");
    let out = Session::new().check(&input);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.ok, "void main must check clean: {msgs:?}");
}
