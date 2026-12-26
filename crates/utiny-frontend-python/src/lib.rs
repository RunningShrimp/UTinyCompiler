//! Python 3.12+ (`py3/0.1`) frontend: indentation-aware lexer, recovery parser, gradual
//! static checker, and `DynValue`-based IR v2 lowering with a deterministic virtual standard
//! library (`SPEC-PY-001`, `ADR-017`).

pub mod ast;
pub mod checker;
pub mod explain;
pub mod lexer;
pub mod lower;
pub mod parser;
pub mod pyrt;
pub mod runtime;

use ast::{PyModule, Stmt, StmtKind};
use checker::{ParsedModule, check_project};
use parser::parse_module;
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::WorkspaceSnapshot;
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::spi::{
    CompilationMode, DiagnosticCatalog, FrontendDependencyGraph, FrontendGraphEdge,
    FrontendGraphNode, FrontendMetadata, FrontendProgram, FrontendProjectOutput, LanguageFrontend,
    ProjectCompileContext, ProjectCompiler, WorkspaceDiscoverer,
};
use utiny_stdlib::py3_stdlib::{
    PY_BUILTINS_RUNTIME, VIRTUAL_PY3_STDLIB_MODULES, is_virtual_py3_stdlib,
    virtual_py3_stdlib_source,
};

// --- collect_imports_from_stmts_fn ---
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

// --- extract_py3_dependencies_fn ---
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

// --- py3_frontend ---
/// Python 3.12+ frontend implementing the segregated frontend SPI (`WholeProjectV2`).
pub struct PythonFrontend;
pub type Py3Frontend = PythonFrontend;

impl FrontendMetadata for PythonFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: utiny_frontend_spi::profiles::LANG_PYTHON.to_owned(),
            language_family: utiny_frontend_spi::profiles::LANG_PYTHON.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".py".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV2
    }
}

impl WorkspaceDiscoverer for PythonFrontend {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        Ok(extract_py3_dependencies(ws))
    }
}

impl ProjectCompiler for PythonFrontend {
    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        compile_py3_project(ctx)
    }
}

impl DiagnosticCatalog for PythonFrontend {
    fn explain_rules(&self) -> Vec<ExplainRule> {
        explain::py3_explain_rules()
    }
}

impl LanguageFrontend for PythonFrontend {
    fn as_project_compiler(&self) -> Option<&dyn ProjectCompiler> {
        Some(self)
    }
}

// ============================================================================
// Workspace loading, stdlib closure, and compile orchestration
// ============================================================================

/// Derives the canonical dotted Python module name and `is_package` flag from a
/// workspace-relative `.py` path (mirrors `utiny-core` pyproject discovery).
pub fn file_to_py_module_name(logical_path: &str) -> (String, bool) {
    let stripped = logical_path.strip_prefix("src/").unwrap_or(logical_path);
    let without_ext = stripped.strip_suffix(".py").unwrap_or(stripped);
    if let Some(pkg) = without_ext.strip_suffix("/__init__") {
        (pkg.replace('/', "."), true)
    } else if without_ext == "__init__" {
        ("__init__".to_owned(), true)
    } else {
        (without_ext.replace('/', "."), false)
    }
}

