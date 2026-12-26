use std::env;
use std::path::{Path, PathBuf};

use utiny_base::diagnostic::DiagnosticResult;

use crate::spi::native_config_error;

use super::ToolchainOptions;
use super::process::ToolchainCommand;

pub(super) fn resolve_cc(opts: &ToolchainOptions) -> DiagnosticResult<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(explicit) = &opts.cc_override {
        candidates.push(explicit.clone());
    } else {
        if let Ok(env_cc) = env::var("UTINY_CC") {
            candidates.push(PathBuf::from(env_cc));
        }
        if let Ok(env_cc) = env::var("CC") {
            candidates.push(PathBuf::from(env_cc));
        }
        candidates.push(PathBuf::from("clang"));
        candidates.push(PathBuf::from("cc"));
    }

    for cand in candidates {
        let resolved = if cand.is_absolute() {
            cand.clone()
        } else {
            match which_in_path(&cand) {
                Some(p) => p,
                None => continue,
            }
        };
        if resolved.is_file() {
            return Ok(resolved);
        }
    }
    if let Some(explicit) = &opts.cc_override {
        return Err(native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "explicit native compiler not found or not a file: {}",
                explicit.display()
            ),
            "verify the --cc / UTINY_CC path points to an executable clang/cc",
        ));
    }
    Err(native_config_error(
        "E-NATIVE-TOOLCHAIN-NOT-FOUND",
        "no usable native clang or cc found on host PATH",
        "install a native LLVM/clang toolchain or pass --cc /path/to/clang",
    ))
}

/// Resolves the explicit linker override (`--linker`) the same way `resolve_cc`
/// treats `--cc`: absolute paths must exist as files, relative names are looked
/// up on `PATH`. `None` means "no explicit linker" — the caller then links
/// through the probed compiler driver.
pub(super) fn resolve_linker(opts: &ToolchainOptions) -> DiagnosticResult<Option<PathBuf>> {
    let Some(explicit) = &opts.linker_override else {
        return Ok(None);
    };
    let not_found = |explicit: &Path| {
        native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "explicit native linker not found or not a file: {}",
                explicit.display()
            ),
            "verify the --linker path points to an executable linker",
        )
    };
    let resolved = if explicit.is_absolute() {
        explicit.clone()
    } else {
        match which_in_path(explicit) {
            Some(p) => p,
            None => return Err(not_found(explicit)),
        }
    };
    if resolved.is_file() {
        Ok(Some(resolved))
    } else {
        Err(not_found(explicit))
    }
}

fn which_in_path(program: &Path) -> Option<PathBuf> {
    let prog_str = program.to_str()?;
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(prog_str);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn query_version(cc: &Path) -> DiagnosticResult<String> {
    let mut command = ToolchainCommand::new("native toolchain", cc);
    command.arg("--version");
    let output = command.output()?;
    if !output.status.success() {
        return Err(native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!("{} --version exited with {}", cc.display(), output.status),
            "the specified compiler is not a valid clang/cc driver",
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().next().unwrap_or("unknown").trim();
    Ok(first.to_owned())
}

pub(super) fn is_clang_driver(tool: &Path) -> bool {
    query_version(tool)
        .map(|version| version.to_ascii_lowercase().contains("clang"))
        .unwrap_or(false)
}

pub(super) fn query_target_triple(cc: &Path) -> DiagnosticResult<String> {
    let mut command = ToolchainCommand::new("native toolchain", cc);
    command.arg("-dumpmachine");
    let output = command.output()?;
    if !output.status.success() {
        return Err(native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "{} -dumpmachine exited with {}",
                cc.display(),
                output.status
            ),
            "the specified compiler is not a valid clang/cc driver",
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout.trim().to_owned())
}
