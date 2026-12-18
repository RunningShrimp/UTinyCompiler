//! W9-A (2026-12-19): subcommand help parity for `utiny check`.
//!
//! `utiny check --help` used to advertise `--profile`, `--target` and
//! `--target-triple`, none of which the check parser accepts (each rejected
//! with `unknown argument`, exit 2). The fix is documentation-only: the
//! subcommand usage block must list exactly what the parser accepts, and must
//! stay in lockstep with the check section of the top-level `USAGE` constant
//! (`crates/utiny-cli/src/command_line.rs`), which is already correct.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-help-parity-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write");
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_utiny"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .expect("invoke utiny")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Minimal legal project so accepted boolean flags run check to completion
/// instead of dying on a missing manifest before the flag under test matters.
fn legal_project(tag: &str) -> TempProject {
    let p = TempProject::new(tag);
    p.write("main.c", "int main(void) { return 0; }\n");
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"]}"#,
    );
    p
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

fn check_help(p: &TempProject) -> String {
    let out = p.run(&["check", "--help"]);
    assert!(
        out.status.success(),
        "utiny check --help must succeed, stderr={}",
        stderr_of(&out)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn top_level_help(p: &TempProject) -> String {
    let out = p.run(&["--help"]);
    assert!(
        out.status.success(),
        "utiny --help must succeed, stderr={}",
        stderr_of(&out)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// Collect the distinct `--long-flag` tokens of a usage block, stripping any
/// trailing value placeholder (`--jobs N`) and non-flag suffix (`--debug|-g`).
fn long_flags(text: &str) -> Vec<String> {
    let mut flags: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        // Usage tokens may carry a leading bracket, e.g. `(--manifest` or
        // `[--error-format`; anchor on the first `--` inside the word.
        let Some(idx) = word.find("--") else {
            continue;
        };
        let Some(rest) = word[idx..].strip_prefix("--") else {
            continue;
        };
        let cleaned: String = rest
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
            .collect();
        let cleaned = cleaned.trim_end_matches('-');
        if !cleaned.is_empty() && !flags.iter().any(|seen| seen.as_str() == cleaned) {
            flags.push(cleaned.to_owned());
        }
    }
    flags
}

fn usage_block(help: &str) -> &str {
    help.split("Usage:\n")
        .nth(1)
        .expect("subcommand help must contain a `Usage:` block")
        .split("\n\n")
        .next()
        .expect("usage block is non-empty")
}

fn top_level_check_section(top_help: &str) -> &str {
    let start = top_help
        .find("  utiny check ")
        .expect("top-level usage must document `utiny check`");
    let rest = &top_help[start..];
    let end = rest
        .find("\n  utiny build")
        .expect("top-level usage must document `utiny build` after check");
    &rest[..end]
}

/// W9-A (a): every `--flag` advertised in `utiny check --help`'s usage block
/// must be accepted by the check parser. A flag the parser rejects makes the
/// binary print `unknown argument: --flag` and exit 2; here the probe runs
/// against a legal project so accepted boolean flags complete normally and
/// accepted value flags fail with a missing-value error (never "unknown").
#[test]
fn check_help_advertises_only_options_the_parser_accepts() {
    let p = legal_project("advertised");
    let flags = long_flags(usage_block(&check_help(&p)));
    assert!(
        flags.len() >= 10,
        "check --help usage must list its options, got {flags:?}"
    );
    let mut ghosts = Vec::new();
    for flag in &flags {
        let out = p.run(&["check", "--manifest", "project.json", &format!("--{flag}")]);
        if stderr_of(&out).contains("unknown argument") {
            ghosts.push(flag.clone());
        }
    }
    assert!(
        ghosts.is_empty(),
        "check --help advertises options the parser rejects with `unknown argument`: \
         {ghosts:?} (the help text overstates the surface; fix the help text, not the parser)"
    );
    // Sentinel: prove the probe channel really detects rejected options so the
    // assertion above cannot pass vacuously.
    for flag in ["--profile", "--target", "--target-triple"] {
        let out = p.run(&["check", "--manifest", "project.json", flag]);
        assert!(
            stderr_of(&out).contains("unknown argument"),
            "sentinel: check must still reject {flag}, stderr={}",
            stderr_of(&out)
        );
    }
}

/// W9-A (b): the `check` usage block of `check --help` must list exactly the
/// same long options as the check section of the top-level `USAGE` constant,
/// so the two help surfaces stay in lockstep (single source of truth).
#[test]
fn check_help_usage_matches_top_level_usage_check_section() {
    let p = legal_project("parity");
    let sub = long_flags(usage_block(&check_help(&p)));
    let top = long_flags(top_level_check_section(&top_level_help(&p)));
    assert_eq!(
        sub, top,
        "check --help usage and the top-level USAGE check section must list the same long options"
    );
}
