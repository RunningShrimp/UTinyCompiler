//! r18 card 15: `do { ... } while (1);` with no break never falls through,
//! even when its body does not return on every path; a break still exits.

use std::fs;

use utiny_compiler::{ProjectInput, Session};

fn check(tag: &str, src: &str) -> utiny_compiler::CheckOutcome {
    let dir = std::env::temp_dir().join(format!("utiny-do-while-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    fs::write(dir.join("main.c"), src).expect("write source");
    fs::write(
        dir.join("project.json"),
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}",
    )
    .expect("write manifest");
    let input = ProjectInput::from_manifest_file(dir.join("project.json")).expect("load manifest");
    let out = Session::new().check(&input);
    let _ = fs::remove_dir_all(&dir);
    out
}

#[test]
fn infinite_do_while_without_break_terminates_function() {
    let src = r#"
static int g;
static int writer(void)
{
    do {
        if (g > 0) return 1;
        if (g == 0) return 0;
    } while (1);
}
int main(void) { return writer(); }
"#;
    let out = check("writer", src);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "infinite do-while must not need a return: {msgs:?}");
}

#[test]
fn do_while_with_break_still_requires_return() {
    let src = r#"
static int broken(void)
{
    do {
        break;
    } while (1);
}
int main(void) { return broken(); }
"#;
    let out = check("break", src);
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "E-CHECK-MISSING-RETURN"),
        "a break path reaching the end must remain E-CHECK-MISSING-RETURN"
    );
}
