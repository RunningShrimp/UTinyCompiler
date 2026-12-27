//! C variadic prototypes, calls, and definitions (`<stdarg.h>`):
//!
//! `c_v2` + SSA IR v3 + `utiny-backend-llvm` natively lower variadic
//! signatures, calls, `va_list`, `va_start`, `va_arg`, `va_copy`, and
//! `va_end` directly to LLVM IR (`...`, `@llvm.va_start`, `va_arg`,
//! `@llvm.va_copy`, `@llvm.va_end`). The legacy IR v2 `E-ABI-VARARGS-UNSUPPORTED`
//! rejection is retired for the native C trunk.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend_llvm::spi::EmitOpts;
use utiny_backend_llvm::{
    CompileObjectOpts, HostToolchain, LinkOpts, ProcessToolchainPort, ToolchainConfig,
    emit_ssa_module,
};
use utiny_compiler::{CheckOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(profile: &str, tag: &str, source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-abi-cc07-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).expect("create temp dir");
        fs::write(root.join("main.c"), source).expect("write main.c");
        fs::write(
            root.join("project.json"),
            format!(
                "{{\"language_profile\":\"{profile}\",\"target\":\"native\",\"files\":[\"main.c\"],\"stdlib\":true}}"
            ),
        )
        .expect("write project.json");
        Self(root)
    }

    fn check(&self) -> CheckOutcome {
        let input = ProjectInput::from_manifest_file(self.0.join("project.json"))
            .expect("project manifest must load");
        Session::new().check(&input)
    }

    fn run_vs_clang(&self, expected_exit: i32) {
        let input = ProjectInput::from_manifest_file(self.0.join("project.json"))
            .expect("project manifest must load");
        let built = Session::new().build(&input).expect("build must succeed");
        let CompiledProgram::V3 { module, .. } = &built.program else {
            panic!(
                "expected V3 SSA module, got {}",
                built.program.artifact_format()
            );
        };
        let emitted = emit_ssa_module(module, &EmitOpts::default()).expect("emit LLVM IR");
        let tc =
            HostToolchain::discover(ToolchainConfig::default(), Arc::new(ProcessToolchainPort))
                .expect("discover toolchain");
        let obj = tc
            .compile_ir_to_object(&emitted.llvm_ir, &CompileObjectOpts::default())
            .expect("compile object");
        let exe = self.0.join("app.bin");
        tc.link_executable(&[obj], &exe, &LinkOpts::default())
            .expect("link exe");
        let run = Command::new(&exe).output().expect("run app");

        let ref_exe = self.0.join("ref.bin");
        let cc = Command::new("clang")
            .args(["-std=c11", "-O0", "-o"])
            .arg(&ref_exe)
            .arg(self.0.join("main.c"))
            .output()
            .expect("invoke clang");
        assert!(
            cc.status.success(),
            "clang failed: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let ref_run = Command::new(&ref_exe).output().expect("run clang ref");
        assert_eq!(run.status.code(), Some(expected_exit));
        assert_eq!(run.status.code(), ref_run.status.code());
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn find<'a>(outcome: &'a CheckOutcome, code: &str) -> Option<&'a Diagnostic> {
    outcome.diagnostics.iter().find(|d| d.code == code)
}

#[test]
fn test_abi_cc07_01_variadic_import_call_checks_and_runs() {
    let p = TempProject::new(
        "c11/0.2",
        "01",
        "int abi_var_import(int a, ...) { return a + 41; }\n\
         extern int abi_var_import(int a, ...);\n\
         int main(void) { return abi_var_import(1); }\n",
    );
    let out = p.check();
    assert!(
        out.ok,
        "variadic call must check cleanly: {:#?}",
        out.diagnostics
    );
    assert!(find(&out, "E-ABI-VARARGS-UNSUPPORTED").is_none());
    p.run_vs_clang(42);
}

#[test]
fn test_abi_cc07_02_extra_arguments_pass_variadic_tail() {
    let p = TempProject::new(
        "c11/0.2",
        "02",
        "#include <stdarg.h>\n\
         int abi_var_add(int a, ...) {\n\
             va_list ap; va_start(ap, a);\n\
             int b = va_arg(ap, int);\n\
             va_end(ap);\n\
             return a + b;\n\
         }\n\
         extern int abi_var_add(int a, ...);\n\
         int use_ext(void) { return abi_var_add(19, 23); }\n\
         int main(void) { return use_ext(); }\n",
    );
    let out = p.check();
    assert!(
        out.ok,
        "variadic extra args must check cleanly: {:#?}",
        out.diagnostics
    );
    assert!(find(&out, "E-ABI-VARARGS-UNSUPPORTED").is_none());
    assert!(find(&out, "E-C11-CALL-TYPE").is_none());
    p.run_vs_clang(42);
}

#[test]
fn test_abi_cc07_03_variadic_definition_with_va_start_executes_in_program_profile() {
    let p = TempProject::new(
        "c11/0.2",
        "03",
        "#include <stdarg.h>\n\
         int abi_var_export(int count, ...) {\n\
             va_list ap; va_start(ap, count);\n\
             int s = 0;\n\
             for (int i = 0; i < count; i++) { s += va_arg(ap, int); }\n\
             va_end(ap);\n\
             return s;\n\
         }\n\
         int main(void) { return abi_var_export(3, 10, 20, 12); }\n",
    );
    let out = p.check();
    assert!(
        out.ok,
        "variadic definition must check cleanly: {:#?}",
        out.diagnostics
    );
    p.run_vs_clang(42);
}

#[test]
fn test_abi_cc07_04_unused_variadic_declaration_stays_allowed() {
    let p = TempProject::new(
        "c11/0.2",
        "04",
        "extern int abi_unused_variadic(int a, ...);\n\
         int fixed_add(int a, int b) { return a + b; }\n\
         int main(void) { return fixed_add(1, 2) - 3; }\n",
    );
    let out = p.check();
    assert!(
        out.ok,
        "a non-crossing declaration must stay legal: {:#?}",
        out.diagnostics
    );
    assert!(find(&out, "E-ABI-VARARGS-UNSUPPORTED").is_none());
}

#[test]
fn test_abi_cc07_05_variadic_definition_with_va_copy_executes_in_modular_profile() {
    let p = TempProject::new(
        "c11/0.3",
        "05",
        "#include <stdarg.h>\n\
         int abi_var_export_v3(int count, ...) {\n\
             va_list ap, cp;\n\
             va_start(ap, count);\n\
             va_copy(cp, ap);\n\
             int a = 0, b = 0;\n\
             for (int i = 0; i < count; i++) { a += va_arg(ap, int); b += va_arg(cp, int); }\n\
             va_end(cp);\n\
             va_end(ap);\n\
             return a + b;\n\
         }\n\
         int main(void) { return abi_var_export_v3(3, 4, 7, 10); }\n",
    );
    let out = p.check();
    assert!(
        out.ok,
        "modular c11/0.3 variadic must check cleanly: {:#?}",
        out.diagnostics
    );
    p.run_vs_clang(42);
}