pub(crate) fn compile_py3_project(ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
    let facts = AnalysisFacts::default();
    let mut bag = DiagnosticBag::default();
    let ws = ctx.workspace;

    // 1. Parse all workspace Python modules.
    let mut modules: BTreeMap<String, ParsedModule> = BTreeMap::new();
    for cf in &ws.snapshot.files {
        let Ok(src) = std::str::from_utf8(&cf.bytes) else {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-INPUT-UTF8",
                "project_input",
                format!("source file is not valid UTF-8: {}", cf.logical_path),
                SourceSpan {
                    file: cf.logical_path.clone(),
                    start: 0,
                    end: 0,
                },
                "save Python source files as UTF-8",
            ));
            continue;
        };
        let (py_name, is_pkg) = file_to_py_module_name(&cf.logical_path);
        let (ast, mod_bag) = parse_module(&cf.logical_path, src, ctx.limits);
        bag.merge(mod_bag);
        modules.insert(
            py_name.clone(),
            ParsedModule {
                module_id: py_name,
                file: cf.logical_path.clone(),
                is_pkg_init: is_pkg,
                ast,
            },
        );
    }

    // 2. Determine the entry module.
    let entry = choose_entry_module(ws, &modules);

    // 3. Whole-project static check (imports, cycles, C3 MRO, gradual types, warnings).
    let stdlib_enabled = ws.stdlib;
    let check_out = check_project(&modules, &entry, stdlib_enabled, &mut bag);

    // 4. Per-module Early Cutoff interfaces (source digest + public interface digest).
    let package_interfaces = compute_package_interfaces(ws, &modules);

    if bag.has_errors() || !ctx.require_entry {
        return FrontendProjectOutput {
            program: FrontendProgram::None,
            facts,
            diagnostics: bag,
            package_interfaces,
        };
    }

    // 5. Parse the synthesized builtins module (core runtime + builtins library).
    let builtins_src = format!("{}\n{}", pyrt::PY_CORE_RT, PY_BUILTINS_RUNTIME);
    let (builtins_ast, builtins_bag) = parse_module("<builtins>", &builtins_src, ctx.limits);
    bag.merge(builtins_bag);

    // 6. Compute the transitive virtual-stdlib closure and parse each stdlib module.
    let mut stdlib_modules: BTreeMap<String, (PyModule, String)> = BTreeMap::new();
    let mut queue: Vec<String> = check_out.needed_stdlib.iter().cloned().collect();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while let Some(name) = queue.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(src) = virtual_py3_stdlib_source(&name) else {
            continue;
        };
        let file = format!("<stdlib>/{name}.py");
        let (ast, mod_bag) = parse_module(&file, src, ctx.limits);
        bag.merge(mod_bag);
        for dep in collect_stdlib_imports(&ast) {
            if is_virtual_py3_stdlib(&dep) && !seen.contains(&dep) {
                queue.push(dep);
            }
        }
        // Dotted modules always pull in their parent package (package linking needs it).
        if let Some((parent, _)) = name.rsplit_once('.') {
            if is_virtual_py3_stdlib(parent) && !seen.contains(parent) {
                queue.push(parent.to_owned());
            }
        }
        stdlib_modules.insert(name, (ast, file));
    }
    if bag.has_errors() {
        return FrontendProjectOutput {
            program: FrontendProgram::None,
            facts,
            diagnostics: bag,
            package_interfaces,
        };
    }

    // 7. Topologically order stdlib modules by their internal imports.
    let stdlib_order = topo_stdlib(&stdlib_modules);

    // 8. Order user modules: checker topo order, entry module last.
    let mut user_order = check_out.import_order.clone();
    user_order.retain(|m| modules.contains_key(m));
    if let Some(pos) = user_order.iter().position(|m| m == &entry) {
        let e = user_order.remove(pos);
        user_order.push(e);
    }

    // 9. Lower the entire program to IR v2.
    let stdlib_lower: Vec<lower::LowerModule<'_>> = stdlib_order
        .iter()
        .map(|name| {
            let (ast, file) = &stdlib_modules[name];
            lower::LowerModule {
                id: name.clone(),
                file: file.clone(),
                is_pkg: false,
                ast,
            }
        })
        .collect();
    let user_lower: Vec<lower::LowerModule<'_>> = user_order
        .iter()
        .map(|name| {
            let pm = &modules[name];
            lower::LowerModule {
                id: pm.module_id.clone(),
                file: pm.file.clone(),
                is_pkg: pm.is_pkg_init,
                ast: &pm.ast,
            }
        })
        .collect();
    let program = lower::lower_program(
        &builtins_ast,
        &stdlib_lower,
        &user_lower,
        &entry,
        ctx.target,
        ctx.snapshot_id,
    );
    FrontendProjectOutput {
        program: FrontendProgram::V2(program),
        facts,
        diagnostics: bag,
        package_interfaces,
    }
}

pub(crate) fn choose_entry_module(
    ws: &WorkspaceSnapshot,
    modules: &BTreeMap<String, ParsedModule>,
) -> String {
    if let Some(e) = &ws.entry_module {
        let (name, _) = file_to_py_module_name(e);
        let candidate = if modules.contains_key(&name) {
            name
        } else {
            e.clone()
        };
        if modules.contains_key(&candidate) {
            return candidate;
        }
    }
    if modules.contains_key("main") {
        return "main".to_owned();
    }
    if modules.contains_key("__init__") {
        return "__init__".to_owned();
    }
    modules
        .keys()
        .next()
        .cloned()
        .unwrap_or_else(|| "main".to_owned())
}

/// Collects direct stdlib module imports from a stdlib module AST (top-level only).
pub(crate) fn collect_stdlib_imports(ast: &PyModule) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    collect_imports_from_stmts(&ast.body, &mut |_, module, names| {
        if let Some(m) = module {
            out.insert(m.clone());
        }
        for n in names {
            out.insert(n);
        }
    });
    out
}
