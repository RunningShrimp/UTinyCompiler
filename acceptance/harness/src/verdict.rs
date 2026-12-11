//! Verdict model shared by every acceptance case.
//!
//! A case reports exactly one verdict. `Blocked` exists so a missing
//! prerequisite is never silently rendered as a pass: AGENTS.md and the
//! project constitution both forbid recording an unrun check as passed.

use std::fmt;

/// Outcome of a single acceptance case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The check ran and met its pass criterion.
    Pass,
    /// The check ran and violated its pass criterion.
    Fail,
    /// The check could not run: a prerequisite is missing or a precondition
    /// (see PRE-01..04 in the acceptance plan) is unresolved.
    Blocked,
    /// The check was deliberately not run for this invocation.
    Skipped,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Pass => "PASS",
            Status::Fail => "FAIL",
            Status::Blocked => "BLOCKED",
            Status::Skipped => "SKIPPED",
        }
    }

    /// Counts as a release-blocking result.
    pub fn is_bad(self) -> bool {
        matches!(self, Status::Fail | Status::Blocked)
    }
}

impl fmt::Display for Status {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label())
    }
}

/// One acceptance case result with its evidence.
#[derive(Debug, Clone)]
pub struct Verdict {
    /// Case identifier from the acceptance plan, e.g. `EAC-FUN-03`.
    pub id: String,
    pub title: String,
    pub status: Status,
    /// The pass criterion, quoted so a reader can judge the result.
    pub criterion: String,
    /// What was actually observed.
    pub observed: String,
    /// Command or method used, for reproduction.
    pub method: String,
    /// Extra lines kept as evidence (digests, timings, excerpts).
    pub evidence: Vec<String>,
    /// Wall-clock cost of the check.
    pub elapsed_ms: u128,
}

impl Verdict {
    pub fn new(id: &str, title: &str, criterion: &str) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            status: Status::Blocked,
            criterion: criterion.to_owned(),
            observed: String::new(),
            method: String::new(),
            evidence: Vec::new(),
            elapsed_ms: 0,
        }
    }

    pub fn pass(mut self, observed: impl Into<String>) -> Self {
        self.status = Status::Pass;
        self.observed = observed.into();
        self
    }

    pub fn fail(mut self, observed: impl Into<String>) -> Self {
        self.status = Status::Fail;
        self.observed = observed.into();
        self
    }

    pub fn blocked(mut self, observed: impl Into<String>) -> Self {
        self.status = Status::Blocked;
        self.observed = observed.into();
        self
    }

    pub fn skipped(mut self, observed: impl Into<String>) -> Self {
        self.status = Status::Skipped;
        self.observed = observed.into();
        self
    }

    pub fn method(mut self, method: impl Into<String>) -> Self {
        self.method = method.into();
        self
    }

    pub fn evidence(mut self, line: impl Into<String>) -> Self {
        self.evidence.push(line.into());
        self
    }

    pub fn elapsed(mut self, millis: u128) -> Self {
        self.elapsed_ms = millis;
        self
    }
}
