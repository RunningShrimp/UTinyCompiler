//! Thin wrapper around the real `utiny` CLI.
//!
//! The harness never reimplements compiler behaviour: it drives the shipped
//! binary and reads what the binary actually printed. Output parsing is
//! deliberately strict, so a changed output contract surfaces as a failure
//! rather than a silently skipped assertion.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use crate::env::Context;
use crate::json::{self, Json};
use crate::proc::{self, Invocation, RunOutcome};

/// A parsed `utiny` invocation.
#[derive(Debug, Clone)]
pub struct UtinyRun {
    pub outcome: RunOutcome,
    /// `key: value` lines of stdout, e.g. `snapshot_id`, `artifact_digest`.
    pub fields: BTreeMap<String, String>,
}

impl UtinyRun {
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(String::as_str)
    }

    pub fn digest(&self) -> Option<&str> {
        self.field("artifact_digest")
    }

    pub fn snapshot(&self) -> Option<&str> {
        self.field("snapshot_id")
    }

    /// `language_result` parsed as an integer.
    pub fn language_result(&self) -> Option<i64> {
        self.field("language_result")?.trim().parse().ok()
    }

    /// Diagnostic records from `--error-format json`.
    ///
    /// Diagnostics go to **stderr**, like rustc; stdout carries only the
    /// `key: value` result lines. Both streams are tried so a future change
    /// of stream surfaces as a contract failure rather than an empty list.
    pub fn diagnostics(&self) -> Vec<Json> {
        let from_stderr = json::parse_ndjson(&self.outcome.stderr).unwrap_or_default();
        if !from_stderr.is_empty() {
            return from_stderr;
        }
        json::parse_ndjson(&self.outcome.stdout).unwrap_or_default()
    }

    /// Diagnostic codes seen in either JSON or human output.
    pub fn diagnostic_codes(&self) -> Vec<String> {
        let mut codes: Vec<String> = self
            .diagnostics()
            .iter()
            .filter_map(|record| record.get("code").and_then(Json::as_str))
            .map(str::to_owned)
            .collect();
        if codes.is_empty() {
            for line in self.outcome.combined().lines() {
                let trimmed = line.trim();
                for marker in ["error[", "warning[", "note["] {
                    if let Some(rest) = trimmed.strip_prefix(marker)
                        && let Some(end) = rest.find(']')
                    {
                        codes.push(rest[..end].to_owned());
                    }
                }
            }
        }
        codes.sort();
        codes.dedup();
        codes
    }
}

/// Driver for one `utiny` binary.
pub struct Utiny<'a> {
    context: &'a Context,
}

impl<'a> Utiny<'a> {
    pub fn new(context: &'a Context) -> Self {
        Self { context }
    }

    pub fn program(&self) -> String {
        self.context.utiny.display().to_string()
    }

    /// Runs `utiny` with the given arguments under the standard deadline.
    pub fn run(&self, args: &[String], timeout: Duration) -> Result<UtinyRun, String> {
        let program = self.program();
        let invocation = Invocation::new(&program, args, timeout).cwd(&self.context.repo_root);
        let outcome = proc::run(&invocation)?;
        Ok(UtinyRun {
            fields: parse_fields(&outcome.stdout),
            outcome,
        })
    }

    /// `utiny check --root DIR [--extra...]`
    pub fn check(&self, root: &Path, extra: &[&str]) -> Result<UtinyRun, String> {
        let mut args = vec![
            "check".to_owned(),
            "--root".to_owned(),
            root.display().to_string(),
        ];
        args.extend(extra.iter().map(|flag| (*flag).to_owned()));
        self.run(&args, self.context.timeout)
    }

    /// `utiny build --root DIR --out PATH [--extra...]`
    pub fn build(&self, root: &Path, out: &Path, extra: &[&str]) -> Result<UtinyRun, String> {
        let mut args = vec![
            "build".to_owned(),
            "--root".to_owned(),
            root.display().to_string(),
            "--out".to_owned(),
            out.display().to_string(),
        ];
        args.extend(extra.iter().map(|flag| (*flag).to_owned()));
        self.run(&args, self.context.timeout)
    }

    /// Native build with the host triple.
    pub fn build_native(
        &self,
        root: &Path,
        out: &Path,
        extra: &[&str],
    ) -> Result<UtinyRun, String> {
        let mut args = vec![
            "build".to_owned(),
            "--root".to_owned(),
            root.display().to_string(),
            "--out".to_owned(),
            out.display().to_string(),
            "--target".to_owned(),
            "native".to_owned(),
            "--target-triple".to_owned(),
            self.context.target_triple.clone(),
        ];
        args.extend(extra.iter().map(|flag| (*flag).to_owned()));
        self.run(&args, self.context.native_timeout)
    }

    /// `utiny run --artifact PATH`
    pub fn run_artifact(&self, artifact: &Path, extra: &[&str]) -> Result<UtinyRun, String> {
        let mut args = vec![
            "run".to_owned(),
            "--artifact".to_owned(),
            artifact.display().to_string(),
        ];
        args.extend(extra.iter().map(|flag| (*flag).to_owned()));
        self.run(&args, self.context.timeout)
    }

    /// `utiny info --format json`
    pub fn info(&self) -> Result<UtinyRun, String> {
        self.run(
            &["info".to_owned(), "--format".to_owned(), "json".to_owned()],
            self.context.timeout,
        )
    }
}

/// Extracts `key: value` lines. Lines without a colon are ignored so that
/// diagnostics and banners do not corrupt the map.
pub fn parse_fields(stdout: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("  ") {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(": ") else {
            continue;
        };
        let key = key.trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            continue;
        }
        fields.insert(key.to_owned(), value.trim().to_owned());
    }
    fields
}
