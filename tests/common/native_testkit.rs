//! Shared helpers for the 0.8 Phase 2 P2-4 backend tests: build a project
//! through the native driver with a selected `CodegenBackend`, run the native
//! binary and compare it with the utiny-vm64-v2 VM (the oracle).
//!
//! Every child process is started as one fixed literal program plus an argv
//! array - no shell, no command string. The binary to run is a single argv
//! entry holding an absolute path.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use utiny_compiler::{ProjectInput, Session};
use utiny_core::diagnostic::Diagnostic;
use utiny_driver::artifact_io::NativeBuildRequest;

/// Temporary project directory cleaned up on drop.
pub struct TempProject(pub PathBuf);

impl TempProject {
    pub fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-native-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    pub fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The stack-IR-v2-consuming `llvm-ir` backend.
pub const LLVM_IR_BACKEND: &str = "llvm-ir";
/// Exit status of a native binary that hit a runtime fault.
pub const NATIVE_TRAP_EXIT: i32 = 1;

const TRAP_MARKER: &str = "utiny runtime trap: ";

#[derive(Debug, Clone)]
pub struct NativeRun {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// What a native build did: ran the binary, or failed with its first diagnostic.
#[derive(Debug)]
pub enum NativeOutcome {
    Run(NativeRun),
    Failed(Box<Diagnostic>),
}

/// A native build request naming the backend (e.g. `llvm-ir`).
pub fn native_request(
    backend: &str,
    opt_level: u8,
    safety_checks: bool,
    cache_dir: &Path,
) -> NativeBuildRequest {
    NativeBuildRequest {
        backend: backend.to_owned(),
        opt_level,
        safety_checks,
        cache_dir: Some(cache_dir.to_path_buf()),
        ..NativeBuildRequest::default()
    }
}

/// `Native(backend, -O{level}, safety)` for one corpus tag: builds the project
/// in `p` and runs the binary, or reports the diagnostic that stopped the build.
pub fn native_for(
    p: &TempProject,
    backend: &str,
    opt_level: u8,
    safety_checks: bool,
    tag: &str,
) -> NativeOutcome {
    let name = format!(
        "{tag}-{}-O{opt_level}-{safety_checks}.bin",
        backend.replace('-', "_")
    );
    native_outcome(
        p,
        &native_request(backend, opt_level, safety_checks, &p.0.join("cache")),
        &p.0.join(name),
    )
}

/// Builds the project in `p` natively into `out`, then runs `out`.
pub fn native_outcome(p: &TempProject, request: &NativeBuildRequest, out: &Path) -> NativeOutcome {
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    match Session::new().build_native_artifact(&input, out, request) {
        Ok(_) => NativeOutcome::Run(run_binary(out)),
        Err(report) => NativeOutcome::Failed(
            report
                .diagnostics
                .into_iter()
                .next()
                .map(Box::new)
                .unwrap_or_else(|| panic!("a failed native build reports a diagnostic")),
        ),
    }
}

/// Unwraps a native build that had to succeed, naming the diagnostic otherwise.
pub fn expect_run(outcome: NativeOutcome, tag: &str) -> NativeRun {
    match outcome {
        NativeOutcome::Run(run) => run,
        NativeOutcome::Failed(diag) => {
            panic!("native build {tag} failed: {} {}", diag.code, diag.message)
        }
    }
}

/// The `E-VM-*` code of the runtime fault a native binary reported.
pub fn native_trap_code(stderr: &str) -> Option<&str> {
    let line = stderr.lines().find(|l| l.contains(TRAP_MARKER))?;
    let start = line.rfind('(')?;
    let end = line[start..].find(')')? + start;
    Some(&line[start + 1..end])
}

/// Runs a native binary that `native_outcome` just linked into the test's own
/// temp directory. `program_file` is an absolute path, so nothing is looked up
/// through `PATH`.
pub fn run_binary(program_file: &Path) -> NativeRun {
    let out = exec_program(program_file, None, &[]);
    NativeRun {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// A Mach-O or ELF image starts with one of these magic numbers.
pub fn is_native_object(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]) || bytes.starts_with(b"\x7fELF")
}

/// The `utiny` executable of this workspace, built on demand by cargo.
pub fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .ancestors()
            .find(|dir| dir.file_name().is_some_and(|n| n == "deps"))
            .and_then(Path::parent)
            .or_else(|| {
                exe.ancestors()
                    .find(|dir| dir.file_name().is_some_and(|n| n == "build"))
                    .and_then(Path::parent)
            })
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (std::fs::metadata(&candidate), std::fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            build_utiny_via_cargo();
        }
        candidate
    })
}

/// `utiny <args>` run in `cwd`; the arguments are the compiler's own flags.
pub fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    exec_program(utiny_bin(), Some(cwd), args)
}

/// Starts `program_file` (an absolute path) through the fixed program
/// `/usr/bin/env`; `args` are passed as separate argv entries.
fn exec_program(program_file: &Path, cwd: Option<&Path>, args: &[&str]) -> Output {
    let program_file = std::fs::canonicalize(program_file)
        .unwrap_or_else(|e| panic!("program {} must exist: {e}", program_file.display()));
    let mut child = Command::new("/usr/bin/env");
    child.arg(&program_file);
    if let Some(dir) = cwd {
        child.current_dir(dir);
    }
    for arg in args {
        child.arg(arg);
    }
    child.output().expect("spawn the program file")
}

/// `cargo build --locked -p utiny-cli --bin utiny` (a fixed argv, no shell).
fn build_utiny_via_cargo() {
    let status = Command::new("/usr/bin/env")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "cargo",
            "build",
            "--locked",
            "-p",
            "utiny-cli",
            "--bin",
            "utiny",
        ])
        .status()
        .expect("build utiny");
    assert!(status.success(), "cargo build --bin utiny failed");
}
