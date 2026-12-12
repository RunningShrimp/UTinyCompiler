use super::*;

impl<'a> ProjectChecker<'a> {
    /// `defer_edge`: the import statement sits inside a function body, so it
    /// never executes at module-import time and must not join the module
    /// import graph (FIX-08: deferred imports do not close import cycles).
    pub(super) fn record_import_target_ex(
        &mut self,
        from_mod: &str,
        file: &str,
        target: &str,
        span: &Span,
        defer_edge: bool,
    ) {
        if is_unsupported_host_py3_module(target) {
            self.push_unsupported(
                file,
                span.clone(),
                format!("module `{target}` requires host IO/OS/FFI and is excluded from deterministic `py3/0.1`"),
                "use pure deterministic logic or supported virtual stdlib modules (math, itertools, functools, collections, json, re, dataclasses, typing)",
            );
            return;
        }
        if self.modules.contains_key(target) {
            self.resolved_imports
                .entry(from_mod.to_owned())
                .or_default()
                .insert(target.to_owned(), target.to_owned());
            // FIX-08: CPython never re-executes a module that is already in
            // `sys.modules`. A child importing its own ancestor package (or a
            // prefix-package fallback hit on its own ancestor) is therefore
            // not a circular import and must not join the cycle graph.
            if !defer_edge && !is_ancestor_import(from_mod, target) {
                self.module_edges
                    .entry(from_mod.to_owned())
                    .or_default()
                    .push((target.to_owned(), file.to_owned(), span.clone()));
            }
            return;
        }
        if self.stdlib_enabled && is_virtual_py3_stdlib(target) {
            self.needed_stdlib.insert(target.to_owned());
            self.resolved_imports
                .entry(from_mod.to_owned())
                .or_default()
                .insert(target.to_owned(), target.to_owned());
            return;
        }
        // Check if a prefix package exists in workspace (e.g. `import pkg.sub`)
        let mut parts: Vec<&str> = target.split('.').collect();
        while parts.len() > 1 {
            parts.pop();
            let pref = parts.join(".");
            if self.modules.contains_key(&pref) {
                if !defer_edge && !is_ancestor_import(from_mod, &pref) {
                    self.module_edges
                        .entry(from_mod.to_owned())
                        .or_default()
                        .push((pref, file.to_owned(), span.clone()));
                }
                return;
            }
        }
        self.push_import_not_found(
            file,
            span.clone(),
            format!("no module named `{target}` in workspace or virtual standard library"),
        );
    }

    pub(super) fn push_import_not_found(&mut self, file: &str, span: Span, msg: impl Into<String>) {
        let diag = Diagnostic::user_source_with_span(
            "E-PY-IMPORT-NOT-FOUND",
            "import",
            msg,
            SourceSpan {
                file: file.to_owned(),
                start: span.start,
                end: span.end,
            },
            "verify the module path exists in the workspace or supported virtual standard library",
        );
        self.bag.push_boxed(diag);
    }

    pub(super) fn push_unsupported(
        &mut self,
        file: &str,
        span: Span,
        msg: impl Into<String>,
        help: impl Into<String>,
    ) {
        let mut diag = Diagnostic::user_source_with_span(
            "E-PY-UNSUPPORTED",
            "type_check",
            msg,
            SourceSpan {
                file: file.to_owned(),
                start: span.start,
                end: span.end,
            },
            help,
        );
        diag.category = "unsupported_feature".to_owned();
        diag.note.push("recognized_unsupported".to_owned());
        self.bag.push_boxed(diag);
    }

    pub(super) fn detect_import_cycles(&mut self) {
        let mut color: BTreeMap<String, u8> = BTreeMap::new(); // 0=unvisited, 1=visiting, 2=done
        let mut stack: Vec<(String, Option<(String, Span)>)> = Vec::new();
        let mut reported_cycles: BTreeSet<String> = BTreeSet::new();

        let nodes: Vec<String> = self.modules.keys().cloned().collect();
        for n in nodes {
            if *color.get(&n).unwrap_or(&0) == 0 {
                self.dfs_cycles(&n, &mut color, &mut stack, &mut reported_cycles);
            }
        }
    }

