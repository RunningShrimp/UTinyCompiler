use super::*;

pub(super) fn extract_dependencies(
    ws: &WorkspaceSnapshot,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    let mod_nodes: BTreeSet<&str> = ws.modules.iter().map(|m| m.module_id.as_str()).collect();
    let file_map: BTreeMap<&str, &str> = ws
        .snapshot
        .files
        .iter()
        .filter_map(|f| {
            std::str::from_utf8(&f.bytes)
                .ok()
                .map(|s| (f.logical_path.as_str(), s))
        })
        .collect();

    let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
    let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for m in &ws.modules {
        let mut deps = Vec::new();
        for fpath in &m.files {
            if let Some(&src) = file_map.get(fpath.as_str()) {
                for (imported, span) in crate::lexer::scan_imports(fpath, src) {
                    if mod_nodes.contains(imported.as_str()) {
                        deps.push(imported.clone());
                        edge_set.insert(FrontendGraphEdge {
                            from: m.module_id.clone(),
                            to: imported,
                            kind: "imports",
                            source: Some(SourceSpan {
                                file: fpath.clone(),
                                start: span.start,
                                end: span.end,
                            }),
                        });
                    }
                }
            }
        }
        deps.sort();
        deps.dedup();
        module_deps.insert(m.module_id.clone(), deps);
    }

    Ok(FrontendDependencyGraph {
        extra_nodes: Vec::new(),
        extra_edges: edge_set.into_iter().collect(),
        module_deps,
    })
}
