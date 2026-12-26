//! Contract tests for `utiny_frontend_kit::depth` (`DepthGuard` & `RecoveryBudget`).

use utiny_base::diagnostic::DiagnosticLimits;
use utiny_frontend_kit::{DepthGuard, RecoveryBudget};

#[test]
fn test_p43a_01_recovery_budget_spends_steps_then_refuses() {
    let mut budget = RecoveryBudget::new(3);
    assert_eq!(budget.steps(), 0);
    assert_eq!(budget.max(), 3);
    assert!(budget.try_step());
    assert!(budget.try_step());
    assert!(budget.try_step());
    assert!(!budget.try_step());
    assert!(!budget.try_step());
    assert_eq!(budget.steps(), 3);
}

#[test]
fn test_p43a_02_depth_guard_reports_overflow_and_leave_saturates() {
    let mut guard = DepthGuard::new(2);
    assert_eq!(guard.depth(), 0);
    assert!(guard.enter());
    assert!(guard.enter());
    assert!(!guard.enter());
    assert_eq!(guard.depth(), 2);
    guard.leave();
    guard.leave();
    guard.leave();
    assert_eq!(guard.depth(), 0);
}

#[test]
fn test_p43a_03_limits_derive_budgets_and_zero_budgets_refuse_all() {
    let limits = DiagnosticLimits::default();
    let derived = RecoveryBudget::from_limits(&limits);
    assert_eq!(derived.max(), limits.max_recovery_steps);
    let mut zero = RecoveryBudget::new(0);
    assert!(!zero.try_step());
    let mut zero_depth = DepthGuard::new(0);
    assert!(!zero_depth.enter());
}
