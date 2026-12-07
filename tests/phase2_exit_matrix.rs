//! Phase 2 exit matrix: one minimal representative program per builtin profile.
//!
//! The matrix walks the real pipeline
//! `FrontendRegistry::builtin()` -> `Session::build` ->
//! `lower_compiled_program_to_lir` (which runs `verify_lir_ssa` on every
//! produced function) for all 12 registered profiles: C0, Go0, C11-v2,
//! Go1-v2, C11-v3, Go1-v3, C23-v4, Go1.27-v4, MiniLang, Py3, C++20 and
//! Rust2024.
//!
//! `harness_self_check` always runs: it proves every profile is registered and
//! that the representative input can be materialised under a unique temp dir.
//! The per-profile `exit_*` tests are the Phase 2 exit targets. Targets that
//! are not yet reachable are `#[ignore]`d with the current blocking stage so the
//! default suite stays green while `-- --ignored` exposes the real gap.
//!
//! Current status (2026-12-07):
//! - reachable (12): every registered profile reaches SSA LIR. c11-v2,
//!   go1-v2, c11-v3, go1-v3, c23-v4, go1.27-v4, minilang, py3, cpp20 and
//!   rust2024 lower directly from IR v2; c0 and go0 lower through the
//!   documented v1->v2 lift bridge. Their artifact format stays
//!   `utiny.ir.v1` and their execution stays on the v1 VM: the bridge is a
//!   lowering path, not a migration of the 0.1 compatibility contract.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::driver::{lower_compiled_program_to_lir, lower_to_lir};
use utiny_compiler::ir::v2::artifact::ARTIFACT_FORMAT_V2;
use utiny_compiler::project::{
    C0_PROFILE, C11_PROFILE, C11_V3_PROFILE, C23_V4_PROFILE, CPP20_PROFILE, GO0_PROFILE,
    GO1_27_V4_PROFILE, GO1_PROFILE, GO1_V3_PROFILE, IrVersion, PY3_PROFILE, RUST2024_PROFILE,
    TARGET, TARGET_VM64_V2,
};
use utiny_compiler::{
    BuildOutcome, CompiledProgram, DiagnosticReport, FrontendRegistry, ProjectInput, Session,
};
use utiny_lir::LirFunction;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// How the representative project declares its sources.
#[derive(Clone, Copy)]
enum ManifestShape {
    /// Pre-0.3 profiles: `language_profile`/`target`/`files` only.
    Files,
    /// v3 profiles that accept `stdlib` next to a plain file list.
    FilesWithStdlib,
    /// v3 workspace manifest with an explicit `main` module.
    Modules { stdlib: bool },
}

struct ExitCase {
    /// Stable id used in temp-dir names and test names.
    id: &'static str,
    profile: &'static str,
    target: &'static str,
    ir_version: IrVersion,
    /// Source path relative to the project root.
    filename: &'static str,
    source: &'static str,
    manifest: ManifestShape,
}

const CASES: [ExitCase; 12] = [
    ExitCase {
        id: "c0",
        profile: C0_PROFILE,
        target: TARGET,
        ir_version: IrVersion::V1,
        filename: "main.c0",
        source: "int main(void) {\n    return 6;\n}\n",
        manifest: ManifestShape::Files,
    },
    ExitCase {
        id: "go0",
        profile: GO0_PROFILE,
        target: TARGET,
        ir_version: IrVersion::V1,
        filename: "main.go0",
        source: "package main\n\nfunc main() {\n}\n",
        manifest: ManifestShape::Files,
    },
    ExitCase {
        id: "c11-v2",
        profile: C11_PROFILE,
        target: TARGET_VM64_V2,
        ir_version: IrVersion::V2,
        filename: "main.c",
        source: "int main(void) {\n    return 6;\n}\n",
        manifest: ManifestShape::Files,
    },
    ExitCase {
        id: "go1-v2",
        profile: GO1_PROFILE,
        target: TARGET_VM64_V2,
        ir_version: IrVersion::V2,
        filename: "main.go",
        source: "package main\n\nfunc main() {\n}\n",
        manifest: ManifestShape::Files,
    },
    ExitCase {
        id: "c11-v3",
        profile: C11_V3_PROFILE,
        target: TARGET_VM64_V2,
        ir_version: IrVersion::V2,
        filename: "main.c",
        source: "int main(void) {\n    return 6;\n}\n",
        manifest: ManifestShape::Modules { stdlib: true },
    },
    ExitCase {
        id: "go1-v3",
        profile: GO1_V3_PROFILE,
        target: TARGET_VM64_V2,
        ir_version: IrVersion::V2,
        filename: "main.go",
        source: "package main\n\nfunc main() {\n}\n",
        manifest: ManifestShape::Modules { stdlib: true },
    },
    ExitCase {
        id: "c23-v4",
        profile: C23_V4_PROFILE,
        target: TARGET_VM64_V2,
        ir_version: IrVersion::V2,
        filename: "main.c",
        source: "int main(void) {\n    return 6;\n}\n",
        manifest: ManifestShape::Modules { stdlib: true },
    },
    ExitCase {
        id: "go1.27-v4",
        profile: GO1_27_V4_PROFILE,
        target: TARGET_VM64_V2,
        ir_version: IrVersion::V2,
        filename: "main.go",
        source: "package main\n\nfunc main() {\n}\n",
        manifest: ManifestShape::Modules { stdlib: true },
    },
    ExitCase {
        id: "minilang",
        profile: "minilang/0.1",
        target: TARGET_VM64_V2,
        ir_version: IrVersion::V2,
        filename: "main.mlang",
        source: "module main;\n\npub fn main() -> i32 {\n    return 6;\n}\n",
        manifest: ManifestShape::Modules { stdlib: false },
    },
    ExitCase {
        id: "py3",
        profile: PY3_PROFILE,
        target: TARGET_VM64_V2,
        ir_version: IrVersion::V2,
        filename: "main.py",
        source: "x = 6\nprint(x)\n",
        manifest: ManifestShape::FilesWithStdlib,
    },
    ExitCase {
        id: "cpp20",
        profile: CPP20_PROFILE,
        target: TARGET_VM64_V2,
        ir_version: IrVersion::V2,
        filename: "main.cpp",
        source: "int main() {\n    int x = 6;\n    return x;\n}\n",
        manifest: ManifestShape::FilesWithStdlib,
    },
    ExitCase {
        id: "rust2024",
        profile: RUST2024_PROFILE,
        target: TARGET_VM64_V2,
        ir_version: IrVersion::V2,
        filename: "src/main.rs",
        source: "fn main() {\n    let x: i32 = 6;\n    let _y: i32 = x + 1;\n}\n",
        manifest: ManifestShape::Modules { stdlib: false },
    },
];

