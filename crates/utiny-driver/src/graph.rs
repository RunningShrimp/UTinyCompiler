use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::Serialize;
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::workspace::WorkspaceSnapshot;
use utiny_frontends::go1::packages::{find_cycles, topo_layers_deps_first};
use utiny_frontends::registry::FrontendRegistry;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct GraphNode {
    pub id: String,
    pub kind: &'static str, // "module" | "file" | "header" | "stdlib"
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub kind: &'static str, // "includes" | "imports" | "links_stdlib" | "contains"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceSpan>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DependencyGraph {
    pub schema_version: &'static str,
    pub snapshot_id: String,
    pub language_profile: String,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub cycles: Vec<Vec<String>>,
    pub topo_layers: Vec<Vec<String>>,
}

impl DependencyGraph {
    pub fn to_dot(&self) -> String {
        let mut out = String::from("digraph utiny_dependencies {\n");
        for node in &self.nodes {
            let escaped_id = node.id.replace('"', "\\\"");
            let escaped_label = node.label.replace('"', "\\\"");
            out.push_str(&format!(
                "  \"{escaped_id}\" [label=\"{escaped_label} ({})\"];\n",
                node.kind
            ));
        }
        for edge in &self.edges {
            let from = edge.from.replace('"', "\\\"");
            let to = edge.to.replace('"', "\\\"");
            out.push_str(&format!(
                "  \"{from}\" -> \"{to}\" [label=\"{}\"];\n",
                edge.kind
            ));
        }
        out.push_str("}\n");
        out
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "profile: {}  snapshot: {}",
            self.language_profile, self.snapshot_id
        );
        let _ = writeln!(
            out,
            "nodes: {}  edges: {}  layers: {}  cycles: {}",
            self.nodes.len(),
            self.edges.len(),
            self.topo_layers.len(),
            self.cycles.len()
        );
        for (idx, layer) in self.topo_layers.iter().enumerate() {
            let _ = writeln!(out, "layer {idx}: {}", layer.join(", "));
        }
        for edge in &self.edges {
            let _ = writeln!(out, "  {} --[{}]--> {}", edge.from, edge.kind, edge.to);
        }
        if !self.cycles.is_empty() {
            for cyc in &self.cycles {
                let _ = writeln!(out, "cycle: {}", cyc.join(" -> "));
            }
        }
        out
    }
}

pub fn build_dependency_graph(
    profile: &str,
    ws: &WorkspaceSnapshot,
) -> DiagnosticResult<DependencyGraph> {
    build_dependency_graph_with_registry(FrontendRegistry::builtin(), profile, ws).map_err(|bag| {
        let first = bag.into_raw().into_iter().next().unwrap_or_else(|| {
            *Diagnostic::project_config(
                "E-GRAPH",
                "failed to build dependency graph",
                "inspect workspace imports and includes",
            )
        });
        Box::new(first)
    })
}

pub fn build_dependency_graph_with_registry(
    registry: &FrontendRegistry,
    profile: &str,
    ws: &WorkspaceSnapshot,
) -> Result<DependencyGraph, DiagnosticBag> {
    let mut node_set: BTreeSet<GraphNode> = BTreeSet::new();
    let mut edge_set: BTreeSet<GraphEdge> = BTreeSet::new();
    let mut mod_nodes: BTreeSet<String> = BTreeSet::new();
    let mut mod_edges: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for m in &ws.modules {
        mod_nodes.insert(m.module_id.clone());
        node_set.insert(GraphNode {
            id: m.module_id.clone(),
            kind: "module",
            label: m.module_id.clone(),
            path: m.dir.clone(),
            module_id: Some(m.module_id.clone()),
        });
        for f in &m.files {
            node_set.insert(GraphNode {
                id: format!("file:{f}"),
                kind: "file",
                label: f.clone(),
                path: Some(f.clone()),
                module_id: Some(m.module_id.clone()),
            });
            edge_set.insert(GraphEdge {
                from: m.module_id.clone(),
                to: format!("file:{f}"),
                kind: "contains",
                source: None,
            });
        }
        mod_edges.entry(m.module_id.clone()).or_default();
    }

    if let Some(frontend) = registry.get(profile) {
        let dep_graph = frontend.extract_dependencies(ws)?;
        for n in dep_graph.extra_nodes {
            node_set.insert(GraphNode {
                id: n.id,
                kind: n.kind,
                label: n.label,
                path: n.path,
                module_id: n.module_id,
            });
        }
        for e in dep_graph.extra_edges {
            edge_set.insert(GraphEdge {
                from: e.from,
                to: e.to,
                kind: e.kind,
                source: e.source,
            });
        }
        for (mid, mut deps) in dep_graph.module_deps {
            deps.retain(|d| mod_nodes.contains(d));
            deps.sort();
            deps.dedup();
            mod_edges.insert(mid, deps);
        }
    }

    let cycles = find_cycles(&mod_nodes, &mod_edges);
    let topo_layers = if cycles.is_empty() {
        topo_layers_deps_first(&mod_nodes, &mod_edges)
    } else {
        Vec::new()
    };

    Ok(DependencyGraph {
        schema_version: "utiny.graph.v1",
        snapshot_id: ws.snapshot.id.clone(),
        language_profile: profile.to_owned(),
        nodes: node_set.into_iter().collect(),
        edges: edge_set.into_iter().collect(),
        cycles,
        topo_layers,
    })
}
