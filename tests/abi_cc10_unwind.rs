//! P3.1aa — ABI-CC-10: unwinding must not cross a C ABI export boundary.
//!
//! SPEC-ABI-001 7.6 (ABI-CC-10): an exception that statically escapes a
//! public export must be rejected with E-ABI-UNWIND-UNSUPPORTED — at module
//! verify/link time for mixed modular workspaces (check face) and at
//! whole-program link time (link face). The compiler's own rethrow tail for
//! unmatched catch types is NOT statically decidable at the IR level (the
//! thrown payload type is erased into the exception box), so a bare rethrow
//! inside an active handler stays accepted and is pinned by test 04; the
//! unmatched-catch escape remains on the SPEC runtime-guard TODO path.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::ProjectInput;
use utiny_driver::Session;

// ---------------------------------------------------------------------------
// Program face: a hand-built synthetic/0.1 module whose probe function throws.
// The module face rejects the exported thrower at verify; the link face keeps
// the same rule for archive-sourced exports. Red today: the exported thrower
// passes module verify and links silently.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Module face: a real c11/0.3 + cpp20/0.1 mixed workspace (schema_version 2)
// checked through the driver. Red today: a C++ export that throws verifies
// and links silently.
// ---------------------------------------------------------------------------

const E2E_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"plugin","language_profile":"cpp20/0.1","files":["src/impl.cpp"]}]"#;

const HOST_TRIPLE: &str = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (true, true) => "arm64-apple-darwin",
    (true, false) => "x86_64-apple-darwin",
    (false, true) => "aarch64-unknown-linux-gnu",
    (false, false) => "x86_64-unknown-linux-gnu",
};

fn e2e_manifest() -> String {
    format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"app","include_dirs":["include"],"stdlib":true,"modules":{}}}"#,
        E2E_MODULES
    )
}

const MAIN_C: &str = r#"extern int plugin_op(void);

int main(void) {
    return plugin_op();
}
"#;

const IMPL_BARE_THROW: &str = r#"extern "C" int plugin_op(void) {
    throw 42;
    return 0;
}
"#;

const IMPL_TRY_CATCH: &str = r#"extern "C" int plugin_op(void) {
    try {
        throw 42;
    } catch (int) {
        return 7;
    }
    return 0;
}
"#;

const IMPL_INTERNAL_THROW: &str = r#"static int hidden_thrower(void) {
    throw 42;
}

extern "C" int plugin_op(void) {
    try {
        (void)hidden_thrower();
    } catch (...) {
        return 7;
    }
    return 0;
}
"#;

const IMPL_UNMATCHED_CATCH: &str = r#"extern "C" int plugin_op(void) {
    try {
        throw 42;
    } catch (long) {
        return 7;
    }
    return 0;
}
"#;

fn ensure_profiles() {}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, impl_cpp: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-abi-cc10-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create src dir");
        fs::write(root.join("src/main.c"), MAIN_C).expect("write main.c");
        fs::write(root.join("src/impl.cpp"), impl_cpp).expect("write impl.cpp");
        fs::write(root.join("project.json"), e2e_manifest()).expect("write project.json");
        Self(root)
    }

    fn load(&self) -> ProjectInput {
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("manifest must load")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_workspace(tag: &str, impl_cpp: &str) -> utiny_driver::CheckOutcome {
    ensure_profiles();
    let project = TempProject::new(tag, impl_cpp);
    let input = project.load();
    Session::new().check(&input)
}

#[test]
fn test_abi_cc10_01_exported_bare_throw_is_rejected() {
    let out = check_workspace("01", IMPL_BARE_THROW);
    assert!(
        !out.ok,
        "an export that throws across the C ABI must fail check"
    );
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED")
        .expect("ABI-CC-10 must reject the exported thrower");
    assert_eq!(diagnostic.stage, "link");
    assert!(
        diagnostic.message.contains("ABI-CC-10"),
        "message must cite ABI-CC-10: {}",
        diagnostic.message
    );
}

#[test]
fn test_abi_cc10_02_exported_try_catch_links() {
    let out = check_workspace("02", IMPL_TRY_CATCH);
    assert!(
        out.ok,
        "a try/catch that keeps every throw inside its own handler must check clean: {:?}",
        out.diagnostics
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED"),
        "no unwind diagnostic may fire for a contained try/catch"
    );
}

#[test]
fn test_abi_cc10_03_internal_throw_with_clean_export_links() {
    let out = check_workspace("03", IMPL_INTERNAL_THROW);
    assert!(
        out.ok,
        "an internal thrower behind a clean export must check clean: {:?}",
        out.diagnostics
    );
}

#[test]
fn test_abi_cc10_04_unmatched_catch_rethrow_tail_is_conservative_gap() {
    // The rethrow tail for an unmatched catch is emitted inside an active
    // handler (depth >= 1), and catch-match reachability is not statically
    // decidable at the IR level. Pinned: the static check accepts it and the
    // runtime guard remains the SPEC TODO.
    let out = check_workspace("04", IMPL_UNMATCHED_CATCH);
    assert!(
        out.ok,
        "the conservative static gap must stay accepted until the runtime guard lands: {:?}",
        out.diagnostics
    );
}
