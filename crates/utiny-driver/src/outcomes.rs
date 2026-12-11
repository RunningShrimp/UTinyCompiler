use std::collections::BTreeMap;

use utiny_core::diagnostic::{Diagnostic, TruncationMeta};
use utiny_core::diagnostic_bag::FinalizedDiagnostics;
use utiny_ir::v2::artifact::ARTIFACT_FORMAT_V2;
use utiny_ir::v2::{
    ProgramIrV2, RunLimitsV2, VerifiedIrV2, VerifiedModuleIrV2, VmExecResult, VmValue,
    execute_v2_function_with_output, execute_v2_with_output,
};
use utiny_ir::vm::{DEFAULT_MAX_FRAMES, RunLimits, RuntimeValue, execute, execute_function};
use utiny_ir::{ProgramIr, VerifiedIr};

use crate::artifact_io::{DiagnosticReport, RunOutput};
use crate::cache::Reuse;

pub(crate) const ARTIFACT_FORMAT: &str = "utiny.ir.v1";
pub(crate) const BUILD_ID: &str = match option_env!("UTINY_BUILD_ID") {
    Some(build_id) => build_id,
    None => "dev",
};

pub(crate) struct CompileFailure {
    pub(crate) snapshot_id: Option<String>,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) sources: BTreeMap<String, String>,
    pub(crate) suppressed_cascade_count: usize,
    pub(crate) truncation: Option<TruncationMeta>,
}

impl CompileFailure {
    pub(crate) fn single(snapshot_id: Option<String>, diagnostic: Box<Diagnostic>) -> Self {
        Self {
            snapshot_id,
            diagnostics: vec![*diagnostic],
            sources: BTreeMap::new(),
            suppressed_cascade_count: 0,
            truncation: None,
        }
    }

    pub(crate) fn primary_diagnostic(&self) -> Box<Diagnostic> {
        Box::new(self.diagnostics.first().cloned().unwrap_or_else(|| {
            *Diagnostic::project_config(
                "E-INTERNAL",
                "compilation failed without diagnostic details",
                "rerun check to inspect diagnostics",
            )
        }))
    }
}

/// Whole-project analysis result, one value per compilation. `ProgramIrV2`
/// carries its full type table inline; boxing it would only move the cost.
#[allow(clippy::large_enum_variant)]
pub(crate) enum AnalyzedProgram {
    V1(Option<ProgramIr>),
    V2(Option<ProgramIrV2>),
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum CompiledProgram {
    V1(VerifiedIr),
    V2(VerifiedIrV2),
}

impl CompiledProgram {
    pub fn snapshot_id(&self) -> &str {
        match self {
            Self::V1(ir) => &ir.program().snapshot_id,
            Self::V2(ir) => &ir.program().snapshot_id,
        }
    }

    pub fn target(&self) -> &str {
        match self {
            Self::V1(ir) => &ir.program().target,
            Self::V2(ir) => &ir.program().target,
        }
    }

    pub fn artifact_format(&self) -> &'static str {
        match self {
            Self::V1(_) => ARTIFACT_FORMAT,
            Self::V2(_) => ARTIFACT_FORMAT_V2,
        }
    }

    pub fn execute_entry(&self, limits: RunLimitsV2) -> Result<RunOutput, Box<Diagnostic>> {
        match self {
            Self::V1(verified) => {
                let lim = RunLimits {
                    max_steps: limits.max_steps,
                };
                execute(verified, lim).map(RunOutput::V1)
            }
            Self::V2(verified) => {
                let verified = utiny_ir::v2::materialize_lazy_functions(verified.clone())?;
                execute_v2_with_output(&verified, limits).map(RunOutput::V2)
            }
        }
    }

    pub fn execute_v1_function(
        &self,
        name: &str,
        args: &[RuntimeValue],
        limits: RunLimits,
    ) -> Result<Option<RuntimeValue>, Box<Diagnostic>> {
        match self {
            Self::V1(verified) => {
                execute_function(verified, name, args, limits, DEFAULT_MAX_FRAMES)
            }
            Self::V2(_) => Err(Diagnostic::project_config(
                "E-ARTIFACT-FORMAT",
                "program is IR v2; use execute_v2_function",
                "call execute_v2_function for v2 programs",
            )),
        }
    }

    pub fn execute_v2_function(
        &self,
        name: &str,
        args: &[VmValue],
        limits: RunLimitsV2,
    ) -> Result<VmExecResult, Box<Diagnostic>> {
        match self {
            Self::V2(verified) => execute_v2_function_with_output(verified, name, args, limits),
            Self::V1(_) => Err(Diagnostic::project_config(
                "E-ARTIFACT-FORMAT",
                "program is IR v1; use execute_v1_function",
                "call execute_v1_function for v1 programs",
            )),
        }
    }
}

/// Pure-compiler `check` outcome (no Agent/Harness/Loop control envelope).
#[derive(Debug, Clone)]
pub struct CheckOutcome {
    pub ok: bool,
    pub snapshot_id: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
    pub sources: BTreeMap<String, String>,
    pub error_count: usize,
    pub warning_count: usize,
    pub suppressed_cascade_count: usize,
    pub truncation: Option<TruncationMeta>,
    pub reuse: Reuse,
}

impl CheckOutcome {
    pub fn into_report(self) -> DiagnosticReport {
        let exit_code = if self.ok {
            0
        } else if self.snapshot_id.is_some() {
            1
        } else {
            2
        };
        let truncated_total = self
            .truncation
            .as_ref()
            .filter(|t| t.truncated)
            .map(|t| t.total_count);
        DiagnosticReport {
            exit_code,
            diagnostics: self.diagnostics,
            sources: self.sources,
            suppressed_cascade_count: self.suppressed_cascade_count,
            truncated_total,
        }
    }
}

/// Pure-compiler in-memory `build` outcome (verified executable IR + warnings + cache reuse stats).
#[derive(Debug, Clone)]
pub struct BuildOutcome {
    pub snapshot_id: String,
    pub artifact_format: &'static str,
    pub target: String,
    pub program: CompiledProgram,
    pub warnings: Vec<Diagnostic>,
    pub sources: BTreeMap<String, String>,
    pub reuse: Reuse,
}

pub(crate) struct AnalysisOutcome {
    pub(crate) program: AnalyzedProgram,
    pub(crate) finalized: FinalizedDiagnostics,
    pub(crate) sources: BTreeMap<String, String>,
    /// Verified per-file modules of a modular v2 frontend; empty otherwise.
    pub(crate) modules: Vec<VerifiedModuleIrV2>,
}
