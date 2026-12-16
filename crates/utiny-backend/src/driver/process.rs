//! Host process launch policy for the native toolchain driver (SPEC-NATIVE-001).
//!
//! Every external process this crate starts is spawned through a fixed literal
//! launcher and carries the probed compiler path as its own argv entry. No shell
//! is involved and no dynamic value is ever parsed as a program name.
//!
//! Every child runs in a deterministic environment: `LC_ALL`, `TZ` and
//! `SOURCE_DATE_EPOCH` stay pinned, and the parent `PATH` is kept verbatim
//! because the clang/gcc drivers exec their own sub-binaries (`ld`, `as`) by
//! bare name through `PATH`; dropping it turns native linking into a
//! posix_spawn "No such file or directory" failure.

use std::ffi::{OsStr, OsString};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use utiny_core::diagnostic::DiagnosticResult;

use crate::spi::{native_codegen_error, native_config_error};

/// A toolchain invocation under construction: a display label, the program the
/// launcher must exec and the argv entries passed to it.
pub(crate) struct ToolchainCommand {
    label: &'static str,
    program: PathBuf,
    args: Vec<OsString>,
}

impl ToolchainCommand {
    pub(super) fn new(label: &'static str, program: &Path) -> Self {
        Self {
            label,
            program: program.to_path_buf(),
            args: Vec::new(),
        }
    }

