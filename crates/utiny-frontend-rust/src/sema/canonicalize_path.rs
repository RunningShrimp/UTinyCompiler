use super::*;

impl<'a> Sema<'a> {
    /// Canonicalizes leading `crate`/`self`/`super` and workspace crate names.
    pub(super) fn canonicalize_path(
        &self,
        segs: &[String],
        mod_path: &ModPath,
    ) -> Option<Vec<String>> {
        let first = segs.first()?.as_str();
        match first {
            "crate" => {
                let mut out = vec![mod_path[0].clone()];
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            "self" => {
                let mut out = mod_path.clone();
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            "super" => {
                let mut out = mod_path.clone();
                out.pop();
                if out.is_empty() {
                    out.push(mod_path[0].clone());
                }
                out.extend(segs[1..].iter().cloned());
                Some(out)
            }
            _ => {
                if self
                    .prog
                    .modules
                    .contains_key(std::slice::from_ref(&first.to_owned()))
                {
                    Some(segs.to_vec())
                } else {
                    None
                }
            }
        }
    }

    pub(super) fn lookup_absolute_type(
        &mut self,
        canonical: &[String],
        original: &[String],
        access_mod: &ModPath,
        use_span: Option<&SourceSpan>,
    ) -> TypeRes {
        // Navigate module tree.
        let mut idx = 0;
        let mut cur: Option<&ModuleScope> = None;
        while idx < canonical.len() {
            let trial: Vec<String> = canonical[..=idx].to_vec();
            if let Some(scope) = self.prog.modules.get(&trial) {
                cur = Some(scope);
                idx += 1;
            } else {
                break;
            }
        }
        let Some(scope) = cur else {
            return TypeRes::NotFound;
        };
        let rest = &canonical[idx..];
        if rest.is_empty() {
            return TypeRes::NotFound;
        }
        let name = &rest[0];
        let res = if let Some(&id) = scope.structs.get(name) {
            Some(TypeRes::Struct(id))
        } else if let Some(&id) = scope.enums.get(name) {
            Some(TypeRes::Enum(id))
        } else if let Some(&id) = scope.traits.get(name) {
            Some(TypeRes::Trait(id))
        } else {
            None
        };
        if let Some(res) = &res {
            // Visibility check.
            let (def_mod, vis, def_span) = match res {
                TypeRes::Struct(id) => {
                    let d = &self.prog.structs[*id];
                    (d.module.clone(), d.vis.clone(), d.span.clone())
                }
                TypeRes::Enum(id) => {
                    let d = &self.prog.enums[*id];
                    (d.module.clone(), d.vis.clone(), d.span.clone())
                }
                TypeRes::Trait(id) => {
                    let d = &self.prog.traits[*id];
                    (d.module.clone(), d.vis.clone(), d.span.clone())
                }
                TypeRes::Alias(m, _) => (
                    m.clone(),
                    Visibility::Pub,
                    scope.span.clone().unwrap_or_else(dummy_span),
                ),
                TypeRes::Prim(_) | TypeRes::NotFound => unreachable!(),
            };
            let is_local = def_mod == *access_mod
                || (access_mod.len() > def_mod.len() && access_mod.starts_with(&def_mod));
            if !is_local && !is_visible_from(&def_mod, &vis, access_mod) {
                let span = use_span.cloned().unwrap_or_else(dummy_span);
                let mut d = err_span(
                    "E-RUST-VISIBILITY",
                    "type_check",
                    format!(
                        "`{}` is private and not visible from this module",
                        original.join("::")
                    ),
                    &span,
                    format!("mark `{name}` as `pub` to expose it outside its module"),
                );
                d.related.push(RelatedSpan::new(
                    def_span.file,
                    def_span.start,
                    def_span.end,
                    format!("private item `{name}` defined here"),
                ));
                self.bag.push_boxed(d);
                return TypeRes::NotFound;
            }
            return res.clone();
        }
        TypeRes::NotFound
    }
}

pub(super) fn dummy_span() -> SourceSpan {
    SourceSpan {
        file: String::new(),
        start: 0,
        end: 0,
    }
}

#[allow(clippy::ptr_arg)]
pub(super) fn flatten_use_tree(
    tree: &UseTree,
    prefix: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, Option<String>, bool, SourceSpan)>,
) {
    let mut base = prefix.clone();
    base.extend(tree.prefix.iter().cloned());
    match &tree.kind {
        UseTreeKind::Simple(alias) => {
            out.push((base, alias.clone(), false, tree.span.clone()));
        }
        UseTreeKind::Glob => {
            out.push((base, None, true, tree.span.clone()));
        }
        UseTreeKind::Group(trees) => {
            for t in trees {
                flatten_use_tree(t, &mut base, out);
            }
        }
    }
}

/// Public helper: binding name of a parameter pattern.
pub fn pattern_name_of(pat: &Pattern) -> String {
    pattern_binding_name(pat)
}

/// Public helper: whether a parameter pattern is `mut`.
pub fn pattern_is_mut_of(pat: &Pattern) -> bool {
    pattern_is_mut(pat)
}

pub(super) fn pattern_binding_name(pat: &Pattern) -> String {
    match &pat.kind {
        PatternKind::Binding { name, .. } => name.clone(),
        _ => "_".to_owned(),
    }
}

pub(super) fn pattern_is_mut(pat: &Pattern) -> bool {
    match &pat.kind {
        PatternKind::Binding { mutable, .. } => *mutable,
        _ => false,
    }
}

pub fn parse_derives(attrs: &[Attr]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for a in attrs {
        if a.name == "derive" {
            for arg in &a.args {
                for name in arg.split(',') {
                    let n = name.trim();
                    if !n.is_empty() {
                        out.insert(n.to_owned());
                    }
                }
            }
        }
    }
    out
}

/// Rejects items that hit the explicit `recognized_unsupported` boundary.
pub(super) fn check_item_unsupported(item: &Item) -> Option<Box<Diagnostic>> {
    // proc-macro attributes.
    for a in &item.attrs {
        if a.name.starts_with("proc_macro") {
            return Some(unsupported_diag(
                &a.span,
                "proc-macro",
                "custom external procedural macros are outside the offline deterministic boundary",
            ));
        }
    }
    match &item.kind {
        ItemKind::Fn(f) => {
            if f.is_async {
                return Some(unsupported_diag(
                    &f.span,
                    "async",
                    "`async`/`await` requires a scheduler outside the deterministic single-VM boundary",
                ));
            }
            if f.is_unsafe {
                return Some(unsupported_diag(
                    &f.span,
                    "unsafe",
                    "`unsafe fn` permits raw-memory operations outside the Safe Rust 2024 boundary",
                ));
            }
            if f.is_extern {
                return Some(unsupported_diag(
                    &f.span,
                    "ffi",
                    "`extern \"C\"` FFI is outside the deterministic VM boundary",
                ));
            }
            for p in &f.generics.params {
                if let GenericParamKind::Type { bounds, .. } = &p.kind {
                    for b in bounds {
                        if b.is_hrtb {
                            return Some(unsupported_diag(
                                &b.span,
                                "hrtb",
                                "higher-ranked trait bounds (`for<'a>`) are unsupported",
                            ));
                        }
                    }
                }
            }
            None
        }
        _ => None,
    }
}
