//! P4.2a contract: five-layer red-green query facade in the driver.

use utiny_driver::{LayerState, QueryDep, QueryLayer, QueryLayers, QueryValue};

const TOOL: &str = "build-x";

fn src(path: &str) -> QueryDep {
    QueryDep::Source(path.to_string())
}

fn chain(layer: QueryLayer, id: &str) -> QueryDep {
    QueryDep::Layer(layer, id.to_string())
}

fn tool() -> QueryDep {
    QueryDep::Toolchain(TOOL.to_string())
}

fn text(v: &QueryValue) -> &str {
    match v {
        QueryValue::Text(s) => s.as_str(),
        _ => panic!("expected Text value"),
    }
}

fn reuse_text(state: LayerState) -> String {
    match state {
        LayerState::Reuse(v) => text(&v).to_string(),
        LayerState::Stale => panic!("expected reuse, got stale"),
    }
}

#[test]
fn test_p42a_01_first_lookup_stale_then_publish_reuse() {
    let engine = QueryLayers::new();
    engine.set_toolchain(TOOL);
    engine.set_source("app.c", b"int main(void) { return 0; }");
    let deps = [src("app.c"), tool()];
    assert!(matches!(
        engine.lookup(QueryLayer::Hir, "app", &deps),
        LayerState::Stale
    ));
    let s = engine.stats();
    assert_eq!((s.computed, s.reused, s.stale), (0, 0, 1));
    engine.publish(
        QueryLayer::Hir,
        "app",
        QueryValue::Text("hir-app-v1".into()),
        &deps,
    );
    assert_eq!(
        reuse_text(engine.lookup(QueryLayer::Hir, "app", &deps)),
        "hir-app-v1"
    );
    let s = engine.stats();
    assert_eq!((s.computed, s.reused, s.stale), (1, 1, 1));
}

#[test]
fn test_p42a_02_source_edit_propagates_transitively() {
    let engine = QueryLayers::new();
    engine.set_toolchain(TOOL);
    engine.set_source("a.c", b"int a(void) { return 1; }");
    engine.set_source("b.c", b"int b(void) { return 2; }");
    for m in ["a", "b"] {
        let sd = [src(&format!("{m}.c")), tool()];
        engine.publish(
            QueryLayer::Hir,
            m,
            QueryValue::Text(format!("hir-{m}")),
            &sd,
        );
        let ld = [chain(QueryLayer::Hir, m), tool()];
        engine.publish(
            QueryLayer::Lir,
            m,
            QueryValue::Text(format!("lir-{m}")),
            &ld,
        );
    }
    assert_eq!(
        reuse_text(engine.lookup(QueryLayer::Hir, "b", &[src("b.c"), tool()])),
        "hir-b"
    );
    assert_eq!(
        reuse_text(engine.lookup(QueryLayer::Lir, "b", &[chain(QueryLayer::Hir, "b"), tool()])),
        "lir-b"
    );
    engine.set_source("a.c", b"int a(void) { return 11; }");
    assert!(matches!(
        engine.lookup(QueryLayer::Hir, "a", &[src("a.c"), tool()]),
        LayerState::Stale
    ));
    // downstream stays green until the upstream cell is republished
    assert_eq!(
        reuse_text(engine.lookup(QueryLayer::Lir, "a", &[chain(QueryLayer::Hir, "a"), tool()])),
        "lir-a"
    );
    engine.publish(
        QueryLayer::Hir,
        "a",
        QueryValue::Text("hir-a2".into()),
        &[src("a.c"), tool()],
    );
    assert!(matches!(
        engine.lookup(QueryLayer::Lir, "a", &[chain(QueryLayer::Hir, "a"), tool()]),
        LayerState::Stale
    ));
    engine.publish(
        QueryLayer::Lir,
        "a",
        QueryValue::Text("lir-a2".into()),
        &[chain(QueryLayer::Hir, "a"), tool()],
    );
    assert_eq!(
        reuse_text(engine.lookup(QueryLayer::Lir, "a", &[chain(QueryLayer::Hir, "a"), tool()])),
        "lir-a2"
    );
    // untouched b side never went stale
    assert_eq!(
        reuse_text(engine.lookup(QueryLayer::Hir, "b", &[src("b.c"), tool()])),
        "hir-b"
    );
    assert_eq!(
        reuse_text(engine.lookup(QueryLayer::Lir, "b", &[chain(QueryLayer::Hir, "b"), tool()])),
        "lir-b"
    );
}

