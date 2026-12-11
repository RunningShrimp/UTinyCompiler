//! Middle-end pass pipeline (`ADR-018` Phase 2 pillar 2): the `PassManager`
//! and the eight optimization passes it commits to.
//!
//! Invariant: every pass reads and leaves functions that satisfy
//! [`verify_lir_ssa`](crate::verify_lir_ssa). A violation is reported as
//! `E-LIR-PASS-VERIFY` instead of being handed to the next pass.

pub mod cfg;
pub mod dce;
pub mod escape;
pub mod global_dce;
pub mod gvn;
pub mod inline;
pub mod licm;
pub mod mem2reg;
pub mod sccp;

pub use dce::Dce;
pub use escape::EscapeAnalysis;
pub use global_dce::CrossModuleDce;
pub use gvn::Gvn;
pub use inline::Inline;
pub use licm::Licm;
pub use mem2reg::Mem2Reg;
pub use sccp::Sccp;

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};

use crate::{LirFunction, verify_lir_ssa};

/// A pass read or produced a function that fails `verify_lir_ssa`.
pub const PASS_VERIFY_CODE: &str = "E-LIR-PASS-VERIFY";

/// The standard pipeline in order. ADR-018 commits to mem2reg, SCCP, DCE,
/// GVN, LICM, inlining, escape analysis and cross-module DCE; inlining runs
/// first so the copies it makes are optimized too, and DCE runs again after
/// escape analysis to drop the `free` calls it makes dead.
pub const STANDARD_PASSES: [&str; 9] = [
    "inline",
    "mem2reg",
    "sccp",
    "dce",
    "gvn",
    "licm",
    "escape",
    "dce",
    "cross-module-dce",
];

/// One optimization pass over an SSA module.
pub trait LirPass: Send + Sync {
    /// Stable name reported by [`PassManager::reports`].
    fn name(&self) -> &'static str;
    /// Rewrites `module` in place; returns whether anything changed.
    fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<bool>;
}

/// How much the middle-end optimizes: `-O0` runs no pass, `-O1` and above run
/// [`STANDARD_PASSES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptLevel {
    NoOptimization,
    Standard,
}

impl OptLevel {
    pub fn from_level(level: u8) -> Self {
        if level == 0 {
            Self::NoOptimization
        } else {
            Self::Standard
        }
    }
}

/// What one run of a pass did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassReport {
    pub name: &'static str,
    pub changed: bool,
    pub instructions_before: usize,
    pub instructions_after: usize,
}

/// An ordered list of passes, each bracketed by `verify_lir_ssa`.
pub struct PassManager {
    passes: Vec<Box<dyn LirPass>>,
    keep_safety_guards: bool,
    reports: Vec<PassReport>,
}

impl std::fmt::Debug for PassManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PassManager")
            .field("passes", &self.pass_names())
            .field("keep_safety_guards", &self.keep_safety_guards)
            .field("reports", &self.reports)
            .finish()
    }
}

impl Default for PassManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PassManager {
    /// An empty manager that keeps the explicit safety guards.
    pub fn new() -> Self {
        Self {
            passes: Vec::new(),
            keep_safety_guards: true,
            reports: Vec::new(),
        }
    }

    /// The standard pipeline ([`STANDARD_PASSES`]).
    pub fn standard() -> Self {
        Self::with_opt_level(OptLevel::Standard)
    }

    /// An empty manager at `-O0`, the standard pipeline at any higher level.
    pub fn with_opt_level(level: OptLevel) -> Self {
        let mut manager = Self::new();
        if level == OptLevel::Standard {
            for name in STANDARD_PASSES {
                manager.add_standard_pass(name);
            }
        }
        manager
    }

    /// `false` strips every explicit guard branch (bounds checks and the like)
    /// before the first pass runs. The backend then also omits its implicit
    /// checks, so an unsafe program no longer faults: what happens instead is
    /// the backend's choice. The C11 backend gives the arithmetic faults a
    /// defined fallback (a wrapping sum, a quotient of 0); an unchecked memory
    /// access is undefined behaviour.
    pub fn with_safety_checks(mut self, enabled: bool) -> Self {
        self.keep_safety_guards = enabled;
        self
    }

    pub fn add(&mut self, pass: impl LirPass + 'static) -> &mut Self {
        self.passes.push(Box::new(pass));
        self
    }

    pub fn pass_names(&self) -> Vec<&'static str> {
        self.passes.iter().map(|p| p.name()).collect()
    }

    /// The reports of the last [`PassManager::run`].
    pub fn reports(&self) -> &[PassReport] {
        &self.reports
    }

    /// Runs every pass in order, stopping at the first one that reads or
    /// writes invalid SSA (`E-LIR-PASS-VERIFY`).
    pub fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<Vec<PassReport>> {
        self.reports.clear();
        if !self.keep_safety_guards {
            for f in module.iter_mut() {
                cfg::strip_safety_guards(f);
            }
        }
        for pass in &mut self.passes {
            let report = run_pass_checked(pass.as_mut(), module)?;
            self.reports.push(report);
        }
        Ok(self.reports.clone())
    }

    fn add_standard_pass(&mut self, name: &str) {
        let pass: Box<dyn LirPass> = match name {
            "inline" => Box::new(inline::Inline::new()),
            "mem2reg" => Box::new(mem2reg::Mem2Reg::new()),
            "sccp" => Box::new(sccp::Sccp::new()),
            "dce" => Box::new(dce::Dce::new()),
            "gvn" => Box::new(gvn::Gvn::new()),
            "licm" => Box::new(licm::Licm::new()),
            "escape" => Box::new(escape::EscapeAnalysis::new()),
            "cross-module-dce" => Box::new(global_dce::CrossModuleDce::new()),
            other => unreachable!("STANDARD_PASSES names an unknown pass {other}"),
        };
        self.passes.push(pass);
    }
}

/// Runs one pass bracketed by `verify_lir_ssa` on every function.
pub fn run_pass_checked<P: LirPass + ?Sized>(
    pass: &mut P,
    module: &mut Vec<LirFunction>,
) -> DiagnosticResult<PassReport> {
    let name = pass.name();
    verify_module(module, name)?;
    let instructions_before = count_instructions(module);
    let changed = pass.run(module)?;
    verify_module(module, name)?;
    let instructions_after = count_instructions(module);
    Ok(PassReport {
        name,
        changed,
        instructions_before,
        instructions_after,
    })
}

/// The standard pipeline at `opt_level`, with or without the safety guards.
pub fn optimize(
    module: &mut Vec<LirFunction>,
    opt_level: u8,
    safety_checks: bool,
) -> DiagnosticResult<Vec<PassReport>> {
    let mut manager = PassManager::with_opt_level(OptLevel::from_level(opt_level))
        .with_safety_checks(safety_checks);
    manager.run(module)
}

fn verify_module(module: &[LirFunction], pass: &'static str) -> DiagnosticResult<()> {
    for f in module {
        if let Err(e) = verify_lir_ssa(f) {
            return Err(Diagnostic::ir_invalid(
                PASS_VERIFY_CODE,
                "lower",
                format!(
                    "pass {pass} was given or produced invalid SSA in function {}: [{}] {}",
                    f.name, e.code, e.message
                ),
                "fix the pass so that every function it reads and writes satisfies verify_lir_ssa",
            ));
        }
    }
    Ok(())
}

fn count_instructions(module: &[LirFunction]) -> usize {
    module.iter().map(cfg::count_instructions).sum()
}
