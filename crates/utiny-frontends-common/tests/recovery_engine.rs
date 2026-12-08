//! P4.3a: contracts of the shared bounded-recovery parse kernels.
//!
//! The language frontends each carry a hand-rolled copy of the same two
//! kernels: a recovery-step budget derived from the diagnostic limits and
//! a nesting-depth guard that refuses further recursion at a per-language
//! maximum. ADR-018 Phase 4 (P4.3a) extracts the kernels into
//! `utiny-frontends-common` so the parsers share one implementation.
//! These tests pin the kernel contracts before the minilang parser
//! migrates onto them.

use utiny_core::diagnostic::DiagnosticLimits;
use utiny_frontends_common::{DepthGuard, RecoveryBudget};

#[test]
fn test_p43a_01_recovery_budget_spends_steps_then_refuses() {
    let mut budget = RecoveryBudget::new(3);
    assert_eq!(budget.steps(), 0);
    assert_eq!(budget.max(), 3);
    assert!(budget.try_step());
    assert_eq!(budget.steps(), 1);
    assert!(budget.try_step());
    assert!(budget.try_step());
    assert_eq!(budget.steps(), 3);
    // Budget exhausted: every further step is refused and the counter
    // stays pinned at the maximum, so the caller can drain its input
    // exactly once and keep bounded termination.
    assert!(!budget.try_step());
    assert!(!budget.try_step());
    assert_eq!(budget.steps(), 3);
}

#[test]
fn test_p43a_02_depth_guard_reports_overflow_and_leave_saturates() {
    let mut guard = DepthGuard::new(2);
    assert_eq!(guard.depth(), 0);
    assert!(guard.enter());
    assert_eq!(guard.depth(), 1);
    assert!(guard.enter());
    assert_eq!(guard.depth(), 2);
    // At the maximum the guard refuses further nesting and keeps the
    // counter unchanged, so the caller can emit one diagnostic and bail.
    assert!(!guard.enter());
    assert_eq!(guard.depth(), 2);
    guard.leave();
    assert_eq!(guard.depth(), 1);
    guard.leave();
    assert_eq!(guard.depth(), 0);
    // Leaving never underflows the counter.
    guard.leave();
    assert_eq!(guard.depth(), 0);
}

#[test]
fn test_p43a_03_limits_derive_budgets_and_zero_budgets_refuse_all() {
    let limits = DiagnosticLimits::default();
    let mut budget = RecoveryBudget::from_limits(&limits);
    assert_eq!(budget.max(), limits.max_recovery_steps);
    assert!(budget.try_step());
    // A zero budget refuses every step up front, mirroring a parser that
    // forbids all recovery.
    let mut zero = RecoveryBudget::new(0);
    assert_eq!(zero.max(), 0);
    assert!(!zero.try_step());
    assert_eq!(zero.steps(), 0);
    let mut flat = DepthGuard::new(0);
    assert!(!flat.enter());
    assert_eq!(flat.depth(), 0);
}
