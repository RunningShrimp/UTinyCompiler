//! r18 card 3: virtual stdio shims cover the fixed-arity VM helpers, but
//! hosted programs call printf/fprintf/sprintf with arbitrary variadic tails
//! and formats. Unsupported helper shapes must fall back to an ordinary
//! variadic call instead of failing type checking.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-stdio-var-{tag}-{}", std::process::id()));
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

#[test]
fn multi_argument_variadic_stdio_calls_check_clean() {
    let p = TempProject::new("multi");
    p.write(
        "main.c",
        r#"#include <stdio.h>
int main(void) {
    char buf[64];
    printf("%d %d\n", 1, 2);
    fprintf(stderr, "%s=%d\n", "x", 3);
    sprintf(buf, "%d %d %d", 1, 2, 3);
    return 0;
}
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#,
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let out = Session::new().check(&input);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(
        out.ok,
        "multi-argument stdio calls must check clean, got: {msgs:?}"
    );
}
