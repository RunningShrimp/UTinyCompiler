use std::collections::BTreeMap;

use utiny_frontends_common::ScopeStack;

#[test]
fn t01_lookup_walks_outward_with_shadowing() {
    let mut st = ScopeStack::new();
    st.push();
    st.define("x", 1i32);
    st.push();
    st.define("x", 2i32);
    assert_eq!(st.lookup("x"), Some(&2));
    st.pop();
    assert_eq!(st.lookup("x"), Some(&1));
}

#[test]
fn t02_define_overwrites_current_scope_and_popped_scope_carries_latest() {
    let mut st = ScopeStack::new();
    st.push();
    st.define("v", "first");
    st.define("v", "second");
    assert_eq!(st.lookup("v"), Some(&"second"));
    let popped = st.pop().expect("scope must pop");
    assert_eq!(popped.get("v"), Some(&"second"));
}

#[test]
fn t03_lookup_in_current_scope_does_not_cross() {
    let mut st = ScopeStack::new();
    st.push();
    st.define("outer_only", 7);
    st.push();
    assert_eq!(st.lookup_in_current("outer_only"), None);
    assert_eq!(st.lookup("outer_only"), Some(&7));
}

#[test]
fn t04_iter_scopes_rev_yields_innermost_first() {
    let mut st = ScopeStack::new();
    st.push();
    st.define("a", 1);
    st.push();
    st.define("b", 2);
    let order: Vec<&str> = st
        .iter_scopes_rev()
        .flat_map(|s| s.keys().map(|k| k.as_str()))
        .collect();
    assert_eq!(order, vec!["b", "a"]);
}

#[test]
fn t05_lookup_mut_targets_innermost_binding_only() {
    #[derive(Clone, Copy, PartialEq)]
    struct Counter {
        reads: i32,
    }

    let mut st = ScopeStack::new();
    st.push();
    st.define("c", Counter { reads: 0 });
    st.push();
    st.define("c", Counter { reads: 0 });
    if let Some(v) = st.lookup_mut("c") {
        v.reads += 1;
    }
    assert_eq!(st.lookup("c").map(|c| c.reads), Some(1));
    st.pop();
    assert_eq!(st.lookup("c").map(|c| c.reads), Some(0));
}

#[test]
fn t06_pop_on_empty_is_none_and_depth_tracks() {
    let mut st: ScopeStack<u8> = ScopeStack::new();
    assert_eq!(st.pop(), None);
    assert_eq!(st.depth(), 0);
    st.push();
    st.push();
    assert_eq!(st.depth(), 2);
    st.pop();
    st.pop();
    assert_eq!(st.depth(), 0);
}

#[test]
fn t07_root_scope_and_single_construction() {
    let mut base = BTreeMap::new();
    base.insert("p".to_owned(), 9);
    let mut st = ScopeStack::from_scope(base);
    assert_eq!(st.root().and_then(|s| s.get("p")), Some(&9));
    st.push();
    st.define("q", 3);
    assert_eq!(st.root().and_then(|s| s.get("q")), None);
}

#[test]
fn t08_root_mut_seeds_outermost_scope() {
    let mut st: ScopeStack<u8> = ScopeStack::new();
    assert_eq!(st.root_mut().map(|root| root.len()), None);
    st.push();
    if let Some(root) = st.root_mut() {
        root.insert("seed".to_owned(), 7);
    }
    st.push();
    st.define("seed", 1);
    assert_eq!(st.lookup("seed"), Some(&1));
    st.pop();
    assert_eq!(st.lookup("seed"), Some(&7));
}
