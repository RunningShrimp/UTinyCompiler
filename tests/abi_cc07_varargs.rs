//! ABI-CC-07: variadic calls are supported, a variadic definition that
//! consumes the tail is not (user ruling 2026-12-19, W12-A).
//!
//! IR v2 has no variadic signature, so a call carries its tail as promoted
//! operands behind the fixed parameters (`tests/c_varargs_calls.rs`), while
//! the C frontend still rejects a variadic definition that consumes the
//! variable tail (va_start/va_arg/va_copy) instead of silently lowering it
//! as a fixed-arity function. A definition that never touches the tail is
//! semantically fixed-arity and stays legal (kernel fallback stubs, e.g.
//! linux/printk.h).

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

#[test]
fn test_abi_cc07_03_variadic_definition_is_rejected_in_program_profile() {
    let p = TempProject::new(
        "c11/0.2",
        "03",
        // Consumes the tail via va_start: unrepresentable in IR v2.
        "int abi_var_export(int a, ...) { va_start(a); return a; }\nint main(void) { return 0; }\n",
    );
    let out = p.check();
    assert!(
        !out.ok,
        "a variadic definition must not lower as fixed arity"
    );
    let d = require(&out, "E-ABI-VARARGS-UNSUPPORTED");
    assert!(
        d.message.contains("abi_var_export"),
        "message: {}",
        d.message
    );
    assert!(d.message.contains("ABI-CC-07"), "message: {}", d.message);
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
fn test_abi_cc07_05_variadic_definition_is_rejected_in_modular_profile() {
    let p = TempProject::new(
        "c11/0.3",
        "05",
        // Consumes the tail via va_arg: unrepresentable in IR v2.
        "int abi_var_export_v3(int a, ...) { va_arg(a, int); return a; }\nint main(void) { return 0; }\n",
    );
    let out = p.check();
    assert!(
        !out.ok,
        "the modular C11/0.3 path must reject variadic definitions too"
    );
    let d = require(&out, "E-ABI-VARARGS-UNSUPPORTED");
    assert!(
        d.message.contains("abi_var_export_v3"),
        "message: {}",
        d.message
    );
    assert!(d.message.contains("ABI-CC-07"), "message: {}", d.message);
}
