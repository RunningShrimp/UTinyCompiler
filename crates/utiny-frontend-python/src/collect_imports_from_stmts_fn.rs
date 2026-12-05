use super::*;

pub(crate) fn collect_imports_from_stmts(
    stmts: &[Stmt],
    out: &mut dyn FnMut(usize, Option<String>, Vec<String>),
) {
    for s in stmts {
        match &s.kind {
            StmtKind::Import(aliases) => {
                for a in aliases {
                    out(0, Some(a.name.clone()), Vec::new());
                }
            }
            StmtKind::ImportFrom {
                level,
                module,
                names,
            } => {
                out(
                    *level,
                    module.clone(),
                    names.iter().map(|a| a.name.clone()).collect(),
                );
            }
            StmtKind::If { test, body, orelse } => {
                if !checker::is_type_checking_guard(test) {
                    collect_imports_from_stmts(body, out);
                    collect_imports_from_stmts(orelse, out);
                }
            }
            StmtKind::While { body, orelse, .. } | StmtKind::For { body, orelse, .. } => {
                collect_imports_from_stmts(body, out);
                collect_imports_from_stmts(orelse, out);
            }
            StmtKind::With { body, .. } => collect_imports_from_stmts(body, out),
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                collect_imports_from_stmts(body, out);
                for h in handlers {
                    collect_imports_from_stmts(&h.body, out);
                }
                collect_imports_from_stmts(orelse, out);
                collect_imports_from_stmts(finalbody, out);
            }
            StmtKind::FunctionDef(fd) => collect_imports_from_stmts(&fd.body, out),
            StmtKind::ClassDef(cd) => collect_imports_from_stmts(&cd.body, out),
            _ => {}
        }
    }
}

/// Deterministic topological order of needed stdlib modules by internal imports.
pub(crate) fn topo_stdlib(stdlib_modules: &BTreeMap<String, (PyModule, String)>) -> Vec<String> {
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, (ast, _)) in stdlib_modules {
        let mut deps = BTreeSet::new();
        collect_imports_from_stmts(&ast.body, &mut |_, module, names| {
            for cand in module.into_iter().chain(names) {
                let root = cand.clone();
                if stdlib_modules.contains_key(&root) && root != *name {
                    deps.insert(root);
                }
                // `from collections.abc import X` style dotted base
                if let Some((base, _)) = cand.rsplit_once('.') {
                    if stdlib_modules.contains_key(base) && base != name {
                        deps.insert(base.to_owned());
                    }
                }
            }
        });
        edges.insert(name.clone(), deps);
    }
    let mut order = Vec::new();
    let mut done: BTreeSet<String> = BTreeSet::new();
    // Deterministic Kahn: repeatedly pick the lexicographically smallest ready module.
    loop {
        let mut ready: Vec<&String> = edges
            .iter()
            .filter(|(m, deps)| !done.contains(*m) && deps.iter().all(|d| done.contains(d)))
            .map(|(m, _)| m)
            .collect();
        ready.sort();
        if ready.is_empty() {
            break;
        }
        for m in ready {
            done.insert(m.clone());
            order.push(m.clone());
        }
    }
    // Any remaining (cyclic, should not happen) in canonical declaration order.
    for name in VIRTUAL_PY3_STDLIB_MODULES {
        if stdlib_modules.contains_key(*name) && !done.contains(*name) {
            order.push((*name).to_owned());
        }
    }
    order
}

// ============================================================================
// Early Cutoff package interfaces
// ============================================================================

pub(crate) fn compute_package_interfaces(
    ws: &WorkspaceSnapshot,
    modules: &BTreeMap<String, ParsedModule>,
) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    for m in &ws.modules {
        let mut src_buf = Vec::new();
        let mut iface_buf = String::new();
        for f in &m.files {
            src_buf.extend_from_slice(f.as_bytes());
            src_buf.push(0);
            if let Some(cf) = ws.snapshot.files.iter().find(|cf| cf.logical_path == *f) {
                src_buf.extend_from_slice(cf.digest.as_bytes());
            }
            src_buf.push(0);
            if let Some(pm) = modules.values().find(|pm| pm.file == *f) {
                iface_buf.push_str(&interface_digest_string(&pm.ast));
            }
        }
        out.insert(
            m.module_id.clone(),
            (digest_bytes(&src_buf), digest_bytes(iface_buf.as_bytes())),
        );
    }
    out
}

