use super::*;

pub fn check_project(
    modules: &BTreeMap<String, ParsedModule>,
    entry_module: &str,
    stdlib_enabled: bool,
    bag: &mut DiagnosticBag,
) -> CheckOutput {
    let mut checker = ProjectChecker {
        modules,
        entry_module,
        stdlib_enabled,
        bag,
        module_edges: BTreeMap::new(),
        needed_stdlib: BTreeSet::new(),
        resolved_imports: BTreeMap::new(),
        classes: BTreeMap::new(),
        mod_funcs: BTreeMap::new(),
        mod_exports: BTreeMap::new(),
    };
    checker.seed_builtin_classes();
    checker.resolve_all_imports();
    checker.detect_import_cycles();
    let import_order = checker.topo_sort_modules();
    checker.collect_module_declarations();
    checker.solve_all_mros();
    for mid in &import_order {
        if let Some(pm) = modules.get(mid) {
            checker.check_module(pm);
        }
    }
    CheckOutput {
        import_order,
        needed_stdlib: checker.needed_stdlib,
        classes: checker.classes,
        resolved_imports: checker.resolved_imports,
    }
}

pub fn resolve_relative_module(
    current_mod: &str,
    is_pkg_init: bool,
    level: usize,
    rel_module: Option<&str>,
) -> Option<String> {
    if level == 0 {
        return rel_module.map(ToOwned::to_owned);
    }
    let pkg_parts: Vec<&str> = if is_pkg_init {
        if current_mod.is_empty() {
            Vec::new()
        } else {
            current_mod.split('.').collect()
        }
    } else {
        let mut parts: Vec<&str> = current_mod.split('.').collect();
        parts.pop();
        parts
    };
    let up = level - 1;
    if up > pkg_parts.len() {
        return None;
    }
    let mut base: Vec<&str> = pkg_parts[..pkg_parts.len() - up].to_vec();
    if let Some(rm) = rel_module {
        if !rm.is_empty() {
            base.extend(rm.split('.'));
        }
    }
    Some(base.join("."))
}

pub(super) struct ProjectChecker<'a> {
    pub(super) modules: &'a BTreeMap<String, ParsedModule>,
    pub(super) entry_module: &'a str,
    pub(super) stdlib_enabled: bool,
    pub(super) bag: &'a mut DiagnosticBag,
    pub(super) module_edges: BTreeMap<String, Vec<(String, String, Span)>>,
    pub(super) needed_stdlib: BTreeSet<String>,
    pub(super) resolved_imports: BTreeMap<String, BTreeMap<String, String>>,
    pub(super) classes: BTreeMap<String, ClassMeta>,
    pub(super) mod_funcs: BTreeMap<String, BTreeMap<String, FuncSig>>,
    pub(super) mod_exports: BTreeMap<String, BTreeSet<String>>,
}

impl<'a> ProjectChecker<'a> {
    fn seed_builtin_classes(&mut self) {
        let builtins: &[(&str, &[&str])] = &[
            ("object", &[]),
            ("type", &["object"]),
            ("int", &["object"]),
            ("bool", &["int"]),
            ("float", &["object"]),
            ("complex", &["object"]),
            ("str", &["object"]),
            ("bytes", &["object"]),
            ("list", &["object"]),
            ("tuple", &["object"]),
            ("dict", &["object"]),
            ("set", &["object"]),
            ("frozenset", &["object"]),
            ("Protocol", &["object"]),
            ("Generic", &["object"]),
            ("ABC", &["object"]),
            ("BaseException", &["object"]),
            ("Exception", &["BaseException"]),
            ("ArithmeticError", &["Exception"]),
            ("ZeroDivisionError", &["ArithmeticError"]),
            ("OverflowError", &["ArithmeticError"]),
            ("LookupError", &["Exception"]),
            ("IndexError", &["LookupError"]),
            ("KeyError", &["LookupError"]),
            ("ValueError", &["Exception"]),
            ("TypeError", &["Exception"]),
            ("AttributeError", &["Exception"]),
            ("StopIteration", &["Exception"]),
            ("RuntimeError", &["Exception"]),
            ("NotImplementedError", &["RuntimeError"]),
            ("RecursionError", &["RuntimeError"]),
            ("AssertionError", &["Exception"]),
            ("NameError", &["Exception"]),
            ("UnboundLocalError", &["NameError"]),
            ("Warning", &["Exception"]),
            ("DeprecationWarning", &["Warning"]),
            ("UserWarning", &["Warning"]),
            ("JSONDecodeError", &["ValueError"]),
            ("FrozenInstanceError", &["AttributeError"]),
        ];
        for &(name, bases) in builtins {
            let mut mro = vec![name.to_owned()];
            let mut cur = bases.first().copied();
            while let Some(b) = cur {
                mro.push(b.to_owned());
                cur = builtins
                    .iter()
                    .find(|&&(n, _)| n == b)
                    .and_then(|&(_, bs)| bs.first().copied());
            }
            self.classes.insert(
                name.to_owned(),
                ClassMeta {
                    qualname: name.to_owned(),
                    module_id: "builtins".to_owned(),
                    file: "<builtins>".to_owned(),
                    span: 0..0,
                    bases: bases.iter().map(|s| (*s).to_owned()).collect(),
                    mro,
                    fields: BTreeMap::new(),
                    methods: BTreeMap::new(),
                    is_protocol: name == "Protocol",
                },
            );
        }
    }

