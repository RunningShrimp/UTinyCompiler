use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Mutation marking helpers (for W-RUST-UNUSED-MUT)
    // ------------------------------------------------------------------

    /// Marks the root local of a place expression as mutated.
    pub fn mark_place_mutated(&mut self, place: &Expr) {
        let mut cur = place;
        loop {
            match &cur.kind {
                ExprKind::Path { segments } if segments.len() == 1 => {
                    if let Some(id) = self.lookup_local(&segments[0].name) {
                        self.mark_mutated(id);
                    }
                    return;
                }
                ExprKind::Field { receiver, .. }
                | ExprKind::TupleIndex { receiver, .. }
                | ExprKind::Index { receiver, .. } => {
                    cur = receiver;
                }
                ExprKind::Unary {
                    op: super::super::ast::UnaryOp::Deref,
                    expr,
                } => {
                    cur = expr;
                }
                _ => return,
            }
        }
    }
}

impl<'a> FnChecker<'a> {
    pub(super) fn limits(&self) -> DiagnosticLimits {
        DiagnosticLimits::default()
    }

    pub(super) fn bag_mut(&mut self) -> &mut DiagnosticBag {
        self.bag
    }
}

// ============================================================================
// Whole-crate driver
// ============================================================================

impl<'a> Sema<'a> {
    /// Checks all function bodies, const-folds constants, and emits warnings.
    pub fn check_all_bodies(&mut self) {
        let fn_ids: Vec<FnId> = self
            .prog
            .fns
            .iter()
            .filter(|f| f.body.is_some())
            .map(|f| f.id)
            .collect();
        let mut all_locals: Vec<(FnId, Vec<(String, LocalInfo)>)> = Vec::new();
        for fid in fn_ids {
            let mut out = BodyOut::default();
            {
                let self_ty = self.prog.fns[fid].owner_self_ty.clone();
                let mut subst = BTreeMap::new();
                if let Some(st) = &self_ty {
                    subst.insert("Self".to_owned(), st.clone());
                }
                let mut ck =
                    FnChecker::new(&self.prog, &mut out, self.bag, fid, subst, self_ty, false);
                ck.check_body();
                all_locals.push((fid, ck.locals));
            }
            self.prog.expr_types.append(&mut out.expr_types);
            self.prog.calls.append(&mut out.calls);
            self.prog.bind_types.append(&mut out.bind_types);
            self.prog.coercions.append(&mut out.coercions);
            for key in out.used_imports {
                self.use_used.insert(key, true);
            }
        }
        // Const folding.
        for cid in 0..self.prog.consts.len() {
            let (expr, module) = {
                let cd = &self.prog.consts[cid];
                (cd.expr.clone(), cd.module.clone())
            };
            if let Some(e) = expr {
                let v = const_eval_int_prog(&self.prog, &e, &module);
                self.prog.consts[cid].int_val = v;
            }
        }
        // Unused variable / mut warnings.
        for (fid, locals) in &all_locals {
            let _ = fid;
            for (name, info) in locals {
                if !info.ever_read && !name.starts_with('_') && name != "self" {
                    self.bag.push_boxed(warn_span(
                        "W-RUST-UNUSED-VAR",
                        format!("unused variable: `{name}`"),
                        &info.decl_span,
                        "prefix the name with `_` if the binding is intentional",
                    ));
                }
                let declared_mut = info.mutable || info.mut_span.is_some();
                if declared_mut && !info.ever_mutated && !name.starts_with('_') && name != "self" {
                    let span = info
                        .mut_span
                        .clone()
                        .unwrap_or_else(|| info.decl_span.clone());
                    self.bag.push_boxed(warn_span(
                        "W-RUST-UNUSED-MUT",
                        format!("variable does not need to be mutable: `{name}`"),
                        &span,
                        "remove the `mut` keyword",
                    ));
                }
            }
        }
        self.emit_dead_code_warnings();
        self.emit_unused_import_warnings();
    }

    /// Whether the diagnostic bag contains errors (forwarded for pipeline gates).
    pub fn has_errors(&self) -> bool {
        self.bag.has_errors()
    }

    /// Pushes a diagnostic through the owned bag.
    pub fn push_diag(&mut self, d: Box<Diagnostic>) {
        self.bag.push_boxed(d);
    }

    /// Debug helper: formatted diagnostics of the owned bag.
    pub fn prog_diag_strings(&self) -> Vec<String> {
        self.bag
            .items()
            .iter()
            .map(|d| {
                format!(
                    "{} {} {:?}",
                    d.code,
                    d.message,
                    d.primary.as_ref().map(|p| (p.start, p.end))
                )
            })
            .collect()
    }

