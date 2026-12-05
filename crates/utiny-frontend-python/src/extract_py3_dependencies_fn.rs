use super::*;

// ============================================================================
// Dependency graph extraction for `utiny graph`
// ============================================================================

pub(crate) fn extract_py3_dependencies(ws: &WorkspaceSnapshot) -> FrontendDependencyGraph {
    let mut file_to_ws_mod: BTreeMap<String, String> = BTreeMap::new();
    let mut py_mod_to_ws_mod: BTreeMap<String, String> = BTreeMap::new();
    let mut py_mod_is_pkg: BTreeMap<String, bool> = BTreeMap::new();
    let mut file_map: BTreeMap<String, &str> = BTreeMap::new();

    for cf in &ws.snapshot.files {
        if let Ok(s) = std::str::from_utf8(&cf.bytes) {
            file_map.insert(cf.logical_path.clone(), s);
        }
    }
    for m in &ws.modules {
        for f in &m.files {
            file_to_ws_mod.insert(f.clone(), m.module_id.clone());
            let (py_name, is_pkg) = file_to_py_module_name(f);
            py_mod_to_ws_mod.insert(py_name.clone(), m.module_id.clone());
            py_mod_is_pkg.insert(py_name, is_pkg);
        }
    }

    let mut node_set: BTreeSet<FrontendGraphNode> = BTreeSet::new();
    let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
    let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for m in &ws.modules {
        module_deps.entry(m.module_id.clone()).or_default();
    }

    let scratch = DiagnosticBag::default();
    for m in &ws.modules {
        let mut deps = Vec::new();
        for fpath in &m.files {
            let Some(&src) = file_map.get(fpath.as_str()) else {
                continue;
            };
            let (py_name, is_pkg) = file_to_py_module_name(fpath);
            let (ast, _) = parse_module(fpath, src, Default::default());
            let mut raw_imports: Vec<(usize, Option<String>, Vec<String>, SourceSpan)> = Vec::new();
            collect_imports_for_graph(&ast.body, fpath, &mut raw_imports);
            for (level, module, names, span) in raw_imports {
                let resolved =
                    checker::resolve_relative_module(&py_name, is_pkg, level, module.as_deref());
                let mut targets: Vec<String> = Vec::new();
                match (level, &module) {
                    (0, None) => {
                        // `import a.b, c`
                        for n in &names {
                            targets.push(n.clone());
                            if let Some((parent, _)) = n.rsplit_once('.') {
                                if py_mod_to_ws_mod.contains_key(parent) {
                                    targets.push(parent.to_owned());
                                }
                            }
                        }
                    }
                    _ => {
                        if let Some(base) = resolved.clone() {
                            targets.push(base.clone());
                            for n in &names {
                                if n == "*" {
                                    continue;
                                }
                                let sub = format!("{base}.{n}");
                                if py_mod_to_ws_mod.contains_key(&sub)
                                    || is_virtual_py3_stdlib(&sub)
                                {
                                    targets.push(sub);
                                }
                            }
                        } else {
                            for n in &names {
                                targets.push(n.clone());
                            }
                        }
                    }
                }
                for target in targets {
                    if target == "__future__" {
                        continue;
                    }
                    if let Some(tws) = py_mod_to_ws_mod.get(&target) {
                        if tws != &m.module_id {
                            deps.push(tws.clone());
                            edge_set.insert(FrontendGraphEdge {
                                from: m.module_id.clone(),
                                to: tws.clone(),
                                kind: "imports",
                                source: Some(span.clone()),
                            });
                        }
                    } else if is_virtual_py3_stdlib(&target) {
                        let sid = format!("stdlib:{target}");
                        node_set.insert(FrontendGraphNode {
                            id: sid.clone(),
                            kind: "stdlib",
                            label: target.clone(),
                            path: None,
                            module_id: None,
                        });
                        edge_set.insert(FrontendGraphEdge {
                            from: m.module_id.clone(),
                            to: sid,
                            kind: "links_stdlib",
                            source: Some(span.clone()),
                        });
                    }
                }
            }
        }
        deps.sort();
        deps.dedup();
        module_deps.insert(m.module_id.clone(), deps);
    }
    let _ = scratch;
    FrontendDependencyGraph {
        extra_nodes: node_set.into_iter().collect(),
        extra_edges: edge_set.into_iter().collect(),
        module_deps,
    }
}

pub(crate) fn collect_imports_for_graph(
    stmts: &[Stmt],
    file: &str,
    out: &mut Vec<(usize, Option<String>, Vec<String>, SourceSpan)>,
) {
    collect_imports_from_stmts(stmts, &mut |level, module, names| {
        let _ = file;
        out.push((
            level,
            module,
            names,
            SourceSpan {
                file: file.to_owned(),
                start: 0,
                end: 0,
            },
        ));
    });
}
