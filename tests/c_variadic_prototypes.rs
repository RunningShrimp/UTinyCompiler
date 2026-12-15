//! Variadic function prototypes (no body) are ordinary C11 declarations:
//! only definitions with `...` violate ABI-CC-07 (linux/printk.h declares
//! `_printk(const char *, ...)` and friends in every kernel TU).

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-varargs-{tag}-{}", std::process::id()));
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

fn build(p: &TempProject, profile: &str, src: &str) -> Result<String, String> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    match Session::new().build(&input) {
        Ok(_) => Ok("built".to_owned()),
        Err(e) => Err(format!("{e:?}")),
    }
}

/// `extern void _printk(const char *fmt, ...);` — a prototype has no body,
/// never lowers as a function, and must pass the check pipeline.
#[test]
fn variadic_prototype_is_acceptable() {
    let p = TempProject::new("proto");
    let src = [
        "void _printk(const char *fmt, ...);",
        "void early_printk(const char *fmt, ...);",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// A variadic definition that never touches the variable tail lowers
/// soundly as a fixed-arity function — accepted even in strict c11/0.3.
#[test]
fn variadic_definition_without_va_start_is_accepted() {
    let p = TempProject::new("defn");
    let src = "int f(int a, ...) { return a; }\nint main(void) { return 0; }\n";
    assert_eq!(build(&p, "c11/0.3", src).expect("must build"), "built");
}

/// Kernel fallback stubs: `static inline void early_printk(const char *s,
/// ...) { }` (linux/printk.h, CONFIG_EARLY_PRINTK off). An empty body
/// never calls va_start, so the function lowers as fixed arity.
#[test]
fn static_inline_variadic_empty_stub_is_accepted() {
    let p = TempProject::new("stub");
    let src = [
        "static inline __attribute__((format(printf, 1, 2))) void early_printk(const char *s, ...) { }",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("must build"),
        "built"
    );
}

/// A variadic definition that actually consumes the variable tail via
/// va_start remains unrepresentable in IR v2 (ABI-CC-07).
#[test]
fn variadic_definition_with_va_start_still_rejected() {
    let p = TempProject::new("vastart");
    let src = "int f(int a, ...) { va_start(a); return 0; }\nint main(void) { return 0; }\n";
    let err = build(&p, "c11-native/0.5", src).expect_err("va_start variadic must be rejected");
    assert!(
        err.contains("E-ABI-VARARGS-UNSUPPORTED"),
        "unexpected error: {err}"
    );
}
