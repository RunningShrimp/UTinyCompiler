//! Contract tests for `utiny_frontend_kit::scope::ScopeStack`.

use std::collections::BTreeMap;

use utiny_frontend_kit::ScopeStack;

#[test]
fn t01_lookup_walks_outward_with_shadowing() {
    let mut stack = ScopeStack::new();
    stack.push();
    stack.define("x", 1);
    stack.define("y", 2);
    stack.push();
    stack.define("x", 10);
    assert_eq!(stack.lookup("x"), Some(&10));
    assert_eq!(stack.lookup("y"), Some(&2));
    assert_eq!(stack.lookup("z"), None);
}

#[test]
fn t02_define_overwrites_current_scope_and_popped_scope_carries_latest() {
    let mut stack = ScopeStack::new();
    stack.push();
    stack.define("x", 1);
    stack.define("x", 2);
    let popped = stack.pop().expect("scope");
    assert_eq!(popped.get("x"), Some(&2));
}

#[test]
fn t03_lookup_in_current_scope_does_not_cross() {
    let mut stack = ScopeStack::new();
    stack.push();
    stack.define("outer", 1);
    stack.push();
    assert_eq!(stack.lookup_in_current("outer"), None);
    stack.define("inner", 2);
    assert_eq!(stack.lookup_in_current("inner"), Some(&2));
}

#[test]
fn t04_iter_scopes_rev_yields_innermost_first() {
    let mut stack = ScopeStack::new();
    stack.push();
    stack.define("a", 1);
    stack.push();
    stack.define("b", 2);
    let keys: Vec<_> = stack
        .iter_scopes_rev()
        .flat_map(|s| s.keys().map(String::as_str))
        .collect();
    assert_eq!(keys, vec!["b", "a"]);
}

#[test]
fn t05_lookup_mut_targets_innermost_binding_only() {
    let mut stack = ScopeStack::new();
    stack.push();
    stack.define("x", 1);
    stack.push();
    stack.define("x", 2);
    *stack.lookup_mut("x").expect("inner x") = 99;
    assert_eq!(stack.lookup("x"), Some(&99));
    stack.pop();
    assert_eq!(stack.lookup("x"), Some(&1));
}

#[test]
fn t06_pop_on_empty_is_none_and_depth_tracks() {
    let mut stack: ScopeStack<i32> = ScopeStack::new();
    assert_eq!(stack.depth(), 0);
    assert_eq!(stack.pop(), None);
    stack.push();
    assert_eq!(stack.depth(), 1);
    stack.pop();
    assert_eq!(stack.depth(), 0);
}

#[test]
fn t07_root_scope_and_single_construction() {
    let mut root = BTreeMap::new();
    root.insert("k".to_owned(), 7);
    let stack = ScopeStack::from_scope(root);
    assert_eq!(stack.root().and_then(|r| r.get("k")), Some(&7));
}

#[test]
fn t08_root_mut_seeds_outermost_scope() {
    let mut stack = ScopeStack::new();
    stack.push();
    stack.push();
    if let Some(root) = stack.root_mut() {
        root.insert("g".to_owned(), 5);
    }
    assert_eq!(stack.lookup("g"), Some(&5));
}
