//! P3.2b ABI-BOUND-16: mixed-language modular workspaces.
//!
//! A schema_version 2 workspace may list modules with different language
//! profiles. The driver compiles each language group with its own ModularSsaV3
//! or NativeBridge frontend and joins the modules through utiny.abi.v1. This test
//! builds a real C + C++ program (C owns main, C++ owns an extern "C"
//! implementation), a C + synthetic program, rejects a profile whose frontend
//! lacks a valid SsaUnitCompiler implementation, and pins --jobs determinism for the mixed path.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend_llvm::spi::EmitKind;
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

const CPP_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"plugin","language_profile":"cpp20/0.1","files":["src/impl.cpp"]}]"#;
const C23_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"cplug","language_profile":"c23/0.4","files":["src/plugin.c"]}]"#;
// go1.27/0.4 migrated to NativeBridge in 3B.2, so the negative fixture registers
// a custom WholeProjectV2 mock frontend to keep exercising ABI-BOUND-16.
const WHOLE_MOCK_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"svc","language_profile":"mock-whole/0.1","files":["src/svc.mock"]}]"#;

const API_H: &str = r#"#ifndef ABI_MIXED_API_H
#define ABI_MIXED_API_H

int cpp_twice(int value);
int c23_add10(int value);

#endif
"#;

const CPP_MAIN_C: &str = r#"#include "api.h"

int main(void) {
    if (cpp_twice(21) != 42) {
        return 1;
    }
    return 0;
}
"#;

const CPP_IMPL_CPP: &str = r#"namespace {
int twice(int value) { return value + value; }
}

extern "C" int cpp_twice(int value) { return twice(value); }
"#;

const C23_MAIN_C: &str = r#"#include "api.h"

int main(void) {
    if (c23_add10(32) != 42) {
        return 1;
    }
    return 0;
}
"#;

// C23-only syntax: a C11 frontend rejects constexpr, so this file proves the
// per-module profile dispatch rather than one frontend compiling every file.
const C23_PLUGIN_C: &str = r#"int c23_add10(int value) {
    constexpr int base = 10;
    return value + base;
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
            "utiny-abi-mixed-{tag}-{}-{}",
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

fn build_native(project: &TempProject, output: &Path, emit: EmitKind, jobs: usize) {
    let input = project.load();
    let session = Session::new().with_jobs(jobs);
    let request = NativeBuildRequest {
        emit,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        // The default cache dir lives under the current directory and is shared
        // by concurrently running tests, which races on the runtime object.
        cache_dir: Some(project.path(".cache")),
        ..NativeBuildRequest::default()
    };
    session
        .build_native_artifact(&input, output, &request)
        .expect("mixed native build must succeed");
}

fn cpp_files() -> Vec<(&'static str, &'static str)> {
    vec![
        ("include/api.h", API_H),
        ("src/main.c", CPP_MAIN_C),
        ("src/impl.cpp", CPP_IMPL_CPP),
    ]
}

fn c23_files() -> Vec<(&'static str, &'static str)> {
    vec![
        ("include/api.h", API_H),
        ("src/main.c", C23_MAIN_C),
        ("src/plugin.c", C23_PLUGIN_C),
    ]
}