    pub(super) fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    pub(super) fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for arg in args {
            self.arg(arg);
        }
        self
    }

    /// The argv entries passed to the program (test access for
    /// TEST-NATIVE-CC-ARG-03 command-construction assertions).
    #[cfg(test)]
    pub(super) fn argv(&self) -> &[OsString] {
        &self.args
    }

    /// Builds the real process command: the literal /usr/bin/env wrapper, the
    /// compiler path as argv[0] to env, then the compiler's own arguments.
    /// The environment is cleared and pinned for reproducible host output,
    /// keeping the parent `PATH`: the clang/gcc drivers exec their own
    /// sub-binaries (`ld`, `as`) by bare name through `PATH`, so an empty
    /// `PATH` fails native linking with posix_spawn "No such file or
    /// directory". The pinned variables stay pinned.
    fn std_command(&self) -> Command {
        let mut command = Command::new("/usr/bin/env");
        command
            .arg(&self.program)
            .args(&self.args)
            .env_clear()
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "0");
        if let Some(path) = std::env::var_os("PATH") {
            command.env("PATH", path);
        }
        command
    }

    /// Runs the command with no stdin and captures stdout/stderr.
    pub(super) fn output(&self) -> DiagnosticResult<Output> {
        self.ensure_spawnable()?;
        self.std_command()
            .output()
            .map_err(|error| self.spawn_error(error))
    }

    /// Runs the command with input on stdin and captures stdout/stderr.
    pub(super) fn output_with_stdin(&self, input: &[u8]) -> DiagnosticResult<Output> {
        self.ensure_spawnable()?;
        let mut child = self
            .std_command()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| self.spawn_error(error))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input);
        }
        child
            .wait_with_output()
            .map_err(|error| self.wait_error(error))
    }

    /// Fails before the launcher runs when the probed program disappeared or
    /// cannot be executed. Otherwise env would turn the spawn failure into an
    /// opaque 126/127 child status and the caller would report the wrong code.
    fn ensure_spawnable(&self) -> DiagnosticResult<()> {
        let metadata = std::fs::metadata(&self.program).map_err(|error| self.spawn_error(error))?;
        if !metadata.is_file() {
            return Err(self.spawn_error("not a regular file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return Err(self.spawn_error(std::io::Error::from_raw_os_error(13)));
            }
        }
        Ok(())
    }

    fn spawn_error(
        &self,
        error: impl std::fmt::Display,
    ) -> Box<utiny_core::diagnostic::Diagnostic> {
        native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "failed to spawn {} [{}]: {error}",
                self.label,
                self.program.display()
            ),
            self.spawn_help(),
        )
    }

    fn spawn_help(&self) -> &'static str {
        match self.label {
            "native linker" | "native shared linker" => "ensure the compiler driver is executable",
            _ => "ensure the compiler is executable and not blocked by permissions",
        }
    }

    fn wait_error(&self, error: impl std::fmt::Display) -> Box<utiny_core::diagnostic::Diagnostic> {
        native_codegen_error(
            "E-NATIVE-TOOLCHAIN-FAILED",
            format!("failed to wait for {}: {error}", self.label),
            "check host system stability",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_driver_process_01_spawns_a_literal_env_launcher() {
        let program = Path::new("/tmp/utiny toolchain with spaces/clang");
        let mut command = ToolchainCommand::new("native toolchain", program);
        command.args(["--version", "-dumpmachine"]);

        let built = command.std_command();
        assert_eq!(built.get_program(), OsStr::new("/usr/bin/env"));
        assert_eq!(
            built.get_args().collect::<Vec<_>>(),
            vec![
                program.as_os_str(),
                OsStr::new("--version"),
                OsStr::new("-dumpmachine")
            ]
        );
    }

    #[test]
    fn test_driver_process_02_missing_program_is_toolchain_not_found() {
        let missing = std::env::temp_dir().join(format!(
            "utiny-missing-toolchain-{}-{}",
            std::process::id(),
            line!()
        ));
        let error = ToolchainCommand::new("native toolchain", &missing)
            .output()
            .expect_err("a missing compiler must not be spawned");
        assert_eq!(error.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");
        assert!(error.message.contains("failed to spawn native toolchain"));
        assert!(error.message.contains(&missing.display().to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn test_driver_process_03_non_executable_program_is_toolchain_not_found() {
        use std::os::unix::fs::PermissionsExt;

        let path = std::env::temp_dir().join(format!(
            "utiny-non-exec-toolchain-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").expect("write fixture");
        let mut permissions = std::fs::metadata(&path)
            .expect("fixture metadata")
            .permissions();
        permissions.set_mode(0o644);
        std::fs::set_permissions(&path, permissions).expect("fixture mode");

        let error = ToolchainCommand::new("native toolchain", &path)
            .output()
            .expect_err("a non-executable compiler must not be spawned");
        assert_eq!(error.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");
        assert!(error.message.contains("failed to spawn native toolchain"));

        let _ = std::fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[test]
    fn test_driver_process_04_spawns_a_program_path_with_spaces() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "utiny toolchain dir {}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&dir).expect("create fixture dir");
        let path = dir.join("fake clang");
        std::fs::write(&path, "#!/bin/sh\nprintf '%s' \"$1\"\n").expect("write fixture");
        let mut permissions = std::fs::metadata(&path)
            .expect("fixture metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).expect("fixture mode");

        let mut command = ToolchainCommand::new("native toolchain", &path);
        command.arg("hello world");
        let output = command
            .output()
            .expect("a program path with spaces must reach env as one argv entry");
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "hello world");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_driver_process_05_child_keeps_path_for_subprocess_tools() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "utiny path probe {}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&dir).expect("create fixture dir");
        let path = dir.join("path probe");
        std::fs::write(&path, "#!/bin/sh\nprintf '%s' \"$PATH\"\n").expect("write fixture");
        let mut permissions = std::fs::metadata(&path)
            .expect("fixture metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).expect("fixture mode");

        let expected = std::env::var_os("PATH").expect("the test runner must export a PATH");
        let output = ToolchainCommand::new("native toolchain", &path)
            .output()
            .expect("a PATH probe script must be spawnable");
        assert!(
            output.status.success(),
            "the PATH probe script must succeed"
        );
        assert_eq!(
            output.stdout,
            expected.as_bytes(),
            "the child must inherit the parent PATH byte for byte; expected {:?}, actual {:?}",
            String::from_utf8_lossy(expected.as_bytes()),
            String::from_utf8_lossy(&output.stdout),
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
