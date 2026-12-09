//! ABI-BOUND-13/14 + SPEC-ABI-001 7.5 (P3.2f): a schema_version 2 manifest may
//! run `go_mod` / `compile_commands` discovery; the discovered packages or
//! translation units become schema_version 2 modules of the discovered
//! language profile, carrying the workspace abi id and target triple.
//! v1 discovery must keep byte-identical behavior.

use std::fs;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{Diagnostic, ProjectInput};
use utiny_core::workspace::DiscoveryMode;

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
            "utiny-abi-manifest-v2-discovery-{tag}-{}-{}",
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

    fn go_mod(tag: &str, manifest: &str) -> Self {
        Self::new(
            tag,
            manifest,
            &[
                ("go.mod", "module example.com/demo\n\ngo 1.21\n"),
                ("main.go", "package main\n\nfunc main() {}\n"),
                ("sub/aux.go", "package sub\n\nfunc Aux() int { return 1 }\n"),
            ],
        )
    }

    fn compile_commands(tag: &str, manifest: &str) -> Self {
        let project = Self::new(
            tag,
            manifest,
            &[
                ("include/cfg.h", "#define SCALE 3\nint helper(int x);\n"),
                ("src/helper.c", "int helper(int x) { return x * 2; }\n"),
                ("src/main.c", "int main(void) { return 0; }\n"),
            ],
        );
        let root_str = project
            .0
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        fs::write(
            project.0.join("compile_commands.json"),
            format!(
                r#"[
  {{"directory": "{root_str}", "file": "src/main.c", "arguments": ["clang", "-std=c11", "-Iinclude", "-DMODE=2", "-O2", "-c", "src/main.c"]}},
  {{"directory": "{root_str}", "file": "src/helper.c", "command": "clang -std=c11 -I include -DFLAG -c src/helper.c"}}
]"#
            ),
        )
        .expect("write compile_commands.json");
        project
    }

    fn load(&self) -> Result<ProjectInput, Box<Diagnostic>> {
        ensure_profiles();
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

// P3.2f-01: v2 go_mod discovery fills the v2 workspace identity and the
// discovered per-module profiles; repeated loads stay deterministic.
#[test]
fn test_v2_go_mod_discovery_loads_v2_identity_and_profiles() {
    let p = TempProject::go_mod(
        "01",
        &format!(
            "{{\"schema_version\":2,\"language_profile\":\"go1/0.3\",\"target\":\"native\",\"target_triple\":\"{HOST_TRIPLE}\",\"discovery\":\"go_mod\"}}"
        ),
    );
    let input = p.load().expect("v2 go_mod discovery must load");
    assert_eq!(input.manifest.language_profile, "go1/0.3");
    assert_eq!(input.manifest.target, "utiny-vm64-v2");
    let cfg = input.workspace.as_ref().expect("v2 workspace config");
    assert_eq!(cfg.discovery, DiscoveryMode::GoMod);
    assert_eq!(cfg.schema_version, Some(2));
    assert_eq!(cfg.abi.as_deref(), Some("utiny.abi.v1"));
    assert_eq!(cfg.target_triple.as_deref(), Some(HOST_TRIPLE));
    assert_eq!(cfg.modules.len(), 2);
    assert!(cfg.modules.iter().all(|m| m.language_profile == "go1/0.3"));
    let ids: Vec<String> = cfg.modules.iter().map(|m| m.id.clone()).collect();
    assert!(ids.contains(&"example.com/demo".to_owned()));
    assert!(ids.contains(&"example.com/demo/sub".to_owned()));

    let ws = input
        .capture_workspace()
        .expect("capture v2 go_mod workspace");
    assert_eq!(ws.modules.len(), 2);
    assert!(ws.modules.iter().all(|m| m.language_profile == "go1/0.3"));

    let input2 = p.load().expect("reload must stay deterministic");
    let ws2 = input2.capture_workspace().expect("capture 2");
    assert_eq!(ws.snapshot.id, ws2.snapshot.id);
}

// P3.2f-02: v2 discovery honors manifest stdlib and entry_module.
#[test]
fn test_v2_go_mod_discovery_honors_stdlib_and_entry_module() {
    let p = TempProject::go_mod(
        "02",
        &format!(
            "{{\"schema_version\":2,\"language_profile\":\"go1/0.3\",\"target\":\"native\",\"target_triple\":\"{HOST_TRIPLE}\",\"discovery\":\"go_mod\",\"stdlib\":false,\"entry_module\":\"example.com/demo/sub\"}}"
        ),
    );
    let input = p.load().expect("v2 go_mod discovery must load");
    let cfg = input.workspace.as_ref().expect("v2 workspace config");
    assert!(!cfg.stdlib);
    assert_eq!(cfg.entry_module.as_deref(), Some("example.com/demo/sub"));
    assert_eq!(input.manifest.language_profile, "go1/0.3");
}

// P3.2f-03: an entry_module that names no discovered module is rejected.
#[test]
fn test_v2_go_mod_discovery_rejects_unknown_entry_module() {
    let p = TempProject::go_mod(
        "03",
        &format!(
            "{{\"schema_version\":2,\"language_profile\":\"go1/0.3\",\"target\":\"native\",\"target_triple\":\"{HOST_TRIPLE}\",\"discovery\":\"go_mod\",\"entry_module\":\"example.com/nope\"}}"
        ),
    );
    expect_error(&p, "E-PROJECT-MANIFEST");
}

// P3.2f-04: discovery cannot be combined with explicit modules or files.
#[test]
fn test_v2_go_mod_discovery_rejects_conflicting_fields() {
    let modules = TempProject::go_mod(
        "04a",
        &format!(
            "{{\"schema_version\":2,\"language_profile\":\"go1/0.3\",\"target\":\"native\",\"target_triple\":\"{HOST_TRIPLE}\",\"discovery\":\"go_mod\",\"modules\":[{{\"id\":\"m\",\"files\":[\"main.go\"]}}]}}"
        ),
    );
    expect_error(&modules, "E-PROJECT-MANIFEST");

    let files = TempProject::go_mod(
        "04b",
        &format!(
            "{{\"schema_version\":2,\"language_profile\":\"go1/0.3\",\"target\":\"native\",\"target_triple\":\"{HOST_TRIPLE}\",\"discovery\":\"go_mod\",\"files\":[\"main.go\"]}}"
        ),
    );
    expect_error(&files, "E-PROJECT-MANIFEST");
}

// P3.2f-05: the manifest profile must match the discovered profile.
#[test]
fn test_v2_go_mod_discovery_rejects_profile_mismatch() {
    let p = TempProject::go_mod(
        "05",
        &format!(
            "{{\"schema_version\":2,\"language_profile\":\"c11/0.3\",\"target\":\"native\",\"target_triple\":\"{HOST_TRIPLE}\",\"discovery\":\"go_mod\"}}"
        ),
    );
    let error = expect_error(&p, "E-PROJECT-MANIFEST");
    assert!(
        error.message.contains("go1/0.3"),
        "diagnostic must name the discovered profile: {error:?}"
    );
}

// P3.2f-06: v2 compile_commands discovery carries v2 identity and per-TU
// defines/includes with discovered profiles.
#[test]
fn test_v2_compile_commands_discovery_loads_v2_identity() {
    let p = TempProject::compile_commands(
        "06",
        &format!(
            "{{\"schema_version\":2,\"language_profile\":\"c11/0.3\",\"target\":\"native\",\"target_triple\":\"{HOST_TRIPLE}\",\"discovery\":\"compile_commands\"}}"
        ),
    );
    let input = p.load().expect("v2 compile_commands discovery must load");
    assert_eq!(input.manifest.language_profile, "c11/0.3");
    assert_eq!(input.manifest.target, "utiny-vm64-v2");
    let cfg = input.workspace.as_ref().expect("v2 workspace config");
    assert_eq!(cfg.discovery, DiscoveryMode::CompileCommands);
    assert_eq!(cfg.schema_version, Some(2));
    assert_eq!(cfg.abi.as_deref(), Some("utiny.abi.v1"));
    assert_eq!(cfg.target_triple.as_deref(), Some(HOST_TRIPLE));
    assert_eq!(cfg.modules.len(), 2);
    assert!(cfg.modules.iter().all(|m| m.language_profile == "c11/0.3"));
    let main = cfg
        .modules
        .iter()
        .find(|m| m.id == "src/main.c")
        .expect("src/main.c module");
    assert_eq!(main.defines.get("MODE").map(String::as_str), Some("2"));
    assert!(main.include_dirs.contains(&"include".to_owned()));

    let ws = input.capture_workspace().expect("capture v2 cc workspace");
    assert!(ws.headers.iter().any(|h| h.logical_path == "include/cfg.h"));
    assert_eq!(ws.modules.len(), 2);
}

// P3.2f-07: discovery modes without a v2 adapter stay rejected with guidance.
#[test]
fn test_v2_unsupported_discovery_modes_stay_rejected() {
    let p = TempProject::new(
        "07",
        "{\"schema_version\":2,\"language_profile\":\"go1/0.3\",\"target\":\"utiny-vm64-v2\",\"discovery\":\"pyproject\"}",
        &[],
    );
    let error = expect_error(&p, "E-PROJECT-MANIFEST");
    assert!(
        error.message.contains("go_mod"),
        "diagnostic must name the supported modes: {error:?}"
    );
}

// P3.2f-08: v1 go_mod discovery keeps the v1 shape (BOUND-13).
#[test]
fn test_v1_go_mod_discovery_unchanged() {
    let p = TempProject::go_mod(
        "08",
        "{\"language_profile\":\"go1/0.3\",\"target\":\"utiny-vm64-v2\",\"discovery\":\"go_mod\"}",
    );
    let input = p.load().expect("v1 go_mod discovery must load");
    let cfg = input.workspace.as_ref().expect("v1 workspace config");
    assert_eq!(cfg.discovery, DiscoveryMode::GoMod);
    assert_eq!(cfg.schema_version, None);
    assert_eq!(cfg.abi, None);
    assert_eq!(cfg.target_triple, None);
    assert!(cfg.stdlib);
    assert!(cfg.modules.iter().all(|m| m.language_profile.is_empty()));
}