#[test]
fn test_p42a_03_toolchain_change_invalidates_all_layers() {
    let engine = QueryLayers::new();
    engine.set_toolchain(TOOL);
    engine.set_source("m.c", b"int m(void) { return 3; }");
    let deps = [src("m.c"), tool()];
    engine.publish(
        QueryLayer::Obj,
        "m",
        QueryValue::Bytes(vec![1, 2, 3]),
        &deps,
    );
    assert!(matches!(
        engine.lookup(QueryLayer::Obj, "m", &deps),
        LayerState::Reuse(_)
    ));
    engine.set_toolchain("build-y");
    assert!(matches!(
        engine.lookup(QueryLayer::Obj, "m", &deps),
        LayerState::Stale
    ));
    engine.publish(
        QueryLayer::Obj,
        "m",
        QueryValue::Bytes(vec![1, 2, 3]),
        &deps,
    );
    assert!(matches!(
        engine.lookup(QueryLayer::Obj, "m", &deps),
        LayerState::Reuse(_)
    ));
}

#[test]
fn test_p42a_04_identical_source_content_keeps_cells_green() {
    let engine = QueryLayers::new();
    engine.set_toolchain(TOOL);
    engine.set_source("m.c", b"int m(void) { return 3; }");
    let deps = [src("m.c"), tool()];
    engine.publish(
        QueryLayer::Body,
        "m",
        QueryValue::Text("body-m".into()),
        &deps,
    );
    assert_eq!(
        reuse_text(engine.lookup(QueryLayer::Body, "m", &deps)),
        "body-m"
    );
    engine.set_source("m.c", b"int m(void) { return 3; }");
    assert_eq!(
        reuse_text(engine.lookup(QueryLayer::Body, "m", &deps)),
        "body-m"
    );
    let s = engine.stats();
    assert_eq!((s.computed, s.reused, s.stale), (1, 2, 0));
}

#[test]
fn test_p42a_05_evict_forces_recompute() {
    let engine = QueryLayers::new();
    engine.set_toolchain(TOOL);
    engine.set_source("m.c", b"int m(void) { return 3; }");
    let deps = [src("m.c"), tool()];
    engine.publish(
        QueryLayer::Hir,
        "m",
        QueryValue::Text("hir-m".into()),
        &deps,
    );
    assert!(matches!(
        engine.lookup(QueryLayer::Hir, "m", &deps),
        LayerState::Reuse(_)
    ));
    assert!(engine.evict_layer(QueryLayer::Hir, "m"));
    assert!(matches!(
        engine.lookup(QueryLayer::Hir, "m", &deps),
        LayerState::Stale
    ));
    assert!(!engine.evict_layer(QueryLayer::Hir, "m"));
    engine.publish(
        QueryLayer::Hir,
        "m",
        QueryValue::Text("hir-m".into()),
        &deps,
    );
    assert!(matches!(
        engine.lookup(QueryLayer::Hir, "m", &deps),
        LayerState::Reuse(_)
    ));
    let s = engine.stats();
    assert_eq!(s.computed, 2);
}

#[test]
fn test_p42a_06_unknown_source_dep_wakes_when_registered_later() {
    let engine = QueryLayers::new();
    engine.set_toolchain(TOOL);
    engine.publish(
        QueryLayer::Signature,
        "m",
        QueryValue::Text("sig-m".into()),
        &[src("late.c"), tool()],
    );
    assert_eq!(
        reuse_text(engine.lookup(QueryLayer::Signature, "m", &[src("late.c"), tool()])),
        "sig-m"
    );
    engine.set_source("late.c", b"int late(void);");
    assert!(matches!(
        engine.lookup(QueryLayer::Signature, "m", &[src("late.c"), tool()]),
        LayerState::Stale
    ));
}

