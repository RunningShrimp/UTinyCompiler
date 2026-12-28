use std::collections::BTreeMap;

use utiny_base::diagnostic::{Diagnostic, TruncationMeta};
use utiny_base::diagnostic_bag::FinalizedDiagnostics;
use utiny_frontends::spi::{BridgeAbiSurface, BridgeCompileOutput};
use utiny_ir::ssa::{SsaModule, Verified};
use utiny_ir::v2::{ProgramIrV2, VerifiedIrV2, VerifiedModuleIrV2};

use crate::artifact_io::DiagnosticReport;
use crate::cache::Reuse;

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
    V2(Option<ProgramIrV2>),
    V3(Vec<SsaModule<Verified>>),
    Mixed {
        v2: Option<ProgramIrV2>,
        v3: Vec<SsaModule<Verified>>,
    },
    Bridge {
        ssa: Vec<SsaModule<Verified>>,
        bridges: Vec<BridgeCompileOutput>,
    },
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum CompiledProgram {
    V2(VerifiedIrV2),
    V3 {
        snapshot_id: String,
        target: String,
        module: SsaModule<Verified>,
    },
    Mixed {
        v2: VerifiedIrV2,
        v3: SsaModule<Verified>,
    },
    Bridge {
        snapshot_id: String,
        target: String,
        ssa: Option<SsaModule<Verified>>,
        bridges: Vec<BridgeCompileOutput>,
    },
}

impl CompiledProgram {
    pub fn snapshot_id(&self) -> &str {
        match self {
            Self::V2(ir) => &ir.program().snapshot_id,
            Self::V3 { snapshot_id, .. } => snapshot_id,
            Self::Mixed { v2, .. } => &v2.program().snapshot_id,
            Self::Bridge { snapshot_id, .. } => snapshot_id,
        }
    }

    pub fn target(&self) -> &str {
        match self {
            Self::V2(ir) => &ir.program().target,
            Self::V3 { target, .. } => target,
            Self::Mixed { v2, .. } => &v2.program().target,
            Self::Bridge { target, .. } => target,
        }
    }

    pub fn artifact_format(&self) -> &'static str {
        match self {
            Self::V2(_) => "utiny.ir.v2",
            Self::V3 { .. } => "utiny.ir.v3",
            Self::Mixed { .. } => "utiny.ir.mixed.v2v3",
            Self::Bridge { .. } => "utiny.ir.bridge",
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
    /// Verified per-unit modules of a modular SSA IR v3 frontend; empty otherwise.
    pub(crate) ssa_modules: Vec<SsaModule<Verified>>,
    /// ABI surfaces exported/imported by `NativeBridge` modules; empty otherwise.
    pub(crate) abi_surfaces: Vec<BridgeAbiSurface>,
}