#[test]
fn test_abi_mixed_01_builds_and_runs_c_main_with_cpp_module() {
    ensure_profiles();
    let p = TempProject::new(
        "01",
        &manifest(CPP_MODULES, "native", Some(HOST_TRIPLE)),
        &cpp_files(),
    );
    let exe = p.path("app.bin");
    build_native(&p, &exe, EmitKind::Executable, 1);
    let run = Command::new(&exe).output().expect("run mixed C + C++ exe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "C main must observe cpp_twice(21) == 42; stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn test_abi_mixed_02_dispatches_each_module_to_its_own_frontend() {
    ensure_profiles();
    let p = TempProject::new(
        "02",
        &manifest(C23_MODULES, "native", Some(HOST_TRIPLE)),
        &c23_files(),
    );
    let exe = p.path("app.bin");
    build_native(&p, &exe, EmitKind::Executable, 1);
    let run = Command::new(&exe)
        .output()
        .expect("run mixed C11 + C23 exe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "C11 main must observe c23_add10(32) == 42; stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn test_abi_mixed_03_rejects_a_profile_without_module_boundary() {
    use std::sync::Arc;
    use utiny_base::diagnostic_bag::DiagnosticBag;
    use utiny_base::workspace_model::{
        EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE, WorkspaceSnapshot,
    };
    use utiny_frontends::registry::FrontendRegistry;
    use utiny_frontends::spi::{
        CompilationMode, DiagnosticCatalog, FrontendDependencyGraph, FrontendMetadata,
        LanguageFrontend, WorkspaceDiscoverer,
    };

    struct WholeProjectMockFrontend;

    impl FrontendMetadata for WholeProjectMockFrontend {
        fn descriptor(&self) -> ProfileDescriptor {
            ProfileDescriptor {
                profile: "mock-whole/0.1".to_owned(),
                language_family: "mock-whole".to_owned(),
                target: TARGET_NATIVE.to_owned(),
                ir_version: IrVersion::V2,
                supports_workspace_manifest: true,
                allow_inserted_lex_spans: false,
                header_extensions: Vec::new(),
                source_extensions: vec![".mock".to_owned()],
                entry_policy: EntrySignaturePolicy::UnitReturn,
                supports_stdlib: false,
                supports_parallel_modules: false,
                supports_multi_error_recovery: false,
            }
        }

        fn compilation_mode(&self) -> CompilationMode {
            CompilationMode::ModularSsaV3
        }
    }

    impl WorkspaceDiscoverer for WholeProjectMockFrontend {
        fn extract_dependencies(
            &self,
            _ws: &WorkspaceSnapshot,
        ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
            Ok(FrontendDependencyGraph::default())
        }
    }

    impl DiagnosticCatalog for WholeProjectMockFrontend {}
    impl LanguageFrontend for WholeProjectMockFrontend {}

    let mut reg = FrontendRegistry::builtin_copy();
    reg.register(Arc::new(WholeProjectMockFrontend))
        .expect("register mock whole-project frontend");
    let reg = Arc::new(reg);

    let p = TempProject::new(
        "03",
        &manifest(WHOLE_MOCK_MODULES, "native", Some(HOST_TRIPLE)),
        &[
            ("include/api.h", API_H),
            ("src/main.c", CPP_MAIN_C),
            ("src/svc.mock", "entry\n"),
        ],
    );
    let input = ProjectInput::from_manifest_file_with_registry(p.path("project.json"), &reg)
        .expect("manifest must load with custom registry");
    let out = Session::new().with_registry(reg).check(&input);
    assert!(
        !out.ok,
        "a whole-project profile cannot join a mixed workspace"
    );
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-ABI-MIXED-UNSUPPORTED")
        .expect("mixed engine must reject non-modular profiles");
    assert_eq!(diagnostic.stage, "module_load");
    assert!(
        diagnostic.message.contains("ABI-BOUND-16"),
        "message must cite ABI-BOUND-16: {}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("mock-whole/0.1"),
        "message must name the offending profile: {}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("svc"),
        "message must name the offending module: {}",
        diagnostic.message
    );
}

#[test]
fn test_abi_mixed_04_jobs_do_not_change_llvm_ir_or_symbol_surface() {
    ensure_profiles();
    let p = TempProject::new(
        "04",
        &manifest(CPP_MODULES, "native", Some(HOST_TRIPLE)),
        &cpp_files(),
    );
    let serial = p.path("app-j1.ll");
    let parallel = p.path("app-j4.ll");
    build_native(&p, &serial, EmitKind::LlvmIr, 1);
    build_native(&p, &parallel, EmitKind::LlvmIr, 4);
    let serial_text = fs::read_to_string(&serial).expect("read serial llvm-ir");
    let parallel_text = fs::read_to_string(&parallel).expect("read parallel llvm-ir");
    assert_eq!(
        serial_text, parallel_text,
        "--jobs must not change mixed-language LLVM IR (ABI-CC-12)"
    );
    let has_def = serial_text
        .lines()
        .any(|line| line.starts_with("define ") && line.contains("i32 @cpp_twice("));
    assert!(
        has_def,
        "the C++ LLVM-18 IR definition for @cpp_twice must exist:\n{serial_text}"
    );
    assert!(
        !serial_text.contains(".utiny_internal"),
        "bridge LLVM-18 IR must not contain legacy .utiny_internal wrapper:\n{serial_text}"
    );
}
