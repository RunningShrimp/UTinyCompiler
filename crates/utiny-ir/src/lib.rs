pub mod v2;

/// Maximum local slots per function across IR v2 verification and frontends.
pub const MAX_LOCAL_SLOTS: usize = 1024;

/// Maximum encoded artifact size in bytes (16 MiB).
pub const MAX_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;

/// Default call-frame depth budget for IR v2 execution.
pub const DEFAULT_MAX_FRAMES: usize = 256;

/// Maximum allowed execution step budget.
pub const MAX_STEP_BUDGET: u64 = 10_000_000;

/// Maximum allowed call-frame depth budget.
pub const MAX_FRAME_BUDGET: usize = 1_024;

/// Step budget wrapper shared by driver/CLI and IR v2 execution entry points.
#[derive(Debug, Clone, Copy)]
pub struct RunLimits {
    pub max_steps: u64,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            max_steps: 1_000_000,
        }
    }
}
