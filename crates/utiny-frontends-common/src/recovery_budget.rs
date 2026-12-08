//! The recovery-step budget shared by the frontend parsers.
//!
//! Every parser drives bounded error recovery from the same limits of
//! the diagnostic bag: one parse run may attempt at most
//! `DiagnosticLimits::max_recovery_steps` recovery advances. When the
//! budget is exhausted the parser must drain its token stream to
//! guarantee bounded termination on pathological inputs; this kernel
//! refuses the step and leaves the drain action to the caller.

use utiny_core::diagnostic::DiagnosticLimits;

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
    /// exhausted; the counter stays pinned at `max`, so repeated calls
    /// keep refusing and the caller can drain its input exactly once.
    pub fn try_step(&mut self) -> bool {
        if self.steps >= self.max {
            return false;
        }
        self.steps += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_survives_copying_mid_run() {
        let mut budget = RecoveryBudget::new(2);
        assert!(budget.try_step());
        let snapshot = budget;
        assert!(budget.try_step());
        assert!(!budget.try_step());
        assert_eq!(snapshot.steps(), 1);
        assert_eq!(snapshot.max(), 2);
    }
}
