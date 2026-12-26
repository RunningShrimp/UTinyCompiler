use super::*;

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