    fn dfs_cycles(
        &mut self,
        u: &str,
        color: &mut BTreeMap<String, u8>,
        stack: &mut Vec<(String, Option<(String, Span)>)>,
        reported: &mut BTreeSet<String>,
    ) {
        color.insert(u.to_owned(), 1);
        stack.push((u.to_owned(), None));
        let edges = self.module_edges.get(u).cloned().unwrap_or_default();
        for (v, file, span) in edges {
            if let Some(last) = stack.last_mut() {
                last.1 = Some((file.clone(), span.clone()));
            }
            let c = *color.get(&v).unwrap_or(&0);
            if c == 1 {
                if let Some(pos) = stack.iter().position(|(m, _)| m == &v) {
                    let mut path: Vec<String> =
                        stack[pos..].iter().map(|(m, _)| m.clone()).collect();
                    let min_idx = path
                        .iter()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| a.cmp(b))
                        .map_or(0, |(i, _)| i);
                    path.rotate_left(min_idx);
                    let key = path.join(" -> ");
                    if reported.insert(key.clone()) {
                        let full = format!("{key} -> {}", path[0]);
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-PY-IMPORT-CYCLE",
                            "import",
                            format!("circular module import detected: {full}"),
                            SourceSpan {
                                file: file.clone(),
                                start: span.start,
                                end: span.end,
                            },
                            "break the import cycle by moving shared definitions to a separate module or guarding type-only imports with `if TYPE_CHECKING:`",
                        );
                        for (m, edge_opt) in &stack[pos..] {
                            if let Some((ef, es)) = edge_opt {
                                if ef != &file || es != &span {
                                    diag.related.push(RelatedSpan::new(
                                        ef.clone(),
                                        es.start,
                                        es.end,
                                        format!("module `{m}` participates in import cycle"),
                                    ));
                                }
                            }
                        }
                        self.bag.push_boxed(diag);
                    }
                }
            } else if c == 0 {
                self.dfs_cycles(&v, color, stack, reported);
            }
        }
        stack.pop();
        color.insert(u.to_owned(), 2);
    }

    pub(super) fn topo_sort_modules(&self) -> Vec<String> {
        let mut visited = BTreeSet::new();
        let mut order = Vec::new();
        fn visit(
            u: &str,
            edges: &BTreeMap<String, Vec<(String, String, Span)>>,
            visited: &mut BTreeSet<String>,
            order: &mut Vec<String>,
        ) {
            if !visited.insert(u.to_owned()) {
                return;
            }
            if let Some(es) = edges.get(u) {
                for (v, _, _) in es {
                    visit(v, edges, visited, order);
                }
            }
            order.push(u.to_owned());
        }
        for mid in self.modules.keys() {
            visit(mid, &self.module_edges, &mut visited, &mut order);
        }
        order
    }

    pub(super) fn collect_module_declarations(&mut self) {
        let mod_ids: Vec<String> = self.modules.keys().cloned().collect();
        for mid in mod_ids {
            let pm = &self.modules[&mid];
            let mut funcs = BTreeMap::new();
            let mut exports = BTreeSet::new();
            // FIX-10: defs nested in module-level `if`/`try`/`for`/`while`/
            // `with` blocks execute at import time in CPython, so they are
            // module declarations too (e.g. platform-guarded fallback defs).
            // Function bodies are not descended into.
            let mut pending: Vec<&Stmt> = pm.ast.body.iter().collect();
            while let Some(stmt) = pending.pop() {
                match &stmt.kind {
                    StmtKind::FunctionDef(fd) => {
                        exports.insert(fd.name.clone());
                        let sig = self.build_func_sig(&pm.file, fd, &BTreeSet::new());
                        funcs.insert(fd.name.clone(), sig);
                    }
                    StmtKind::ClassDef(cd) => {
                        exports.insert(cd.name.clone());
                        let meta = self.collect_class_meta(&pm.module_id, &pm.file, cd);
                        self.classes.insert(cd.name.clone(), meta.clone());
                        self.classes
                            .insert(format!("{}.{}", pm.module_id, cd.name), meta);
                    }
                    StmtKind::Assign { targets, .. } => {
                        for t in targets {
                            collect_target_names(t, &mut exports);
                        }
                    }
                    StmtKind::AnnAssign { target, .. } => {
                        collect_target_names(target, &mut exports);
                    }
                    StmtKind::TypeAlias { name, .. } => {
                        exports.insert(name.clone());
                    }
                    StmtKind::Import(aliases) => {
                        for a in aliases {
                            let bound = a.asname.clone().unwrap_or_else(|| {
                                a.name.split('.').next().unwrap_or(&a.name).to_owned()
                            });
                            exports.insert(bound);
                        }
                    }
                    StmtKind::ImportFrom { names, .. } => {
                        for a in names {
                            if a.name != "*" {
                                exports.insert(a.asname.clone().unwrap_or_else(|| a.name.clone()));
                            }
                        }
                    }
                    StmtKind::If { body, orelse, .. } => {
                        pending.extend(body.iter());
                        pending.extend(orelse.iter());
                    }
                    StmtKind::For { body, orelse, .. } | StmtKind::While { body, orelse, .. } => {
                        pending.extend(body.iter());
                        pending.extend(orelse.iter());
                    }
                    StmtKind::With { body, .. } => {
                        pending.extend(body.iter());
                    }
                    StmtKind::Try {
                        body,
                        handlers,
                        orelse,
                        finalbody,
                    } => {
                        pending.extend(body.iter());
                        for h in handlers {
                            pending.extend(h.body.iter());
                        }
                        pending.extend(orelse.iter());
                        pending.extend(finalbody.iter());
                    }
                    _ => {}
                }
            }
            self.mod_funcs.insert(mid.clone(), funcs);
            self.mod_exports.insert(mid, exports);
        }
    }
}

/// FIX-08: importing an ancestor package (or self) never closes a cycle; CPython keeps those modules in `sys.modules`.
fn is_ancestor_import(from_mod: &str, target: &str) -> bool {
    from_mod == target
        || (from_mod.len() > target.len()
            && from_mod.starts_with(target)
            && from_mod.as_bytes()[target.len()] == b'.')
}
