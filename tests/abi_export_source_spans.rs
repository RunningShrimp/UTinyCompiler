//! P3.1ab — compiler-generated exports must carry a source span.
//!
//! SPEC-ABI-001 diagnostics attach the definition site of an exported
//! symbol as a related span (signature-mismatch "definition exported here",
//! E-ABI-SYMBOL-NOT-EXPORTED "private definition here"). Three producers
//! still emitted `source: None`: the c11 stdlib builtins module, the cpp20
//! stdlib builtins module, and the C++ frontend user-function exports.
//! Private compiler helpers (internal linkage, no ABI surface today) stay
//! span-less by design and are documented in the P3.1ab evidence note.
//! Red today: a signature mismatch against a compiler-generated export has
//! no definition-side related span.

use std::fs;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::ProjectInput;
use utiny_driver::Session;

fn ensure_profiles() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = utiny_frontends::registry::FrontendRegistry::builtin();
    });
}

const C_ONLY_MODULES: &str =
    r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]}]"#;

const MIXED_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"plugin","language_profile":"cpp20/0.1","files":["src/impl.cpp"]}]"#;

const HOST_TRIPLE: &str = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (true, true) => "arm64-apple-darwin",
    (true, false) => "x86_64-apple-darwin",
    (false, true) => "aarch64-unknown-linux-gnu",
    (false, false) => "x86_64-unknown-linux-gnu",
};

fn manifest(modules: &str) -> String {
    format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"app","include_dirs":["include"],"stdlib":true,"modules":{}}}"#,
        modules
    )
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, modules: &str, main_c: &str, impl_cpp: Option<&str>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-abi-spans-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create src dir");
        fs::write(root.join("src/main.c"), main_c).expect("write main.c");
        if let Some(cpp) = impl_cpp {
            fs::write(root.join("src/impl.cpp"), cpp).expect("write impl.cpp");
        }
        fs::write(root.join("project.json"), manifest(modules)).expect("write project.json");
        Self(root)
    }

    fn check(&self) -> utiny_driver::CheckOutcome {
        ensure_profiles();
        let input = ProjectInput::from_manifest_file(self.0.join("project.json"))
            .expect("manifest must load");
        Session::new().check(&input)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn test_abi_p31ab_01_stdlib_export_signature_reports_definition_span() {
    // Wrong-signature import of a stdlib builtin: the link diagnostic must
    // carry the definition-side span from the compiler-generated export.
    let main_c = r#"long malloc(long size);

int main(void) {
    return (int)malloc(4);
}
"#;
    let out = TempProject::new("01", C_ONLY_MODULES, main_c, None).check();
    assert!(
        !out.ok,
        "a wrong-signature malloc import must fail check: {:?}",
        out.diagnostics
    );
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-LINK-SIGNATURE-MISMATCH")
        .expect("the signature mismatch must fire");
    let rendered = format!("{:?}", diagnostic.related);
    assert!(
        rendered.contains("stdlib.h"),
        "definition side must carry the canonical <stdlib.h> signature span: {:?}",
        diagnostic.related
    );
}

#[test]
fn test_abi_p31ab_02_matching_stdlib_signature_checks_clean() {
    // Control: the exact builtin signature must keep checking clean, so the
    // rejection in test 01 is caused by the signature and not by the
    // declaration itself.
    let main_c = r#"void *malloc(unsigned long size);

int main(void) {
    void *p = malloc(16);
    return p == (void *)0 ? 0 : 1;
}
"#;
    let out = TempProject::new("02", C_ONLY_MODULES, main_c, None).check();
    assert!(
        out.ok,
        "a correct malloc signature must check clean: {:?}",
        out.diagnostics
    );
}

#[test]
fn test_abi_p31ab_03_cpp_export_signature_reports_definition_span() {
    // Cross-language arity mismatch against an extern "C" C++ export: the
    // diagnostic must carry the definition-side span that now points into
    // the C++ translation unit.
    let main_c = r#"extern int add2(int a, int b);

int main(void) {
    return add2(1, 2);
}
"#;
    let impl_cpp = r#"extern "C" int add2(int a) {
    return a;
}
"#;
    let out = TempProject::new("03", MIXED_MODULES, main_c, Some(impl_cpp)).check();
    assert!(
        !out.ok,
        "an arity mismatch must fail check: {:?}",
        out.diagnostics
    );
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-ABI-SIGNATURE-MISMATCH")
        .expect("the cross-language signature mismatch must fire");
    let rendered = format!("{:?}", diagnostic.related);
    assert!(
        rendered.contains("impl.cpp"),
        "definition side must carry the C++ source span: {:?}",
        diagnostic.related
    );
}