pub(crate) fn interface_digest_string(ast: &PyModule) -> String {
    let mut out = String::new();
    for s in &ast.body {
        interface_stmt(s, &mut out);
    }
    out
}

pub(crate) fn interface_stmt(s: &Stmt, out: &mut String) {
    match &s.kind {
        StmtKind::FunctionDef(fd) => {
            out.push_str(&format!("fn {}({})", fd.name, args_sig(&fd.args)));
            if let Some(r) = &fd.returns {
                out.push_str(&format!(" -> {}", type_expr_str(r)));
            }
            out.push('\n');
        }
        StmtKind::ClassDef(cd) => {
            out.push_str(&format!(
                "class {}({}):\n",
                cd.name,
                cd.bases
                    .iter()
                    .map(type_expr_str)
                    .collect::<Vec<_>>()
                    .join(",")
            ));
            for m in &cd.body {
                interface_stmt(m, out);
            }
        }
        StmtKind::AnnAssign {
            target, annotation, ..
        } => {
            if let ast::ExprKind::Name(n) = &target.kind {
                out.push_str(&format!("ann {n}: {}\n", type_expr_str(annotation)));
            }
        }
        StmtKind::Assign { targets, .. } => {
            for t in targets {
                if let ast::ExprKind::Name(n) = &t.kind {
                    out.push_str(&format!("var {n}\n"));
                }
            }
        }
        StmtKind::Import(aliases) => {
            for a in aliases {
                out.push_str(&format!("import {}\n", a.name));
            }
        }
        StmtKind::ImportFrom {
            level,
            module,
            names,
        } => {
            out.push_str(&format!(
                "from {}{} import {}\n",
                ".".repeat(*level),
                module.clone().unwrap_or_default(),
                names
                    .iter()
                    .map(|a| a.name.clone())
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
        _ => {}
    }
}

pub(crate) fn args_sig(args: &ast::Arguments) -> String {
    let mut parts = Vec::new();
    for a in args.all_positional() {
        parts.push(arg_sig(a));
    }
    if let Some(v) = &args.vararg {
        parts.push(format!("*{}", v.name));
    }
    for a in &args.kwonlyargs {
        parts.push(arg_sig(a));
    }
    if let Some(k) = &args.kwarg {
        parts.push(format!("**{}", k.name));
    }
    parts.join(",")
}

pub(crate) fn arg_sig(a: &ast::Arg) -> String {
    match &a.annotation {
        Some(ann) => format!("{}:{}", a.name, type_expr_str(ann)),
        None => a.name.clone(),
    }
}

pub(crate) fn type_expr_str(e: &ast::Expr) -> String {
    match &e.kind {
        ast::ExprKind::Name(n) => n.clone(),
        ast::ExprKind::Constant(ast::Constant::Str(s)) => format!("\"{s}\""),
        ast::ExprKind::Constant(ast::Constant::None) => "None".to_owned(),
        ast::ExprKind::Attribute { value, attr, .. } => {
            format!("{}.{}", type_expr_str(value), attr)
        }
        ast::ExprKind::Subscript { value, slice } => {
            format!("{}[{}]", type_expr_str(value), type_expr_str(slice))
        }
        ast::ExprKind::Tuple(elts) => elts.iter().map(type_expr_str).collect::<Vec<_>>().join(","),
        ast::ExprKind::BinOp { left, op, right } => {
            let sym = match op {
                ast::BinOp::BitOr => "|",
                _ => "?",
            };
            format!("{}{}{}", type_expr_str(left), sym, type_expr_str(right))
        }
        _ => "?".to_owned(),
    }
}
