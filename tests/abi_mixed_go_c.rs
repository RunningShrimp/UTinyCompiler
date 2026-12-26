//! P3.2d: mixed Go + C modular workspaces.
//!
//! The go1/0.3 frontend previously only offered a whole-project pipeline, so
//! a Go module could not join a mixed workspace (the mixed engine rejects
//! any profile whose frontend is not ModularV2 with E-ABI-MIXED-UNSUPPORTED,
//! ABI-BOUND-16). This test pins the ModularV2 unit path: a self-contained
//! Go package compiles into a utiny.abi.v1 module whose exported (capitalized)
//! top-level funcs become public exports (plain symbol names per SPEC-ABI-001
//! 11.2), package-private (lowercase) funcs stay off the C ABI, and a C main
//! drives the Go module through the native linker.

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

const GO_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"calc","language_profile":"go1/0.3","files":["src/calc.go"]}]"#;

const PURE_GO_MODULES: &str =
    r#"[{"id":"solo","language_profile":"go1/0.3","files":["src/main.go"]}]"#;

const PRIVATE_MODULES: &str = GO_MODULES;

const GO_CALC_GO: &str = r#"package calc

func GoDoub(v int) int {
	return v * 2 + 1
}
"#;

const GO_PRIVATE_CALC_GO: &str = r#"package calc

func goDoub(v int) int {
	return v * 2
}
"#;

// Go int is a signed 64-bit value on the vm64 target, so the C side must
// declare the extern with a matching 64-bit type.
const GO_MAIN_C: &str = r#"extern long long GoDoub(long long v);

int main(void) {
    if (GoDoub(20) != 41) {
        return 1;
    }
    return 0;
}
"#;

// T03 calls the package-private lowercase name on purpose: the Go frontend
// must not export it, so the native link has to fail on _goDoub.
const GO_PRIVATE_MAIN_C: &str = r#"extern long long goDoub(long long v);

int main(void) {
    return (int)goDoub(1);
}
"#;

const GO_PURE_MAIN_GO: &str = r#"package main

func main() {
	x := 6
	y := x * 7
	_ = y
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
            "utiny-abi-mixed-go-{tag}-{}-{}",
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
fn test_abi_mixed_go_01_builds_and_runs_c_main_with_go_module() {
    ensure_profiles();
    let p = TempProject::new(
        "01",
        &manifest(GO_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[("src/calc.go", GO_CALC_GO), ("src/main.c", GO_MAIN_C)],
    );
    let input = p.load();
    let out = Session::new().check(&input);
    assert!(
        out.ok,
        "go module must compile as a ModularV2 unit; diagnostics: {:?}",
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
        .expect("mixed C + Go native build must succeed");
    let run = Command::new(&exe).output().expect("run mixed C + Go exe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "C main must observe GoDoub(20) == 41; stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn test_abi_mixed_go_02_pure_go_workspace_still_checks() {
    ensure_profiles();
    let p = TempProject::new(
        "02",
        &manifest(PURE_GO_MODULES, "native", Some(HOST_TRIPLE), "solo"),
        &[("src/main.go", GO_PURE_MAIN_GO)],
    );
    let input = p.load();
    let out = Session::new().check(&input);
    assert!(
        out.ok,
        "a pure go workspace must keep compiling; diagnostics: {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("{} {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
}

#[test]
fn test_abi_mixed_go_03_private_fn_is_not_exported() {
    ensure_profiles();
    let p = TempProject::new(
        "03",
        &manifest(PRIVATE_MODULES, "native", Some(HOST_TRIPLE), "app"),
        &[
            ("src/calc.go", GO_PRIVATE_CALC_GO),
            ("src/main.c", GO_PRIVATE_MAIN_C),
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
        .expect_err("a package-private go fn must not satisfy the C extern");
    let text = format!("{:?}", err);
    // The unresolved extern surfaces either as a structured link diagnostic or
    // as the native linker failure carrying the undefined symbol.
    assert!(
        text.contains("E-LINK-UNRESOLVED-SYMBOL")
            || text.contains("E-ABI-SYMBOL-NOT-EXPORTED")
            || (text.contains("E-NATIVE-LINKER-FAILED") && text.contains("goDoub")),
        "linker must report the missing export, got: {text}"
    );
}
