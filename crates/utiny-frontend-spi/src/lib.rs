//! The frontend SPI: the `LanguageFrontend` contract and the dependency-graph
//! helpers every frontend shares (`SPEC-SPI-001`, `ADR-014`, `ADR-015`,
//! `ADR-019`).

/// Dependency-graph helpers shared by the frontends and the driver (`SPEC-GRAPH-001`).
pub mod graph {
    use std::collections::{BTreeMap, BTreeSet};

    use utiny_base::workspace_model::WorkspaceSnapshot;

    use crate::spi::FrontendDependencyGraph;

    /// The dependency graph of a workspace in which no module depends on another: one node per module and no edges.
    pub fn empty_module_deps(ws: &WorkspaceSnapshot) -> FrontendDependencyGraph {
        let mut module_deps = BTreeMap::new();
        for m in &ws.modules {
            module_deps.entry(m.module_id.clone()).or_default();
        }
        FrontendDependencyGraph {
            extra_nodes: Vec::new(),
            extra_edges: Vec::new(),
            module_deps,
        }
    }

    pub fn find_cycles(
        nodes: &BTreeSet<String>,
        edges: &BTreeMap<String, Vec<String>>,
    ) -> Vec<Vec<String>> {
        struct Tarjan<'a> {
            edges: &'a BTreeMap<String, Vec<String>>,
            index: usize,
            indices: BTreeMap<String, usize>,
            lowlink: BTreeMap<String, usize>,
            stack: Vec<String>,
            on_stack: BTreeSet<String>,
            cycles: Vec<Vec<String>>,
        }
        impl<'a> Tarjan<'a> {
            fn strongconnect(&mut self, v: &str) {
                self.indices.insert(v.to_owned(), self.index);
                self.lowlink.insert(v.to_owned(), self.index);
                self.index += 1;
                self.stack.push(v.to_owned());
                self.on_stack.insert(v.to_owned());

                if let Some(neighbors) = self.edges.get(v) {
                    for w in neighbors {
                        if !self.indices.contains_key(w) {
                            self.strongconnect(w);
                            let lw = self.lowlink[w];
                            let lv = self.lowlink[v];
                            self.lowlink.insert(v.to_owned(), lv.min(lw));
                        } else if self.on_stack.contains(w) {
                            let iw = self.indices[w];
                            let lv = self.lowlink[v];
                            self.lowlink.insert(v.to_owned(), lv.min(iw));
                        }
                    }
                }

                if self.lowlink[v] == self.indices[v] {
                    let mut scc = Vec::new();
                    while let Some(w) = self.stack.pop() {
                        self.on_stack.remove(&w);
                        let done = w == v;
                        scc.push(w);
                        if done {
                            break;
                        }
                    }
                    let is_self_loop = scc.len() == 1
                        && self
                            .edges
                            .get(&scc[0])
                            .is_some_and(|ns| ns.contains(&scc[0]));
                    if scc.len() > 1 || is_self_loop {
                        scc.sort();
                        scc.push(scc[0].clone());
                        self.cycles.push(scc);
                    }
                }
            }
        }

        let mut tj = Tarjan {
            edges,
            index: 0,
            indices: BTreeMap::new(),
            lowlink: BTreeMap::new(),
            stack: Vec::new(),
            on_stack: BTreeSet::new(),
            cycles: Vec::new(),
        };
        for n in nodes {
            if !tj.indices.contains_key(n) {
                tj.strongconnect(n);
            }
        }
        tj.cycles.sort();
        tj.cycles
    }

    /// Kahn layered topological sort where dependencies appear in earlier layers (layer 0 = leaves).
    pub fn topo_layers_deps_first(
        nodes: &BTreeSet<String>,
        edges: &BTreeMap<String, Vec<String>>,
    ) -> Vec<Vec<String>> {
        // out_deg[u] = number of dependencies of u not yet placed
        let mut rem_deps: BTreeMap<String, usize> = BTreeMap::new();
        let mut rev_dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for n in nodes {
            let deps: Vec<String> = edges
                .get(n)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|d| nodes.contains(d) && d != n)
                .collect();
            rem_deps.insert(n.clone(), deps.len());
            for d in deps {
                rev_dependents.entry(d).or_default().push(n.clone());
            }
        }
        let mut layers = Vec::new();
        let mut placed = BTreeSet::new();
        loop {
            let mut wave: Vec<String> = rem_deps
                .iter()
                .filter(|(n, deg)| **deg == 0 && !placed.contains(*n))
                .map(|(n, _)| n.clone())
                .collect();
            if wave.is_empty() {
                break;
            }
            wave.sort();
            for u in &wave {
                placed.insert(u.clone());
                if let Some(dependents) = rev_dependents.get(u) {
                    for dep in dependents {
                        if let Some(c) = rem_deps.get_mut(dep) {
                            *c = c.saturating_sub(1);
                        }
                    }
                }
            }
            layers.push(wave);
        }
        layers
    }
}
pub mod profiles;
pub mod spi;
