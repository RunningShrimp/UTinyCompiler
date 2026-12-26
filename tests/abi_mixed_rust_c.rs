//! P3.2c: mixed Rust + C modular workspaces.
//!
//! The rust2024 frontend previously only offered a whole-project pipeline, so a
//! rust module could not join a mixed workspace (the mixed engine rejects any
//! profile whose frontend is not ModularV2 with E-ABI-MIXED-UNSUPPORTED,
//! ABI-BOUND-16). This test pins the ModularV2 unit path: a self-contained
//! rust crate compiles into a utiny.abi.v1 module whose pub fns become public
//! exports (plain symbol names per SPEC-ABI-001 11.2), private fns stay
//! hidden, and a C main drives the rust module through the native linker.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend::spi::EmitKind;
use utiny_compiler::ProjectInput;
use utiny_driver::Session;
use utiny_driver::artifact_io::NativeBuildRequest;

// The container gate runs on aarch64-linux too: the triple must match the
// actual host or clang resolves the wrong multiarch sysroot headers.
const HOST_TRIPLE: &str = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (true, true) => "aarch64-apple-darwin",
    (false, true) => "aarch64-unknown-linux-gnu",
    (true, false) => "x86_64-apple-darwin",
    (false, false) => "x86_64-unknown-linux-gnu",
};

const RUST_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"calc","language_profile":"rust2024/0.1","files":["src/lib.rs"]}]"#;

const PURE_RUST_MODULES: &str =
    r#"[{"id":"solo","language_profile":"rust2024/0.1","files":["src/main.rs"]}]"#;

const PRIVATE_MODULES: &str = RUST_MODULES;

const RUST_LIB_RS: &str = r#"pub fn rust_checksum(value: i32) -> i32 {
    value * 2 + 1
}
"#;

const RUST_PRIVATE_LIB_RS: &str = r#"fn rust_checksum(value: i32) -> i32 {
    value * 2 + 1
}
"#;

const RUST_MAIN_C: &str = r#"extern int rust_checksum(int value);

int main(void) {
    if (rust_checksum(20) != 41) {
        return 1;
    }
    return 0;
}
"#;

const RUST_PURE_MAIN_RS: &str = r#"fn main() {
    let x = 6;
    let y = x * 7;
}
"#;

/// The builtin frontend registry self-registers every profile on first use.
fn ensure_profiles() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = utiny_frontends::registry::FrontendRegistry::builtin();
    });
}

fn manifest(modules: &str, target: &str, triple: Option<&str>, entry: &str) -> String {
    let triple_field = triple
        .map(|t| format!(r#""target_triple":"{t}","#))
        .unwrap_or_default();
    format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"{target}",{triple_field}"entry_module":"{entry}","include_dirs":["include"],"stdlib":true,"modules":{modules}}}"#
    )
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, manifest: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-abi-mixed-rust-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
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

    fn load(&self) -> ProjectInput {
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("manifest must load")
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn test_abi_mixed_rust_01_builds_and_runs_c_main_with_rust_module() {
    ensure_profiles();
    let p = TempProject::new(
        "01",
        &manifest(RUST_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[("src/lib.rs", RUST_LIB_RS), ("src/main.c", RUST_MAIN_C)],
    );
    let input = p.load();
    let out = Session::new().check(&input);
    assert!(
        out.ok,
        "rust module must compile as a ModularV2 unit; diagnostics: {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("{} {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
    let exe = p.path("app.bin");
    let session = Session::new();
    let request = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p.path(".cache")),
        ..NativeBuildRequest::default()
    };
    session
        .build_native_artifact(&input, &exe, &request)
        .expect("mixed C + rust native build must succeed");
    let run = Command::new(&exe).output().expect("run mixed C + rust exe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "C main must observe rust_checksum(20) == 41; stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn test_abi_mixed_rust_02_pure_rust_workspace_still_checks() {
    ensure_profiles();
    let p = TempProject::new(
        "02",
        &manifest(PURE_RUST_MODULES, "native", Some(HOST_TRIPLE), "solo"),
        &[("src/main.rs", RUST_PURE_MAIN_RS)],
    );
    let input = p.load();
    let out = Session::new().check(&input);
    assert!(
        out.ok,
        "a pure rust workspace must keep compiling; diagnostics: {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("{} {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
}

#[test]
fn test_abi_mixed_rust_03_private_fn_is_not_exported() {
    ensure_profiles();
    let p = TempProject::new(
        "03",
        &manifest(PRIVATE_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[
            ("src/lib.rs", RUST_PRIVATE_LIB_RS),
            ("src/main.c", RUST_MAIN_C),
        ],
    );
    let input = p.load();
    let session = Session::new();
    let exe = p.path("app.bin");
    let request = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p.path(".cache")),
        ..NativeBuildRequest::default()
    };
    let err = session
        .build_native_artifact(&input, &exe, &request)
        .expect_err("a private rust fn must not satisfy the C extern");
    let text = format!("{:?}", err);
    // The unresolved extern surfaces either as a structured link diagnostic or
    // as the native linker failure carrying the undefined symbol.
    assert!(
        text.contains("E-LINK-UNRESOLVED-SYMBOL")
            || text.contains("E-ABI-SYMBOL-NOT-EXPORTED")
            || (text.contains("E-NATIVE-LINKER-FAILED") && text.contains("rust_checksum")),
        "linker must report the missing export, got: {text}"
    );
}
