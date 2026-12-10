//! P3.2e: the minilang C ABI export surface in mixed workspaces.
//!
//! A schema_version 2 workspace may pair a c11 module that owns main with a
//! minilang module that implements a pub function. The C ABI surface of the
//! program must expose that pub function under its plain name so the native
//! linker can resolve the extern declaration from the C side. This file pins
//! three behaviours:
//!
//! 1. a pub minilang function is callable from C (build + run),
//! 2. a private minilang function stays outside the C ABI surface,
//! 3. two minilang modules exporting the same plain name are a link-time
//!    symbol collision (E-ABI-SYMBOL-COLLISION), not a silent first-wins.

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

const ML_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"calc","language_profile":"minilang/0.1","files":["src/calc.mlang"]}]"#;
const ML_PRIVATE_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"calc","language_profile":"minilang/0.1","files":["src/calc.mlang"]}]"#;
const ML_COLLISION_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"util","language_profile":"minilang/0.1","files":["src/util.mlang"]},{"id":"calc","language_profile":"minilang/0.1","files":["src/calc.mlang"]}]"#;

const ML_MAIN_C: &str = r#"extern int ml_double(int x);

int main(void) {
    return ml_double(20) == 41 ? 0 : 1;
}
"#;

const ML_PRIVATE_MAIN_C: &str = r#"extern int ml_secret(int x);

int main(void) {
    return ml_secret(1) == 2 ? 0 : 1;
}
"#;

const ML_COLLISION_MAIN_C: &str = r#"extern int scale(int x);

int main(void) {
    return scale(1) == 2 ? 0 : 1;
}
"#;

const ML_CALC_MLANG: &str = r#"module calc;

pub fn ml_double(x: i32) -> i32 {
    return x * 2 + 1;
}
"#;

const ML_PRIVATE_CALC_MLANG: &str = r#"module calc;

fn ml_secret(x: i32) -> i32 {
    return x * 2;
}
"#;

const ML_UTIL_MLANG: &str = r#"module util;

pub fn scale(x: i32) -> i32 {
    return x + 1;
}
"#;

const ML_CALC_SCALE_MLANG: &str = r#"module calc;

pub fn scale(x: i32) -> i32 {
    return x + 2;
}
"#;

/// The builtin frontend registry self-registers every profile on first use.
fn ensure_profiles() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = utiny_frontends::registry::FrontendRegistry::builtin();
    });
}

fn manifest(modules: &str, target: &str, triple: Option<&str>) -> String {
    let triple_field = triple
        .map(|t| format!(r#""target_triple":"{t}","#))
        .unwrap_or_default();
    format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"{target}",{triple_field}"entry_module":"app","include_dirs":["include"],"stdlib":true,"modules":{modules}}}"#
    )
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, manifest: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-abi-mixed-ml-{tag}-{}-{}",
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
fn test_abi_mixed_ml_01_c_main_calls_pub_minilang_function() {
    ensure_profiles();
    let p = TempProject::new(
        "01",
        &manifest(ML_MODULES, "native", Some(HOST_TRIPLE)),
        &[("src/main.c", ML_MAIN_C), ("src/calc.mlang", ML_CALC_MLANG)],
    );
    let input = p.load();
    let session = Session::new();
    let request = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p.path(".cache")),
        ..NativeBuildRequest::default()
    };
    let exe = p.path("app.bin");
    session
        .build_native_artifact(&input, &exe, &request)
        .expect("mixed C main + minilang pub fn must build");
    let run = Command::new(&exe)
        .output()
        .expect("run mixed C + minilang exe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "C main must observe ml_double(20) == 41; stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn test_abi_mixed_ml_02_private_minilang_function_stays_off_c_abi() {
    ensure_profiles();
    let p = TempProject::new(
        "02",
        &manifest(ML_PRIVATE_MODULES, "native", Some(HOST_TRIPLE)),
        &[
            ("src/main.c", ML_PRIVATE_MAIN_C),
            ("src/calc.mlang", ML_PRIVATE_CALC_MLANG),
        ],
    );
    let input = p.load();
    let session = Session::new();
    let request = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        cache_dir: Some(p.path(".cache")),
        ..NativeBuildRequest::default()
    };
    let report = session
        .build_native_artifact(&input, &p.path("app.bin"), &request)
        .expect_err("a private minilang fn must not resolve a C extern");
    let hit = report
        .diagnostics
        .iter()
        .find(|d| {
            d.code == "E-ABI-SYMBOL-NOT-EXPORTED"
                || d.code == "E-LINK-UNRESOLVED-SYMBOL"
                || d.code == "E-NATIVE-LINKER-FAILED"
        })
        .expect("diagnostics must name the unresolved C import");
    assert!(
        hit.message.contains("ml_secret"),
        "diagnostic must name the private symbol: {}",
        hit.message
    );
}

#[test]
fn test_abi_mixed_ml_03_same_name_pub_fns_are_a_collision() {
    ensure_profiles();
    let p = TempProject::new(
        "03",
        &manifest(ML_COLLISION_MODULES, "utiny-vm64-v2", None),
        &[
            ("src/main.c", ML_COLLISION_MAIN_C),
            ("src/util.mlang", ML_UTIL_MLANG),
            ("src/calc.mlang", ML_CALC_SCALE_MLANG),
        ],
    );
    let input = p.load();
    let session = Session::new();
    let report = session
        .build_project_artifact(&input, &p.path("app.utir"))
        .expect_err("two same-name pub exports must be a link-time collision");
    let hit = report
        .diagnostics
        .iter()
        .find(|d| d.code == "E-ABI-SYMBOL-COLLISION")
        .expect("linker must reject same-name public exports");
    assert_eq!(hit.stage, "link");
    assert!(
        hit.message.contains("scale"),
        "message must name the colliding symbol: {}",
        hit.message
    );
}
