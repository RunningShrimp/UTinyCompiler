//! Nesting-depth guard and bounded error-recovery budget shared by all frontend parsers.

use utiny_base::diagnostic::DiagnosticLimits;

/// The nesting-depth guard of one parse run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepthGuard {
    depth: usize,
    max: usize,
}

impl DepthGuard {
    /// A guard refusing nesting beyond `max` levels.
    pub fn new(max: usize) -> Self {
        Self { depth: 0, max }
    }

    /// A guard resuming an inherited depth, as when a sub-parser
    /// continues nesting from its parent's level.
    pub fn resumed(depth: usize, max: usize) -> Self {
        Self { depth, max }
    }

    /// The current nesting depth.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// The configured maximum nesting depth.
    pub fn max(&self) -> usize {
        self.max
    }

    /// Enters one nesting level. Returns `false` at the maximum and
    /// keeps the counter unchanged, so the caller emits one diagnostic
    /// and bails instead of recursing.
    pub fn enter(&mut self) -> bool {
        if self.depth >= self.max {
            return false;
        }
        self.depth += 1;
        true
    }

    /// Leaves one nesting level. Leaving never underflows the counter.
    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

/// The bounded recovery budget of one parse run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryBudget {
    steps: usize,
    max: usize,
}

impl RecoveryBudget {
    /// A budget allowing at most `max` recovery advances.
    pub fn new(max: usize) -> Self {
        Self { steps: 0, max }
    }

    /// The budget read from the diagnostic limits of a parse run.
    pub fn from_limits(limits: &DiagnosticLimits) -> Self {
        Self::new(limits.max_recovery_steps)
    }

    /// Recovery advances spent so far.
    pub fn steps(&self) -> usize {
        self.steps
    }

    /// The total number of allowed recovery advances.
    pub fn max(&self) -> usize {
        self.max
    }

    /// Spends one recovery advance. Returns `false` once the budget is
    /// exhausted; the counter stays pinned at `max`.
    pub fn try_step(&mut self) -> bool {
        if self.steps >= self.max {
            return false;
        }
        self.steps += 1;
        true
    }

    /// Returns `true` when the recovery budget has reached `max`.
    pub fn is_exhausted(&self) -> bool {
        self.steps >= self.max
    }
}

#[cfg(test)]
mod tests {
    use crate::depth::{DepthGuard, RecoveryBudget};

    #[test]
    fn guard_resumes_inherited_depth() {
        let mut sub = DepthGuard::resumed(1, 1);
        assert!(!sub.enter());
        sub = DepthGuard::resumed(0, 1);
        assert!(sub.enter());
        assert!(!sub.enter());
    }

    #[test]
    fn guard_tracks_balanced_nesting() {
        let mut guard = DepthGuard::new(1);
        assert!(guard.enter());
        assert!(!guard.enter());
        guard.leave();
        assert_eq!(guard.depth(), 0);
        assert!(guard.enter());
        assert_eq!(guard.depth(), 1);
    }

    #[test]
    fn budget_survives_copying_mid_run() {
        let mut budget = RecoveryBudget::new(2);
        assert!(budget.try_step());
        let snapshot = budget;
        assert!(budget.try_step());
        assert!(!budget.try_step());
        assert!(budget.is_exhausted());
        assert_eq!(snapshot.steps(), 1);
        assert_eq!(snapshot.max(), 2);
    }
}
