use super::*;

impl<'a> Sema<'a> {
    /// Builds crate/module structure from parsed ASTs.
    pub fn build_modules(&mut self, crates: &[CrateRoot], asts: BTreeMap<String, CrateFile>) {
        self.crates = crates.to_vec();
        self.asts = asts;
        // Assign files to modules.
        for krate in &self.crates {
            for file in self.asts.keys() {
                if let Some(mods) = file_module_path(krate, file) {
                    let is_root = mods.is_empty();
                    let mut path: ModPath = vec![krate.name.clone()];
                    path.extend(mods);
                    // Root files of the *other* crate kind sharing a src dir are skipped.
                    if is_root && *file != krate.root_file {
                        continue;
                    }
                    if !is_root || *file == krate.root_file {
                        self.file_mod.insert(file.clone(), path.clone());
                        self.mod_file.entry(path).or_insert_with(|| file.clone());
                    }
                }
            }
        }
        // Create module scopes for every discovered module.
        let paths: Vec<ModPath> = self.file_mod.values().cloned().collect();
        for path in paths {
            if !self.prog.modules.contains_key(&path) {
                let file = self.mod_file.get(&path).cloned().unwrap_or_default();
                self.prog.modules.insert(
                    path.clone(),
                    ModuleScope {
                        path: path.clone(),
                        file,
                        vis: Visibility::Pub,
                        span: None,
                        ..ModuleScope::default()
                    },
                );
            }
        }
        // Walk each crate root registering items recursively.
        let roots: Vec<(String, String)> = self
            .crates
            .iter()
            .map(|c| (c.name.clone(), c.root_file.clone()))
            .collect();
        for (crate_name, root_file) in roots {
            let root_path = vec![crate_name];
            self.walk_file_items(&root_file, &root_path);
        }
    }

    fn walk_file_items(&mut self, file: &str, mod_path: &ModPath) {
        let Some(ast) = self.asts.get(file).cloned() else {
            return;
        };
        let items = ast.items.clone();
        self.walk_items(&items, mod_path, file);
    }

    fn walk_items(&mut self, items: &[Item], mod_path: &ModPath, file: &str) {
        for item in items {
            if super::super::parser::is_cfg_test_disabled(&item.attrs) {
                continue;
            }
            if let Some(d) = check_item_unsupported(item) {
                self.bag.push_boxed(d);
                continue;
            }
            match &item.kind {
                ItemKind::Mod { name, items: sub } => {
                    let mut child = mod_path.clone();
                    child.push(name.clone());
                    match sub {
                        Some(inner) => {
                            self.register_module_scope(&child, file, &item.vis, &item.span);
                            self.walk_items(inner, &child, file);
                        }
                        None => {
                            // File module: resolve foo.rs / foo/mod.rs relative to this module.
                            if let Some(f) = self.find_file_module(mod_path, name) {
                                let fm = self.file_mod.get(&f).cloned();
                                if let Some(fm) = fm {
                                    if fm != child {
                                        // File assigned to a different (shallower) path; adopt it.
                                        self.file_mod.insert(f.clone(), child.clone());
                                        self.mod_file.insert(child.clone(), f.clone());
                                        if let Some(scope) = self.prog.modules.get_mut(&fm) {
                                            let scope = scope.clone();
                                            self.prog.modules.insert(child.clone(), scope);
                                        }
                                    }
                                    self.register_module_scope(&child, &f, &item.vis, &item.span);
                                    self.walk_file_items(&f.clone(), &child);
                                }
                            } else {
                                self.bag.push_boxed(err_span(
                                    "E-RUST-BIND",
                                    "type_check",
                                    format!("file not found for module `{name}`"),
                                    &item.span,
                                    "create `foo.rs` or `foo/mod.rs` next to the declaring module",
                                ));
                            }
                        }
                    }
                }
                ItemKind::Use(tree) => {
                    self.register_uses(tree, mod_path, &item.vis, &item.span);
                }
                ItemKind::Fn(f) => {
                    self.register_fn(f, mod_path, &item.vis, None, None, None, &item.attrs);
                }
                ItemKind::Struct(s) => {
                    self.register_struct(s, mod_path, &item.vis, &item.attrs);
                }
                ItemKind::Enum(e) => {
                    self.register_enum(e, mod_path, &item.vis, &item.attrs);
                }
                ItemKind::Trait(t) => {
                    self.register_trait(t, mod_path, &item.vis);
                }
                ItemKind::Impl(i) => {
                    self.register_impl(i, mod_path);
                }
                ItemKind::Const { name, ty, expr } => {
                    let id = self.prog.consts.len();
                    let mut cd = ConstDef {
                        name: name.clone(),
                        module: mod_path.clone(),
                        vis: item.vis.clone(),
                        ty: Ty::Infer,
                        expr: expr.clone(),
                        int_val: None,
                        span: item.span.clone(),
                    };
                    cd.ty = self.resolve_type_pub(ty, mod_path, &[]);
                    self.prog.consts.push(cd);
                    if let Some(scope) = self.prog.modules.get_mut(mod_path) {
                        scope.consts.insert(name.clone(), id);
                    }
                }
                ItemKind::TypeAlias { name, ty, .. } => {
                    if let Some(ty) = ty {
                        if let Some(scope) = self.prog.modules.get_mut(mod_path) {
                            scope.type_aliases.insert(
                                name.clone(),
                                (item.vis.clone(), ty.clone(), item.span.clone()),
                            );
                        }
                    }
                }
                ItemKind::ExternCrate { name, .. } => {
                    if !is_virtual_std_root(name) {
                        let mut d = err_span(
                            "E-RUST-EXTERNAL-CRATE-UNSUPPORTED",
                            "import",
                            format!(
                                "external crates.io dependency `{name}` is unsupported in offline mode"
                            ),
                            &item.span,
                            "vendor local modules inside the workspace instead of external crates",
                        );
                        d.category = "unsupported_feature".to_owned();
                        self.bag.push_boxed(d);
                    }
                }
                ItemKind::Static { .. } => {
                    self.bag.push_boxed(unsupported_diag(
                        &item.span,
                        "static",
                        "mutable/global statics are outside the deterministic single-VM boundary",
                    ));
                }
                ItemKind::Unsupported { reason } => {
                    self.bag
                        .push_boxed(unsupported_diag(&item.span, "item", reason));
                }
            }
        }
    }

    fn register_module_scope(
        &mut self,
        path: &ModPath,
        file: &str,
        vis: &Visibility,
        span: &SourceSpan,
    ) {
        let parent: ModPath = path[..path.len() - 1].to_vec();
        let name = path.last().cloned().unwrap_or_default();
        let scope = self
            .prog
            .modules
            .entry(path.clone())
            .or_insert_with(|| ModuleScope {
                path: path.clone(),
                file: file.to_owned(),
                ..ModuleScope::default()
            });
        scope.vis = vis.clone();
        scope.span = Some(span.clone());
        scope.file = file.to_owned();
        if let Some(p) = self.prog.modules.get_mut(&parent) {
            p.children.insert(name, path.clone());
        }
    }

    /// Finds the file backing `mod name;` declared in `mod_path`.
    fn find_file_module(&self, mod_path: &ModPath, name: &str) -> Option<String> {
        // Candidate: module registered for path mod_path + [name].
        let mut candidate = mod_path.clone();
        candidate.push(name.to_owned());
        if let Some(f) = self.mod_file.get(&candidate) {
            return Some(f.clone());
        }
        None
    }
}