#[test]
fn test_p42b_07_expected_deps_catch_unrecorded_publish_gaps() {
    // A publish that records fewer deps than the lookup asserts must not stay
    // green when one of the unrecorded inputs changes: P4.2b makes lookup
    // verify every expected dep against the recorded stamps instead of only
    // the stamps that happened to be recorded at publish time.
    let engine = QueryLayers::new();
    engine.set_source("a.c", b"int a(void);");
    engine.set_source("b.c", b"int b(void);");
    engine.set_toolchain(TOOL);
    engine.publish(
        QueryLayer::Hir,
        "m",
        QueryValue::Text("hir-m".into()),
        &[src("a.c"), tool()],
    );
    engine.set_source("b.c", b"int b(void) { return 2; }");
    assert!(
        matches!(
            engine.lookup(QueryLayer::Hir, "m", &[src("a.c"), src("b.c"), tool()]),
            LayerState::Stale
        ),
        "an expected-but-unrecorded dep change must stale the cell"
    );
}

// --- P2-3 contract pins: early cutoff over the red-green dependency graph ---
// Roadmap P2-3 requires the red-green dependency graph to cut off propagation
// across revisions. Both semantics already live in the content-addressed
// input table (set_input) and the layer-fingerprint inputs that publish
// registers; these tests pin them so a future refactor cannot regress them.

#[test]
fn test_p42a_04_identical_upstream_value_keeps_downstream_green_early_cutoff() {
    let engine = QueryLayers::new();
    engine.set_source("a.c", b"int a(void) { return 1; }");
    engine.publish(
        QueryLayer::Signature,
        "a",
        QueryValue::Text("sig-a-v1".into()),
        &[src("a.c")],
    );
    engine.publish(
        QueryLayer::Body,
        "b",
        QueryValue::Text("body-b-v1".into()),
        &[chain(QueryLayer::Signature, "a")],
    );
    assert!(
        matches!(
            engine.lookup(QueryLayer::Body, "b", &[chain(QueryLayer::Signature, "a")]),
            LayerState::Reuse(_)
        ),
        "freshly published downstream cell must be green"
    );
    // Edit the source, forcing the upstream cell stale...
    engine.set_source("a.c", b"int a(void) { return 1; } /* recompiled */");
    assert!(matches!(
        engine.lookup(QueryLayer::Signature, "a", &[src("a.c")]),
        LayerState::Stale
    ));
    // ...but the recompute reproduces the identical artifact fingerprint.
    engine.publish(
        QueryLayer::Signature,
        "a",
        QueryValue::Text("sig-a-v1".into()),
        &[src("a.c")],
    );
    // Early cutoff: the Body cell depends on the upstream layer fingerprint,
    // which is unchanged, so it stays green without recomputation.
    assert!(
        matches!(
            engine.lookup(QueryLayer::Body, "b", &[chain(QueryLayer::Signature, "a")]),
            LayerState::Reuse(_)
        ),
        "a recomputed upstream cell with an identical value must keep downstream green"
    );
    let stats = engine.stats();
    assert_eq!(
        (stats.reused, stats.stale, stats.computed),
        (2, 1, 3),
        "reused=initial body lookup + post-cutoff body lookup; stale=edited signature; computed=three publishes (a, b, a again)"
    );
}

#[test]
fn test_p42a_05_content_rollback_keeps_unaffected_cells_green() {
    let engine = QueryLayers::new();
    engine.set_source("a.c", b"int a(void) { return 1; }");
    engine.set_source("b.c", b"int b(void) { return 2; }");
    for m in ["a", "b"] {
        engine.publish(
            QueryLayer::Signature,
            m,
            QueryValue::Text(format!("sig-{m}-v1")),
            &[src(&format!("{m}.c"))],
        );
    }
    // Touch b: break it, then roll the content back. The identical
    // fingerprint must not bump the revision, so a's cell stays green.
    engine.set_source("b.c", b"int b(void) { return 99; }");
    assert!(matches!(
        engine.lookup(QueryLayer::Signature, "a", &[src("a.c")]),
        LayerState::Reuse(_)
    ));
    engine.set_source("b.c", b"int b(void) { return 2; }");
    assert!(
        matches!(
            engine.lookup(QueryLayer::Signature, "a", &[src("a.c")]),
            LayerState::Reuse(_)
        ),
        "a rollback to identical content must not invalidate unrelated cells"
    );
    // b itself is green again too: its dep stamp matches the rolled-back input.
    assert!(matches!(
        engine.lookup(QueryLayer::Signature, "b", &[src("b.c")]),
        LayerState::Reuse(_)
    ));
    let stats = engine.stats();
    assert_eq!(
        stats.reused, 3,
        "a before + a after rollback + b after rollback"
    );
    assert_eq!(stats.computed, 2, "only the two initial publishes");
}
