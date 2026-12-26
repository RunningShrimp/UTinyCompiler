use super::*;
pub(super) fn c11_header_map(
    ws: &WorkspaceSnapshot,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let virtual_headers = if ws.stdlib {
        utiny_stdlib::virtual_c11_headers()
    } else {
        BTreeMap::new()
    };
    let mut header_map = virtual_headers.clone();
    for h in &ws.headers {
        if let Ok(s) = std::str::from_utf8(&h.bytes) {
            header_map.insert(h.logical_path.clone(), s.to_owned());
        }
    }
    // Single-translation-unit idiom: `#include "impl.c"` inlines a sibling
    // module source as plain text (clang semantics; expat's xmltok.c). Both
    // extraction and compilation share this pool; the unit compiler skips
    // files inlined this way via its own quoted-include scan.
    for m in &ws.modules {
        for f in &m.files {
            let logical = match &m.dir {
                Some(d) if !d.is_empty() => format!("{d}/{f}"),
                _ => f.clone(),
            };
            if let Some(entry) = ws.snapshot.files.iter().find(|c| c.logical_path == logical) {
                if let Ok(s) = std::str::from_utf8(&entry.bytes) {
                    header_map.insert(logical.clone(), s.to_owned());
                }
            }
        }
    }
    (virtual_headers, header_map)
}

pub(super) fn extract_c11_dependencies(
    ws: &WorkspaceSnapshot,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    extract_c_dependencies_with_mode(ws, utiny_frontend_cpreproc::CStandardMode::C11)
}

pub(super) fn extract_c_dependencies_with_mode(
    ws: &WorkspaceSnapshot,
    mode: utiny_frontend_cpreproc::CStandardMode,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    let mut node_set: BTreeSet<FrontendGraphNode> = BTreeSet::new();
    let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
    let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

    let (virtual_headers, header_map) = c11_header_map(ws);
    for h in &ws.headers {
        node_set.insert(FrontendGraphNode {
            id: format!("header:{}", h.logical_path),
            kind: "header",
            label: h.logical_path.clone(),
            path: Some(h.logical_path.clone()),
            module_id: None,
        });
    }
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
    for m in &ws.modules {
        let mut inc_dirs = m.include_dirs.clone();
        inc_dirs.extend(ws.include_dirs.iter().cloned());
        let mut defs = ws.defines.clone();
        defs.extend(m.defines.clone());
        for f in &m.files {
            if let Some(&src) = file_map.get(f.as_str()) {
                if let Ok(unit) = utiny_frontend_cpreproc::preprocess_unit_with_mode(
                    f,
                    src,
                    &header_map,
                    &inc_dirs,
                    &defs,
                    mode,
                ) {
                    for (from_f, to_h) in unit.include_edges {
                        let from_id = if virtual_headers.contains_key(&from_f) {
                            format!("stdlib:{from_f}")
                        } else if header_map.contains_key(&from_f) {
                            format!("header:{from_f}")
                        } else {
                            format!("file:{from_f}")
                        };
                        let is_virtual = virtual_headers.contains_key(&to_h)
                            && !ws.headers.iter().any(|h| h.logical_path == to_h);
                        let to_id = if is_virtual {
                            format!("stdlib:{to_h}")
                        } else {
                            format!("header:{to_h}")
                        };
                        node_set.insert(FrontendGraphNode {
                            id: to_id.clone(),
                            kind: if is_virtual { "stdlib" } else { "header" },
                            label: to_h.clone(),
                            path: if is_virtual { None } else { Some(to_h) },
                            module_id: None,
                        });
                        edge_set.insert(FrontendGraphEdge {
                            from: from_id,
                            to: to_id,
                            kind: if is_virtual {
                                "links_stdlib"
                            } else {
                                "includes"
                            },
                            source: None,
                        });
                    }
                }
            }
        }
        module_deps.entry(m.module_id.clone()).or_default();
    }

    Ok(FrontendDependencyGraph {
        extra_nodes: node_set.into_iter().collect(),
        extra_edges: edge_set.into_iter().collect(),
        module_deps,
    })
}

pub(super) fn build_c_semicolon_suggestion(
    diagnostic: &Diagnostic,
    snapshot: &Snapshot,
) -> Option<DiagnosticSuggestion> {
    if diagnostic.constraint_id.as_deref() != Some("syntax.return_semicolon") {
        return None;
    }
    let span = diagnostic.primary.as_ref()?;
    let original = snapshot
        .files
        .iter()
        .find(|f| f.logical_path == span.file)
        .and_then(|f| f.bytes.get(span.start..span.end))?;
    if original != b"}" {
        return None;
    }
    SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.start,
        ";",
        Applicability::MachineApplicable,
        "insert missing `;`",
    )
}

// ============================================================================
// 3. C11V2Frontend (`c11/0.2`)
// ============================================================================

pub struct C11V2Frontend;
