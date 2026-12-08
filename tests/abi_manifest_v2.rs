//! ABI-BOUND-13/14/15: workspace manifest schema_version 2.
//!
//! SPEC-ABI-001 7.5 proposes a v2 workspace manifest that carries a per-module
//! language_profile plus one shared abi id and target_triple. v1 manifests must
//! keep byte-identical behavior, and mixing profiles in a v1 manifest must be
//! rejected instead of silently picking one profile for all modules.

use std::fs;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{Diagnostic, ProjectInput};

const HOST_TRIPLE: &str = if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
    "aarch64-apple-darwin"
} else {
    "x86_64-unknown-linux-gnu"
};

/// The builtin frontend registry self-registers every profile on first use;
/// manifest loading only knows the profiles registered in this process.
fn ensure_profiles() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = utiny_frontends::registry::FrontendRegistry::builtin();
    });
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, manifest: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-abi-manifest-v2-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).expect("create temp dir");
        for (rel, text) in files {
            let path = root.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent dir");
            }
            fs::write(&path, text).expect("write fixture file");
        }
        fs::write(root.join("project.json"), manifest).expect("write project.json");
        Self(root)
    }

    fn load(&self) -> Result<ProjectInput, Box<Diagnostic>> {
        ProjectInput::from_manifest_file(self.0.join("project.json"))
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn expect_error(p: &TempProject, code: &str) -> Box<Diagnostic> {
    match p.load() {
        Ok(_) => panic!("manifest must be rejected with {code}"),
        Err(error) => {
            assert_eq!(error.code, code, "unexpected diagnostic: {error:?}");
            error
        }
    }
}

#[test]
fn test_abi_manifest_01_v1_manifest_keeps_the_single_profile_path() {
    let p = TempProject::new(
        "01",
        "{\"language_profile\":\"c11/0.2\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]}",
        &[("main.c", "int main(void) { return 0; }\n")],
    );
    let input = p.load().expect("v1 manifest must load");
    assert!(
        input.workspace.is_none(),
        "v1 manifests must stay on the single-profile path"
    );
    assert_eq!(input.manifest.language_profile, "c11/0.2");
    assert_eq!(input.manifest.target, "utiny-vm64-v2");
    let ws = input
        .capture_workspace()
        .expect("v1 workspace must capture");
    assert_eq!(ws.modules.len(), 1);
    assert_eq!(ws.modules[0].module_id, "main");
    assert_eq!(ws.modules[0].language_profile, "c11/0.2");
}

#[test]
fn test_abi_manifest_02_v1_mixed_profiles_require_schema_v2() {
    let p = TempProject::new(
        "02",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\
         \"files\":[\"main.c\"],\
         \"modules\":[\
           {\"id\":\"app\",\"files\":[\"main.c\"]},\
           {\"id\":\"ext\",\"language_profile\":\"cpp20/0.1\",\"files\":[\"ext.cpp\"]}\
         ]}",
        &[
            ("main.c", "int main(void) { return 0; }\n"),
            ("ext.cpp", "int ext(void) { return 1; }\n"),
        ],
    );
    let error = expect_error(&p, "E-ABI-VERSION-MISSING");
    assert!(
        error.message.contains("schema_version"),
        "message must point at schema_version 2: {}",
        error.message
    );
    assert_eq!(error.stage, "module_load");
}

#[test]
fn test_abi_manifest_03_v1_v2_only_fields_require_schema_v2() {
    let target_triple = TempProject::new(
        "03a",
        &format!(
            "{{\"language_profile\":\"c11/0.2\",\"target\":\"utiny-vm64-v2\",\
             \"target_triple\":\"{HOST_TRIPLE}\",\"files\":[\"main.c\"]}}"
        ),
        &[("main.c", "int main(void) { return 0; }\n")],
    );
    expect_error(&target_triple, "E-ABI-VERSION-MISSING");

    let abi = TempProject::new(
        "03b",
        "{\"language_profile\":\"c11/0.2\",\"target\":\"utiny-vm64-v2\",\
         \"abi\":\"utiny.abi.v1\",\"files\":[\"main.c\"]}",
        &[("main.c", "int main(void) { return 0; }\n")],
    );
    expect_error(&abi, "E-ABI-VERSION-MISSING");
}

#[test]
fn test_abi_manifest_04_v2_mixed_manifest_loads() {
    ensure_profiles();
    let manifest = format!(
        "{{\"schema_version\":2,\"abi\":\"utiny.abi.v1\",\
         \"language_profile\":\"c11/0.3\",\"target\":\"native\",\
         \"target_triple\":\"{HOST_TRIPLE}\",\"entry_module\":\"app\",\
         \"modules\":[\
           {{\"id\":\"app\",\"language_profile\":\"c11/0.3\",\"files\":[\"main.c\"]}},\
           {{\"id\":\"ext\",\"language_profile\":\"cpp20/0.1\",\"files\":[\"ext.cpp\"]}}\
         ]}}"
    );
    let p = TempProject::new(
        "04",
        &manifest,
        &[
            ("main.c", "int main(void) { return 0; }\n"),
            ("ext.cpp", "int ext(void) { return 1; }\n"),
        ],
    );
    let input = p.load().expect("v2 mixed manifest must load");
    let cfg = input
        .workspace
        .as_ref()
        .expect("v2 manifest must build a workspace");
    assert_eq!(cfg.schema_version, Some(2));
    assert_eq!(cfg.abi.as_deref(), Some("utiny.abi.v1"));
    assert_eq!(cfg.target_triple.as_deref(), Some(HOST_TRIPLE));
    assert_eq!(cfg.entry_module.as_deref(), Some("app"));
    assert_eq!(
        input.manifest.target, "utiny-vm64-v2",
        "target native must normalize to the 64-bit internal target"
    );
    assert_eq!(
        input.manifest.language_profile, "c11/0.3",
        "the entry module profile becomes the workspace profile"
    );
    assert_eq!(cfg.modules.len(), 2);
    assert_eq!(cfg.modules[0].language_profile, "c11/0.3");
    assert_eq!(cfg.modules[1].language_profile, "cpp20/0.1");
    assert_eq!(input.manifest.files.len(), 2);
}

#[test]
fn test_abi_manifest_05_v2_capture_keeps_module_profiles_and_union_headers() {
    ensure_profiles();
    let manifest = format!(
        "{{\"schema_version\":2,\"target\":\"native\",\"target_triple\":\"{HOST_TRIPLE}\",\
         \"language_profile\":\"c11/0.3\",\"entry_module\":\"app\",\
         \"modules\":[\
           {{\"id\":\"app\",\"language_profile\":\"c11/0.3\",\"files\":[\"main.c\"],\
             \"include_dirs\":[\"include\"]}},\
           {{\"id\":\"ext\",\"language_profile\":\"cpp20/0.1\",\"files\":[\"ext.cpp\"],\
             \"include_dirs\":[\"include\"]}}\
         ]}}"
    );
    let p = TempProject::new(
        "05",
        &manifest,
        &[
            ("main.c", "int main(void) { return 0; }\n"),
            ("ext.cpp", "int ext(void) { return 1; }\n"),
            ("include/api.h", "int api_c(void);\n"),
            ("include/api.hpp", "int api_cpp();\n"),
        ],
    );
    let input = p.load().expect("v2 manifest must load");
    let ws = input
        .capture_workspace()
        .expect("v2 workspace must capture");
    let modules: Vec<(&str, &str)> = ws
        .modules
        .iter()
        .map(|m| (m.module_id.as_str(), m.language_profile.as_str()))
        .collect();
    assert_eq!(modules, vec![("app", "c11/0.3"), ("ext", "cpp20/0.1")]);
    let headers: Vec<&str> = ws.headers.iter().map(|h| h.logical_path.as_str()).collect();
    assert!(
        headers.contains(&"include/api.h"),
        "C headers must be captured: {headers:?}"
    );
    assert!(
        headers.contains(&"include/api.hpp"),
        "C++ headers must be captured: {headers:?}"
    );
}

#[test]
fn test_abi_manifest_06_v2_module_overrides_require_identical_identity() {
    ensure_profiles();
    let other = if HOST_TRIPLE == "aarch64-apple-darwin" {
        "x86_64-unknown-linux-gnu"
    } else {
        "aarch64-apple-darwin"
    };
    let triple = TempProject::new(
        "06a",
        &format!(
            "{{\"schema_version\":2,\"language_profile\":\"c11/0.3\",\"target\":\"native\",\
             \"target_triple\":\"{HOST_TRIPLE}\",\
             \"modules\":[\
               {{\"id\":\"app\",\"language_profile\":\"c11/0.3\",\"files\":[\"main.c\"],\
                 \"target_triple\":\"{other}\"}}\
             ]}}"
        ),
        &[("main.c", "int main(void) { return 0; }\n")],
    );
    let error = expect_error(&triple, "E-ABI-IDENT-MISMATCH");
    assert_eq!(error.stage, "link");
    assert!(
        error.message.contains("overrides target_triple"),
        "message must name the per-module override: {}",
        error.message
    );
    assert!(
        error.help.join(" ").contains("ABI-BOUND-15"),
        "help must name BOUND-15: {:?}",
        error.help
    );

    let abi = TempProject::new(
        "06b",
        &format!(
            "{{\"schema_version\":2,\"language_profile\":\"c11/0.3\",\"target\":\"native\",\
             \"target_triple\":\"{HOST_TRIPLE}\",\
             \"modules\":[\
               {{\"id\":\"app\",\"language_profile\":\"c11/0.3\",\"files\":[\"main.c\"],\
                 \"abi\":\"utiny.abi.v2\"}}\
             ]}}"
        ),
        &[("main.c", "int main(void) { return 0; }\n")],
    );
    let error = expect_error(&abi, "E-ABI-IDENT-MISMATCH");
    assert!(
        error.message.contains("overrides abi"),
        "message must name the per-module abi override: {}",
        error.message
    );
}
