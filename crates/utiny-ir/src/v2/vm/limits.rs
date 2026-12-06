use super::*;

pub const DEFAULT_MAX_MEMORY_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MEMORY_BUDGET: usize = 64 * 1024 * 1024;
pub const DEFAULT_MAX_GOROUTINES: usize = 256;
pub const MAX_GOROUTINE_BUDGET: usize = 4_096;
pub const DEFAULT_QUANTUM_STEPS: u64 = 64;
pub const MAX_QUANTUM_STEPS: u64 = 1_024;
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 1024 * 1024;
pub const MAX_OUTPUT_BUDGET: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct RunLimitsV2 {
    pub max_steps: u64,
    pub max_frames: usize,
    pub max_memory_bytes: usize,
    pub max_goroutines: usize,
    pub quantum_steps: u64,
    pub max_output_bytes: usize,
}

impl Default for RunLimitsV2 {
    fn default() -> Self {
        Self {
            max_steps: 1_000_000,
            max_frames: DEFAULT_MAX_FRAMES,
            max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
            max_goroutines: DEFAULT_MAX_GOROUTINES,
            quantum_steps: DEFAULT_QUANTUM_STEPS,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }
}

pub(super) fn validate_limits(limits: RunLimitsV2) -> DiagnosticResult<()> {
    if limits.max_steps == 0 || limits.max_steps > MAX_STEP_BUDGET {
        return Err(Diagnostic::project_config(
            "E-VM-BUDGET",
            "execution step budget is invalid or exceeds maximum",
            "use max_steps between 1 and 10000000",
        ));
    }
    if limits.max_frames == 0 || limits.max_frames > MAX_FRAME_BUDGET {
        return Err(Diagnostic::project_config(
            "E-VM-FRAME-BUDGET",
            "execution call depth budget is invalid or exceeds maximum",
            "use max_frames between 1 and 1024",
        ));
    }
    if limits.max_memory_bytes == 0 || limits.max_memory_bytes > MAX_MEMORY_BUDGET {
        return Err(Diagnostic::project_config(
            "E-VM-MEMORY-BUDGET",
            "execution memory budget is invalid or exceeds maximum",
            "use max_memory_bytes between 1 and 67108864",
        ));
    }
    if limits.max_goroutines == 0 || limits.max_goroutines > MAX_GOROUTINE_BUDGET {
        return Err(Diagnostic::project_config(
            "E-VM-GOROUTINE-BUDGET",
            "execution goroutine budget is invalid or exceeds maximum",
            "use max_goroutines between 1 and 4096",
        ));
    }
    if limits.quantum_steps == 0 || limits.quantum_steps > MAX_QUANTUM_STEPS {
        return Err(Diagnostic::project_config(
            "E-VM-BUDGET",
            "execution quantum_steps is invalid or exceeds maximum",
            "use quantum_steps between 1 and 1024",
        ));
    }
    Ok(())
}
