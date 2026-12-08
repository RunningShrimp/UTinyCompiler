use std::collections::BTreeMap;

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
mod tests {
    use super::*;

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
