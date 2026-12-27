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
        "{{\"language_profile\":\"{profile}\",\"target\":\"native\",\"files\":[\"main.c\"],\"stdlib\":true}}"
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

/// `c_v2` + SSA IR v3 + LLVM backend genuinely support variadic definitions
/// consuming the variable tail via `<stdarg.h>` (`va_list`/`va_start`/`va_arg`/`va_end`).
#[test]
fn variadic_definition_with_va_args_executes_natively() {
    let p = TempProject::new("vastart");
    let src = [
        "#include <stdarg.h>",
        "int sum_n(int count, ...) {",
        "    va_list ap;",
        "    va_start(ap, count);",
        "    int total = 0;",
        "    for (int i = 0; i < count; i++) {",
        "        total += va_arg(ap, int);",
        "    }",
        "    va_end(ap);",
        "    return total;",
        "}",
        "int main(void) { return sum_n(4, 5, 10, 12, 15); }",
    ]
    .join("\n");
    p.write("main.c", &src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","files":["main.c"],"stdlib":true}"#,
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let built = Session::new()
        .build(&input)
        .expect("variadic C with stdarg.h must build");
    let utiny_compiler::CompiledProgram::V3 { module, .. } = &built.program else {
        panic!(
            "expected V3 SSA module, got {}",
            built.program.artifact_format()
        );
    };
    let emitted =
        utiny_backend_llvm::emit_ssa_module(module, &utiny_backend_llvm::spi::EmitOpts::default())
            .expect("emit LLVM IR");
    let tc = utiny_backend_llvm::HostToolchain::discover(
        utiny_backend_llvm::ToolchainConfig::default(),
        std::sync::Arc::new(utiny_backend_llvm::ProcessToolchainPort),
    )
    .expect("discover toolchain");
    let obj = tc
        .compile_ir_to_object(
            &emitted.llvm_ir,
            &utiny_backend_llvm::CompileObjectOpts::default(),
        )
        .expect("compile object");
    let exe = p.0.join("app.bin");
    tc.link_executable(&[obj], &exe, &utiny_backend_llvm::LinkOpts::default())
        .expect("link executable");
    let run = std::process::Command::new(&exe).output().expect("run app");

    let ref_exe = p.0.join("ref.bin");
    let cc = std::process::Command::new("clang")
        .args(["-std=c11", "-O0", "-o"])
        .arg(&ref_exe)
        .arg(p.0.join("main.c"))
        .output()
        .expect("invoke clang");
    assert!(
        cc.status.success(),
        "clang failed: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let ref_run = std::process::Command::new(&ref_exe)
        .output()
        .expect("run clang ref");
    assert_eq!(run.status.code(), Some(42));
    assert_eq!(run.status.code(), ref_run.status.code());
}