    fn resolve_all_imports(&mut self) {
        let mod_ids: Vec<String> = self.modules.keys().cloned().collect();
        for mid in mod_ids {
            self.module_edges.entry(mid.clone()).or_default();
            let pm = &self.modules[&mid];
            let is_entry = mid == self.entry_module;
            self.scan_stmt_imports(
                &pm.module_id,
                &pm.file,
                pm.is_pkg_init,
                is_entry,
                &pm.ast.body,
            );
        }
        // Transitive stdlib closure (e.g. if stdlib module imports another stdlib module)
        if self.needed_stdlib.contains("functools") {
            self.needed_stdlib.insert("operator".to_owned());
        }
    }

    fn scan_stmt_imports(
        &mut self,
        mod_id: &str,
        file: &str,
        is_pkg_init: bool,
        is_entry: bool,
        stmts: &[Stmt],
    ) {
        for stmt in stmts {
            match &stmt.kind {
                StmtKind::Import(aliases) => {
                    for alias in aliases {
                        self.record_import_target(mod_id, file, &alias.name, &alias.span);
                    }
                }
                StmtKind::ImportFrom {
                    level,
                    module,
                    names,
                } => {
                    let Some(target) =
                        resolve_relative_module(mod_id, is_pkg_init, *level, module.as_deref())
                    else {
                        self.push_import_not_found(
                            file,
                            stmt.span.clone(),
                            "attempted relative import beyond top-level package",
                        );
                        continue;
                    };
                    if target.is_empty() {
                        // `from . import submod`
                        for alias in names {
                            if alias.name == "*" {
                                continue;
                            }
                            self.record_import_target(mod_id, file, &alias.name, &alias.span);
                        }
                    } else if self.modules.contains_key(&target)
                        || (self.stdlib_enabled && is_virtual_py3_stdlib(&target))
                        || is_unsupported_host_py3_module(&target)
                    {
                        self.record_import_target(mod_id, file, &target, &stmt.span);
                        // Also check if `from pkg import submod` refers to a submodule
                        for alias in names {
                            let sub = format!("{target}.{}", alias.name);
                            if self.modules.contains_key(&sub) {
                                self.record_import_target(mod_id, file, &sub, &alias.span);
                            }
                        }
                    } else {
                        // Maybe `from pkg import submod` where pkg itself has no __init__.py
                        let mut any_sub = false;
                        for alias in names {
                            let sub = format!("{target}.{}", alias.name);
                            if self.modules.contains_key(&sub)
                                || (self.stdlib_enabled && is_virtual_py3_stdlib(&sub))
                            {
                                any_sub = true;
                                self.record_import_target(mod_id, file, &sub, &alias.span);
                            }
                        }
                        if !any_sub {
                            self.record_import_target(mod_id, file, &target, &stmt.span);
                        }
                    }
                }
                StmtKind::If { test, body, orelse } => {
                    if is_type_checking_guard(test) || (!is_entry && is_main_name_guard(test)) {
                        self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, orelse);
                    } else {
                        self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, body);
                        self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, orelse);
                    }
                }
                StmtKind::FunctionDef(fd) => {
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, &fd.body);
                }
                StmtKind::ClassDef(cd) => {
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, &cd.body);
                }
                StmtKind::For { body, orelse, .. } | StmtKind::While { body, orelse, .. } => {
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, body);
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, orelse);
                }
                StmtKind::With { body, .. } => {
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, body);
                }
                StmtKind::Try {
                    body,
                    handlers,
                    orelse,
                    finalbody,
                } => {
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, body);
                    for h in handlers {
                        self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, &h.body);
                    }
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, orelse);
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, finalbody);
                }
                _ => {}
            }
        }
    }
}
