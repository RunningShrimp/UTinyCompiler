//! r18 card 4: syntax/lvalue/typeof shapes used by Linux build host tools.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-host-syn-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, contents: &str) {
        fs::write(self.0.join("main.c"), contents).expect("write main.c");
        fs::write(
            self.0.join("project.json"),
            r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#,
        )
        .expect("write manifest");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write(src);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let out = Session::new().check(&input);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: must check clean, got: {msgs:?}");
}

#[test]
fn parameter_trailing_attribute_is_accepted() {
    check_clean(
        "param-attr",
        r#"#define __maybe_unused __attribute__((__unused__))
int cb(int a, const char *arg __maybe_unused, int b);
int cb(int a, const char *arg __maybe_unused, int b) { return a + b; }
int main(void) { return cb(1, "x", 2) - 3; }
"#,
    );
}

#[test]
fn typeof_handles_deep_ternary_chain() {
    let mut chain = String::from("((x) ? 1 : ");
    for i in 0..70 {
        chain.push_str(&format!("(x) ? {i} : "));
    }
    chain.push_str("3)");
    let src = format!(
        "#define CHAIN(x) {chain}\nint main(void) {{ typeof(CHAIN(1)) y = 7; return (int)y - 7; }}\n"
    );
    check_clean("typeof-ternary", &src);
}

#[test]
fn self_referential_typeof_local_initializer_is_accepted() {
    check_clean(
        "self-typeof",
        r#"int f(void) {
    const struct { int x; } __attribute__((__packed__)) *p = (typeof(p))(0);
    return p != 0;
}
int main(void) { return f(); }
"#,
    );
}

#[test]
fn deref_of_array_operand_is_a_modifiable_lvalue() {
    check_clean(
        "deref-array",
        r#"int f(void) {
    char tmp[8], old[8];
    *tmp = 0;
    old[0] = 1;
    return tmp[0] + old[0];
}
int main(void) { return f() - 1; }
"#,
    );
}
