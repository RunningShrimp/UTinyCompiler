//! Bounded subprocess execution.
//!
//! Every compiler invocation the harness makes goes through here. A native
//! toolchain call that hangs must not hang the acceptance run, so this module
//! enforces a deadline and kills the child. That capability is exactly what
//! `crates/utiny-backend` lacks (no `timeout`/`kill` anywhere in the crate),
//! which is why EAC-SEC-01 is a P0 item — see `cases::security`.
//!
//! The implementation uses only the standard library: the harness may not add
//! a third-party crate (AGENTS.md R5).

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Result of one bounded run.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    /// Exit code, or `None` when the child was killed or died on a signal.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// True when the deadline fired and the child was killed.
    pub timed_out: bool,
    pub elapsed_ms: u128,
}

impl RunOutcome {
    pub fn success(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }

    /// Combined output, useful for diagnostics that may land on either stream.
    pub fn combined(&self) -> String {
        let mut text = String::with_capacity(self.stdout.len() + self.stderr.len() + 1);
        text.push_str(&self.stdout);
        if !self.stdout.is_empty() && !self.stderr.is_empty() {
            text.push('\n');
        }
        text.push_str(&self.stderr);
        text
    }

    /// First line of output, trimmed, for compact evidence rendering.
    pub fn headline(&self) -> String {
        self.combined()
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_owned()
    }
}

/// How a child process should be launched.
pub struct Invocation<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    pub cwd: Option<&'a std::path::Path>,
    pub timeout: Duration,
}

impl<'a> Invocation<'a> {
    pub fn new(program: &'a str, args: &'a [String], timeout: Duration) -> Self {
        Self {
            program,
            args,
            cwd: None,
            timeout,
        }
    }

    pub fn cwd(mut self, dir: &'a std::path::Path) -> Self {
        self.cwd = Some(dir);
        self
    }
}

/// Runs a child process under a deadline.
///
/// On timeout the child is killed and reaped, so no orphan is left behind and
/// the caller still receives whatever output was produced before the deadline.
pub fn run(invocation: &Invocation<'_>) -> Result<RunOutcome, String> {
    let started = Instant::now();
    let mut command = Command::new(invocation.program);
    command
        .args(invocation.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = invocation.cwd {
        command.current_dir(dir);
    }

    let mut child = command
        .spawn()
        .map_err(|error| format!("failed to spawn {}: {error}", invocation.program))?;

    // Drain both pipes on their own threads: a child that fills the pipe
    // buffer while we poll would deadlock otherwise.
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (out_tx, out_rx) = mpsc::channel();
    let (err_tx, err_rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = out_tx.send(read_all(stdout));
    });
    thread::spawn(move || {
        let _ = err_tx.send(read_all(stderr));
    });

    let deadline = started + invocation.timeout;
    let mut timed_out = false;
    let mut code = None;

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                code = status.code();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(format!("failed to wait for child: {error}")),
        }
    }

    let stdout = out_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or_else(|_| String::from("<stdout unavailable>"));
    let stderr = err_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or_else(|_| String::from("<stderr unavailable>"));

    Ok(RunOutcome {
        code,
        stdout,
        stderr,
        timed_out,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

fn read_all<R: Read + Send + 'static>(source: Option<R>) -> String {
    let Some(mut reader) = source else {
        return String::new();
    };
    let mut buffer = Vec::new();
    let _ = reader.read_to_end(&mut buffer);
    String::from_utf8_lossy(&buffer).into_owned()
}
