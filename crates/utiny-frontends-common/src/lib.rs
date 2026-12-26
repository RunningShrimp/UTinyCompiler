//! Shared parser-infrastructure kernels for the utiny frontends.
//!
//! ADR-018 Phase 4 extracts the machinery every language parser
//! re-implements into one dependency-light crate: today the bounded
//! recovery budget, the nesting-depth guard, and the nested-scope
//! symbol stack. Language crates depend on this crate instead of
//! carrying per-frontend copies; the facade utiny-frontends and the
//! layers above it stay untouched.
//!
//! The crate depends only on utiny-core (for the diagnostic limits
//! that parameterize the recovery budget) and never on a language
//! crate, so the dependency graph stays acyclic below the SPI.

use std::collections::BTreeMap;
use utiny_base::diagnostic::DiagnosticLimits;

// --- depth_guard ---
// The nesting-depth guard shared by the frontend parsers.
//
// Recursive descent parsers bound their nesting so pathological inputs
// cannot drive unbounded recursion. Each language picks its own
// maximum; the kernel
// owns the enter/refuse/leave contract around that maximum.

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

#[cfg(test)]
mod depth_guard_tests {
    use crate::DepthGuard;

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
}

// --- recovery_budget ---
// The recovery-step budget shared by the frontend parsers.
//
// Every parser drives bounded error recovery from the same limits of
// the diagnostic bag: one parse run may attempt at most
// `DiagnosticLimits::max_recovery_steps` recovery advances. When the
// budget is exhausted the parser must drain its token stream to
// guarantee bounded termination on pathological inputs; this kernel
// refuses the step and leaves the drain action to the caller.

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
mod recovery_budget_tests {
    use crate::RecoveryBudget;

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

// --- scope_stack ---
/// Nested lexical scopes keyed by symbol name.
///
/// The innermost scope wins on lookup; values are opaque payloads owned by
/// the consumer (decl spans, read/write counters, slot indices). Scopes are
/// deterministic maps, so iteration order is stable and diagnostic output
/// stays reproducible. The kernel never inspects the payload: unused-symbol
/// reports and typo suggestions remain per-frontend policy built on
/// iter_scopes_rev and pop.
#[derive(Clone, Debug, Default)]
pub struct ScopeStack<V> {
    scopes: Vec<BTreeMap<String, V>>,
}

impl<V> ScopeStack<V> {
    pub fn new() -> Self {
        Self { scopes: Vec::new() }
    }

    /// Starts a stack whose root scope already holds bindings, mirroring
    /// parsers that seed function-parameter scopes before lowering a body.
    pub fn from_scope(scope: BTreeMap<String, V>) -> Self {
        Self {
            scopes: vec![scope],
        }
    }

    pub fn push(&mut self) {
        self.scopes.push(BTreeMap::new());
    }

    /// Pops the innermost scope so the consumer can walk it for
    /// unused-symbol warnings; None when the stack is already empty.
    pub fn pop(&mut self) -> Option<BTreeMap<String, V>> {
        self.scopes.pop()
    }

    pub fn depth(&self) -> usize {
        self.scopes.len()
    }

    /// Binds a name in the innermost scope, overwriting an existing
    /// binding there (the shared frontend semantic). A define with no
    /// open scope is a no-op, matching the previous per-frontend guards.
    pub fn define(&mut self, name: impl Into<String>, value: V) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.into(), value);
        }
    }

    /// Resolves a name from the innermost scope outward.
    pub fn lookup(&self, name: &str) -> Option<&V> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v);
            }
        }
        None
    }

    /// Mutable variant of lookup targeting the innermost binding only.
    pub fn lookup_mut(&mut self, name: &str) -> Option<&mut V> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(v) = scope.get_mut(name) {
                return Some(v);
            }
        }
        None
    }

    /// Resolves a name in the innermost scope without crossing outward;
    /// used by languages where inner blocks must redeclare.
    pub fn lookup_in_current(&self, name: &str) -> Option<&V> {
        self.scopes.last().and_then(|scope| scope.get(name))
    }

    /// Scopes from innermost to outermost, for typo suggestions that
    /// collect one candidate per name across all depths.
    pub fn iter_scopes_rev(&self) -> impl DoubleEndedIterator<Item = &BTreeMap<String, V>> {
        self.scopes.iter().rev()
    }

    /// The root scope, for consumers that snapshot function-parameter
    /// bindings before entering the body.
    pub fn root(&self) -> Option<&BTreeMap<String, V>> {
        self.scopes.first()
    }

    /// Mutable access to the root scope, for consumers that seed captured
    /// names into the outermost binding layer after construction.
    pub fn root_mut(&mut self) -> Option<&mut BTreeMap<String, V>> {
        self.scopes.first_mut()
    }
}

#[cfg(test)]
mod scope_stack_tests {
    use crate::ScopeStack;
    use std::collections::BTreeMap;

    #[test]
    fn default_stack_has_no_scope() {
        let mut stack: ScopeStack<u8> = ScopeStack::new();
        assert_eq!(stack.depth(), 0);
        assert_eq!(stack.root(), None);
        assert_eq!(stack.pop(), None);
    }

    #[test]
    fn define_without_scope_is_a_noop() {
        let mut stack = ScopeStack::new();
        stack.define("lost", 1);
        assert_eq!(stack.lookup("lost"), None);
    }

    #[test]
    fn root_mut_targets_outermost_layer_only() {
        let mut stack = ScopeStack::new();
        assert_eq!(stack.root_mut().map(|root| root.len()), None);
        stack.push();
        if let Some(root) = stack.root_mut() {
            root.insert("seed".to_owned(), 1);
        }
        stack.push();
        stack.define("seed", 2);
        if let Some(root) = stack.root_mut() {
            root.insert("seed".to_owned(), 3);
        }
        assert_eq!(stack.lookup_in_current("seed"), Some(&2));
        stack.pop();
        assert_eq!(stack.lookup("seed"), Some(&3));
    }

    #[test]
    fn from_scope_root_survives_pushes() {
        let mut base = BTreeMap::new();
        base.insert("p".to_owned(), String::from("param"));
        let mut stack = ScopeStack::from_scope(base);
        stack.push();
        assert_eq!(stack.lookup("p"), Some(&String::from("param")));
    }
}
