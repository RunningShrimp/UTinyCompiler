//! Regression tests for FIX-03: a `use` whose first path segment names the
//! crate itself (`pub use anyhow as format_err;`, `rust-anyhow/src/lib.rs:286`)
//! is a legal Rust-2018 self-reference, not a cross-crate import. The module
//! dependency graph must not turn it into a `crate -> crate` self edge, or the
//! driver reports a bogus `E-DEP-CYCLE`.

use super::rust2024_frontend::extract_rust_dependencies;
use crate::RUST2024_PROFILE;
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::source::{CapturedFile, Snapshot};
use utiny_base::workspace_model::{DiscoveryMode, ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::graph::find_cycles;
use utiny_frontend_spi::spi::FrontendDependencyGraph;

/// Builds a workspace snapshot; each entry is (module id, [(file path, text)]).
fn ws_with_modules(entries: &[(&str, &[(&str, &str)])]) -> WorkspaceSnapshot {
    let mut files = Vec::new();
    let mut modules = Vec::new();
    for (id, crate_files) in entries {
        let mut paths = Vec::new();
        for (path, text) in *crate_files {
            files.push(CapturedFile {
                logical_path: (*path).to_owned(),
                bytes: text.as_bytes().to_vec(),
                digest: String::new(),
            });
            paths.push((*path).to_owned());
        }
        modules.push(ModuleSnapshot {
            module_id: (*id).to_owned(),
            language_profile: RUST2024_PROFILE.to_owned(),
            dir: None,
            files: paths,
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
        });
    }
    WorkspaceSnapshot {
        snapshot: Snapshot {
            id: "test".to_owned(),
            files,
            diagnostics: Vec::new(),
        },
        discovery: DiscoveryMode::Explicit,
        module_path: None,
        modules,
        headers: Vec::new(),
        include_dirs: Vec::new(),
        defines: BTreeMap::new(),
        stdlib: false,
        entry_module: None,
        forced_includes: Vec::new(),
        language_standard: None,
    }
}

fn cycles_of(graph: &FrontendDependencyGraph) -> Vec<Vec<String>> {
    let nodes: BTreeSet<String> = graph.module_deps.keys().cloned().collect();
    find_cycles(&nodes, &graph.module_deps)
}

#[test]
fn fix03_self_referencing_use_is_not_a_dep_cycle() {
    let ws = ws_with_modules(&[(
        "anyhow",
        &[
            ("src/lib.rs", "pub use anyhow as format_err;\n"),
            ("src/macros.rs", "macro_rules! anyhow { () => {}; }\n"),
        ],
    )]);
    let graph = extract_rust_dependencies(&ws).expect("dependency graph");
    let self_edges = graph
        .module_deps
        .get("anyhow")
        .map(|deps| deps.iter().filter(|dep| *dep == "anyhow").count())
        .unwrap_or(0);
    assert_eq!(self_edges, 0, "`use <own crate>` must not add a self edge");
    assert!(
        cycles_of(&graph).is_empty(),
        "a crate referring to itself by name is not a circular dependency"
    );
}

#[test]
fn fix03_real_cross_crate_cycle_is_still_detected() {
    // Two distinct crates importing each other: alpha -> beta -> alpha stays a
    // genuine cycle — excluding self edges must not hide it.
    let ws = ws_with_modules(&[
        ("alpha", &[("alpha/src/lib.rs", "use beta::thing;\n")]),
        ("beta", &[("beta/src/lib.rs", "use alpha::thing;\n")]),
    ]);
    let graph = extract_rust_dependencies(&ws).expect("dependency graph");
    assert!(
        !cycles_of(&graph).is_empty(),
        "alpha -> beta -> alpha is a real circular dependency"
    );
}

#[test]
fn fix03_cross_crate_import_edge_is_kept() {
    // A plain cross-crate import must still produce the module dep edge.
    let ws = ws_with_modules(&[
        ("alpha", &[("alpha/src/lib.rs", "use beta::thing;\n")]),
        ("beta", &[("beta/src/lib.rs", "pub fn thing() {}\n")]),
    ]);
    let graph = extract_rust_dependencies(&ws).expect("dependency graph");
    assert_eq!(
        graph.module_deps.get("alpha").map(Vec::as_slice),
        Some(&["beta".to_owned()][..]),
        "alpha -> beta import edge must survive"
    );
}