    /// Runs the ownership/borrow/lifetime checker over all function bodies.
    pub fn borrowck_all(&mut self) {
        let fn_ids: Vec<FnId> = self
            .prog
            .fns
            .iter()
            .filter(|f| f.body.is_some())
            .map(|f| f.id)
            .collect();
        for fid in fn_ids {
            let mut ck = super::super::borrowck::BorrowCk::new(&self.prog, self.bag, fid);
            ck.analyze();
        }
    }

    /// W-RUST-DEAD-CODE: private fns unreachable from `main` / public roots.
    fn emit_dead_code_warnings(&mut self) {
        let mut reachable: BTreeSet<FnId> = BTreeSet::new();
        let mut work: Vec<FnId> = Vec::new();
        if let Some(m) = self.prog.main_fn {
            work.push(m);
        }
        // Public items and impl methods are roots (library surface).
        for f in &self.prog.fns {
            if matches!(f.vis, Visibility::Pub | Visibility::PubCrate) || f.owner_impl.is_some() {
                work.push(f.id);
            }
        }
        while let Some(fid) = work.pop() {
            if !reachable.insert(fid) {
                continue;
            }
            let fdef = &self.prog.fns[fid];
            // Collect calls recorded anywhere inside this fn's spans.
            let file = fdef.span.file.clone();
            for ((f, _, _), callee) in &self.prog.calls {
                if *f != file {
                    continue;
                }
                if let Callee::Fn { id, .. } = callee {
                    work.push(*id);
                }
            }
        }
        for f in &self.prog.fns {
            if f.body.is_none() || f.owner_impl.is_some() || f.owner_trait_id.is_some() {
                continue;
            }
            if matches!(f.vis, Visibility::Pub | Visibility::PubCrate) {
                continue;
            }
            if f.name == "main" || f.name.starts_with('_') {
                continue;
            }
            // Prelude fns are compiler internals.
            if f.module.first().is_some_and(|m| m == PRELUDE_MOD[0]) {
                continue;
            }
            if !reachable.contains(&f.id) {
                self.bag.push_boxed(warn_span(
                    "W-RUST-DEAD-CODE",
                    format!("function `{}` is never used", f.name),
                    &f.span,
                    "remove the function, mark it `pub`, or prefix the name with `_`",
                ));
            }
        }
    }

    /// W-RUST-UNUSED-IMPORT for unused private `use` bindings.
    fn emit_unused_import_warnings(&mut self) {
        let mut to_emit: Vec<(SourceSpan, String)> = Vec::new();
        for (mpath, scope) in &self.prog.modules {
            for u in &scope.uses {
                if u.is_glob || u.is_pub {
                    continue;
                }
                let used = self
                    .use_used
                    .get(&(mpath.clone(), u.local_name.clone()))
                    .copied()
                    .unwrap_or(false);
                if !used && !u.local_name.starts_with('_') {
                    to_emit.push((u.span.clone(), u.local_name.clone()));
                }
            }
        }
        for (span, name) in to_emit {
            self.bag.push_boxed(warn_span(
                "W-RUST-UNUSED-IMPORT",
                format!("unused import: `{name}`"),
                &span,
                "remove the unused `use` declaration",
            ));
        }
    }
}

/// Whether `cur` may be refined to `refined` (inference variables filled structurally).
pub(super) fn refinement_compatible(cur: &Ty, refined: &Ty) -> bool {
    match (cur, refined) {
        (Ty::Infer, _) | (Ty::IntVar, _) | (Ty::FloatVar, _) => true,
        (Ty::Vec(a), Ty::Vec(b))
        | (Ty::Box(a), Ty::Box(b))
        | (Ty::Rc(a), Ty::Rc(b))
        | (Ty::RefCell(a), Ty::RefCell(b))
        | (Ty::Option(a), Ty::Option(b))
        | (Ty::Slice(a), Ty::Slice(b)) => refinement_compatible(a, b),
        (Ty::Result(a1, a2), Ty::Result(b1, b2))
        | (Ty::BTreeMap(a1, a2), Ty::BTreeMap(b1, b2))
        | (Ty::HashMap(a1, a2), Ty::HashMap(b1, b2)) => {
            refinement_compatible(a1, b1) && refinement_compatible(a2, b2)
        }
        (Ty::Ref { inner: a, .. }, Ty::Ref { inner: b, .. }) => refinement_compatible(a, b),
        (Ty::Tuple(a), Ty::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| refinement_compatible(x, y))
        }
        (a, b) => a.strip_lifetimes() == b.strip_lifetimes(),
    }
}