fn manifest_json(case: &ExitCase) -> String {
    match case.manifest {
        ManifestShape::Files => serde_json::json!({
            "language_profile": case.profile,
            "target": case.target,
            "files": [case.filename],
        }),
        ManifestShape::FilesWithStdlib => serde_json::json!({
            "language_profile": case.profile,
            "target": case.target,
            "files": [case.filename],
            "stdlib": true,
        }),
        ManifestShape::Modules { stdlib } => serde_json::json!({
            "language_profile": case.profile,
            "target": case.target,
            "stdlib": stdlib,
            "modules": [{ "id": "main", "files": [case.filename] }],
        }),
    }
    .to_string()
}

/// Isolated project tree under the OS temp dir; removed on drop.
struct TempProject {
    root: PathBuf,
}

impl TempProject {
    fn new(tag: &str, case: &ExitCase) -> Self {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "utiny-phase2-exit-{tag}-{}-{sequence}",
            std::process::id()
        ));
        if root.exists() {
            fs::remove_dir_all(&root).expect("clean stale phase2 temp project");
        }
        fs::create_dir_all(&root).expect("create phase2 temp project dir");
        let source_path = root.join(case.filename);
        if let Some(parent) = source_path.parent() {
            fs::create_dir_all(parent).expect("create source parent dir");
        }
        fs::write(&source_path, case.source).expect("write representative source");
        fs::write(root.join("project.json"), manifest_json(case)).expect("write project.json");
        Self { root }
    }

    fn input(&self) -> ProjectInput {
        ProjectInput::from_manifest_file(self.root.join("project.json"))
            .expect("phase2 representative manifest must load")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn summarize_report(report: &DiagnosticReport) -> String {
    match report.diagnostics.first() {
        Some(diagnostic) => format!(
            "{} [{}] {}",
            diagnostic.code, diagnostic.stage, diagnostic.message
        ),
        None => "<no diagnostics>".to_owned(),
    }
}

fn build(case: &ExitCase) -> Result<BuildOutcome, DiagnosticReport> {
    // Select the profile through the builtin registry first: the matrix must
    // fail loudly if a future registry bump drops one of the 12 profiles.
    // `Session::registry()` falls back to this same builtin registry, so the
    // build below runs the real FrontendRegistry -> frontend -> IR chain.
    let registry = FrontendRegistry::builtin();
    assert!(
        registry.get(case.profile).is_some(),
        "profile {} ({}) is not registered by FrontendRegistry::builtin()",
        case.id,
        case.profile
    );
    let project = TempProject::new("build", case);
    let input = project.input();
    Session::new().build(&input)
}

/// Lowers whichever IR version the build produced.
///
/// IR v1 by design: c0 and go0 keep the 0.1 artifact format and the v1 VM, so
/// the Phase 2 exit reaches LIR through the documented lift bridge instead.
fn lower_program(
    outcome: &BuildOutcome,
    case: &ExitCase,
) -> Result<Vec<LirFunction>, DiagnosticReport> {
    match &outcome.program {
        CompiledProgram::V2(verified) => lower_to_lir(verified),
        CompiledProgram::V1(_) => lower_compiled_program_to_lir(&outcome.program, case.profile),
    }
}

/// The Phase 2 exit target: a profile must reach valid SSA LIR.
fn assert_exit_target(case: &ExitCase) {
    let outcome = build(case).unwrap_or_else(|report| {
        panic!(
            "Phase 2 exit target for {} ({}) not met: build failed before lowering. first diagnostic: {}",
            case.id,
            case.profile,
            summarize_report(&report)
        )
    });
    assert_eq!(
        outcome.target, case.target,
        "{} ({}) built for an unexpected target",
        case.id, case.profile
    );
    let produced = match &outcome.program {
        CompiledProgram::V1(_) => IrVersion::V1,
        CompiledProgram::V2(_) => IrVersion::V2,
    };
    assert_eq!(
        produced, case.ir_version,
        "{} ({}) built {:?} IR but the matrix expects {:?}",
        case.id, case.profile, produced, case.ir_version
    );
    let expected_format = match case.ir_version {
        IrVersion::V1 => "utiny.ir.v1",
        IrVersion::V2 => ARTIFACT_FORMAT_V2,
    };
    assert_eq!(
        outcome.artifact_format, expected_format,
        "{} ({}) produced an unexpected artifact format",
        case.id, case.profile
    );
    let functions = lower_program(&outcome, case).unwrap_or_else(|report| {
        panic!(
            "Phase 2 exit target for {} ({}) not met: IR -> LIR lowering failed. first diagnostic: {}",
            case.id,
            case.profile,
            summarize_report(&report)
        )
    });
    assert!(
        !functions.is_empty(),
        "Phase 2 exit target for {} ({}) not met: lowering produced no LIR functions",
        case.id,
        case.profile
    );
    for function in &functions {
        utiny_lir::verify_lir_ssa(function).unwrap_or_else(|diagnostic| {
            panic!(
                "verify_lir_ssa rejected lowered function {} for {} ({}): {} [{}]",
                function.name, case.id, case.profile, diagnostic.message, diagnostic.code
            )
        });
    }
}

#[test]
fn harness_self_check() {
    let registry = FrontendRegistry::builtin();
    let registered = registry.profiles();
    assert!(
        registered.len() >= CASES.len(),
        "registry exposes only {} profiles, matrix covers {}",
        registered.len(),
        CASES.len()
    );
    for case in &CASES {
        let frontend = registry.get(case.profile).unwrap_or_else(|| {
            panic!(
                "profile {} ({}) is not registered by FrontendRegistry::builtin(); registered: {:?}",
                case.id, case.profile, registered
            )
        });
        let descriptor = frontend.descriptor();
        assert_eq!(descriptor.profile, case.profile);
        assert_eq!(
            descriptor.ir_version, case.ir_version,
            "{} ({}) declares {:?} but the matrix expects {:?}",
            case.id, case.profile, descriptor.ir_version, case.ir_version
        );
        assert_eq!(
            descriptor.target, case.target,
            "{} ({}) declares target {} but the matrix drives {}",
            case.id, case.profile, descriptor.target, case.target
        );

        let project = TempProject::new("self-check", case);
        let source_path = project.root.join(case.filename);
        let written = fs::read_to_string(&source_path).unwrap_or_else(|error| {
            panic!("{} source missing at {source_path:?}: {error}", case.id)
        });
        assert_eq!(
            written, case.source,
            "{} source was not round-tripped",
            case.id
        );
        let input = project.input();
        assert_eq!(input.manifest.language_profile, case.profile);
        assert_eq!(input.manifest.target, case.target);
        assert_eq!(input.manifest.files, vec![case.filename.to_owned()]);
    }
}

/// Generate one exit test per profile. `ignore = "..."` marks an unreached
/// Phase 2 target; the reason names the current blocking stage so
/// `cargo test -- --ignored` reports the real gap instead of a bare skip.
macro_rules! exit_target {
    ($test:ident, $index:expr, ignore = $reason:literal) => {
        #[test]
        #[ignore = $reason]
        fn $test() {
            assert_exit_target(&CASES[$index]);
        }
    };
    ($test:ident, $index:expr) => {
        #[test]
        fn $test() {
            assert_exit_target(&CASES[$index]);
        }
    };
}

// IR v1 profiles: build -> lift_v1 bridge -> IR v2 -> lower_to_lir -> verify_lir_ssa.
exit_target!(exit_c0, 0);
exit_target!(exit_go0, 1);

// Reached exits: build -> IR -> lower_to_lir -> verify_lir_ssa.
exit_target!(exit_c11_v2, 2);
exit_target!(exit_go1_v2, 3);
exit_target!(exit_c11_v3, 4);
exit_target!(exit_go1_v3, 5);
exit_target!(exit_c23_v4, 6);
exit_target!(exit_go1_27_v4, 7);
exit_target!(exit_minilang, 8);
exit_target!(exit_py3, 9);

exit_target!(exit_cpp20, 10);
exit_target!(exit_rust2024, 11);
