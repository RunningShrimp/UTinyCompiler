//! ABI-CC-07: variadic calls AND definitions are supported (user ruling
//! 2026-12-19; calls in W12-A, definitions that consume the tail in W13-A).
//!
//! IR v2 carries the tail of a variadic call as promoted operands behind the
//! fixed parameters (`tests/c_varargs_calls.rs`), and a variadic definition
//! lowers its `va_list` builtins to the `VaStart`/`VaEnd`/`VaCopy`/`VaArg`
//! instructions (`tests/c_variadic_defs.rs`, `tests/ir_va_builtins.rs`). A
//! definition that never touches the tail is semantically fixed-arity and
//! stays legal (kernel fallback stubs, e.g. linux/printk.h).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{CheckOutcome, Diagnostic, ProjectInput, Session};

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
                "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]}}"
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
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn find<'a>(outcome: &'a CheckOutcome, code: &str) -> Option<&'a Diagnostic> {
    outcome.diagnostics.iter().find(|d| d.code == code)
}

fn require<'a>(outcome: &'a CheckOutcome, code: &str) -> &'a Diagnostic {
    find(outcome, code).unwrap_or_else(|| {
        panic!(
            "expected {code}, got: {:#?}",
            outcome
                .diagnostics
                .iter()
                .map(|d| (&d.code, &d.message))
                .collect::<Vec<_>>()
        )
    })
}

/// W12-A (ABI-CC-07, user ruling 2026-12-19): the call side is supported.
/// The modular profile is the one with an import table; the whole-program
/// `c11/0.2` route reports every undefined extern as
/// `E-C11-UNDEFINED-FUNCTION`, variadic or not.
#[test]
fn test_abi_cc07_01_variadic_import_call_is_accepted() {
    let p = TempProject::new(
        "c11/0.3",
        "01",
        "extern int abi_var_import(int a, ...);\nint main(void) { return abi_var_import(1); }\n",
    );
    let out = p.check();
    assert!(
        out.ok,
        "a variadic boundary call must check: {:#?}",
        out.diagnostics
    );
    assert!(find(&out, "E-ABI-VARARGS-UNSUPPORTED").is_none());
}

/// W12-A: extra arguments are the variadic tail, neither an ABI nor an
/// arity error.
#[test]
fn test_abi_cc07_02_extra_arguments_check_cleanly() {
    let p = TempProject::new(
        "c11/0.3",
        "02",
        "extern int abi_var_import(int a, ...);\n\
         int use_ext(void) { return abi_var_import(1, 2); }\n\
         int main(void) { return use_ext(); }\n",
    );
    let out = p.check();
    assert!(out.ok, "a variadic tail must check: {:#?}", out.diagnostics);
    assert!(find(&out, "E-ABI-VARARGS-UNSUPPORTED").is_none());
    assert!(find(&out, "E-C11-CALL-TYPE").is_none());
}

/// W13-A (ABI-CC-07 flip): a variadic definition that consumes the tail via
/// the va_list builtins is accepted in the program profile too.
#[test]
fn test_abi_cc07_03_variadic_definition_is_accepted_in_program_profile() {
    let p = TempProject::new(
        "c11/0.2",
        "03",
        "typedef __builtin_va_list va_list;\n\
         int abi_var_export(int a, ...) {\n\
         \x20   va_list ap;\n\
         \x20   __builtin_va_start(ap, a);\n\
         \x20   int b = __builtin_va_arg(ap, int);\n\
         \x20   __builtin_va_end(ap);\n\
         \x20   return a + b;\n\
         }\n\
         int main(void) { return 0; }\n",
    );
    let out = p.check();
    assert!(
        out.ok,
        "a variadic definition must check in the program profile: {:#?}",
        out.diagnostics
    );
    assert!(find(&out, "E-ABI-VARARGS-UNSUPPORTED").is_none());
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

/// W13-A (ABI-CC-07 flip): the same holds on the modular C11/0.3 path.
#[test]
fn test_abi_cc07_05_variadic_definition_is_accepted_in_modular_profile() {
    let p = TempProject::new(
        "c11/0.3",
        "05",
        "typedef __builtin_va_list va_list;\n\
         int abi_var_export_v3(int a, ...) {\n\
         \x20   va_list ap;\n\
         \x20   __builtin_va_start(ap, a);\n\
         \x20   int b = __builtin_va_arg(ap, int);\n\
         \x20   __builtin_va_end(ap);\n\
         \x20   return a + b;\n\
         }\n\
         int main(void) { return 0; }\n",
    );
    let out = p.check();
    assert!(
        out.ok,
        "the modular C11/0.3 path must accept variadic definitions too: {:#?}",
        out.diagnostics
    );
    assert!(find(&out, "E-ABI-VARARGS-UNSUPPORTED").is_none());
    // The va_list builtins are not unknown identifiers in the strict profile.
    let _ = require;
}
