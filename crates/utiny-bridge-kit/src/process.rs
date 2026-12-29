//! Deterministic sanitized subprocess construction for upstream native bridges.

use std::env;
use std::ffi::OsStr;
use std::process::{Command, Stdio};

pub const DEFAULT_SAFE_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

const BASE_PASSTHROUGH_ENV: [&str; 3] = ["PATH", "HOME", "TMPDIR"];

/// Copies non-empty allowlisted environment variables from the host process
/// onto `cmd`.
pub fn pass_through_env(cmd: &mut Command, keys: &[&str]) {
    for key in keys {
        if let Some(val) = env::var_os(key).filter(|v| !v.is_empty()) {
            cmd.env(key, val);
        }
    }
}

/// Builds a deterministic command with a cleared environment, `LC_ALL=C`,
/// `TZ=UTC`, `SOURCE_DATE_EPOCH=0`, piped stdout/stderr, null stdin, and
/// allowlisted `PATH`, `HOME`, and `TMPDIR` passthrough.
pub fn sanitized_command(program: impl AsRef<OsStr>) -> Command {
    sanitized_command_with_env(program, &[], DEFAULT_SAFE_PATH)
}

/// Builds a deterministic command like [`sanitized_command`], additionally
/// forwarding `extra_passthrough` variables when non-empty and falling back to
/// `fallback_path` when host `PATH` is unset or empty.
pub fn sanitized_command_with_env(
    program: impl AsRef<OsStr>,
    extra_passthrough: &[&str],
    fallback_path: &str,
) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    pass_through_env(&mut cmd, &BASE_PASSTHROUGH_ENV);
    pass_through_env(&mut cmd, extra_passthrough);
    cmd.env("LC_ALL", "C")
        .env("TZ", "UTC")
        .env("SOURCE_DATE_EPOCH", "0");
    if env::var_os("PATH").filter(|v| !v.is_empty()).is_none() {
        cmd.env("PATH", fallback_path);
    }
    cmd
}
