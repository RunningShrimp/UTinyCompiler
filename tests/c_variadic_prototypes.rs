//! Variadic function prototypes (no body) are ordinary C11 declarations;
//! definitions with `...` are supported since W12-A/W13-A (linux/printk.h
//! declares `_printk(const char *, ...)` and friends in every kernel TU).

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
/// soundly as a fixed-arity body — accepted even in strict c11/0.3.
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

/// W13-A (user ruling 2026-12-19: variadic definitions supported): a
/// variadic definition that consumes the variable tail through the va_list
/// builtins builds cleanly.
#[test]
fn variadic_definition_consuming_the_tail_is_accepted() {
    let p = TempProject::new("vastart");
    let src = [
        "typedef __builtin_va_list va_list;",
        "int f(int a, ...) {",
        "    va_list ap;",
        "    __builtin_va_start(ap, a);",
        "    int b = __builtin_va_arg(ap, int);",
        "    __builtin_va_end(ap);",
        "    return b;",
        "}",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    assert_eq!(
        build(&p, "c11-native/0.5", &src).expect("va_list definition must build"),
        "built"
    );
}
