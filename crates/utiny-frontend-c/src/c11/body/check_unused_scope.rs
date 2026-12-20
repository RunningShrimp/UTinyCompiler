use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn check_unused_scope(&mut self, scope: &BTreeMap<String, Local>) {
        if !self.in_recovery_mode() {
            return;
        }
        for (name, loc) in scope {
            if loc.is_static_or_global
                || loc.ty.is_poisoned()
                || loc.suppressed_unused
                || name.starts_with('_')
            {
                continue;
            }
            if loc.read_count == 0 {
                if loc.is_param {
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNUSED-PARAM",
                        "type_check",
                        format!("unused parameter `{name}`"),
                        self.span(&loc.declaration),
                        format!(
                            "prefix with an underscore `_{name}` or suppress with `(void){name};`"
                        ),
                    );
                    w.anchor = Some(format!("fn:{}/unused_param:{name}", self.function));
                    self.push_warning(w);
                } else if loc.write_count > 0 {
                    let span = loc
                        .last_write_span
                        .clone()
                        .unwrap_or_else(|| loc.declaration.clone());
                    let mut w = Diagnostic::warning_with_span(
                        "W-WRITE-ONLY-LOCAL",
                        "type_check",
                        format!("value assigned to `{name}` is never read"),
                        self.span(&span),
                        format!("read `{name}` or remove the unused assignment"),
                    );
                    w.anchor = Some(format!("fn:{}/write_only:{name}", self.function));
                    w.related.push(
                        RelatedSpan::new(
                            self.file,
                            loc.declaration.start,
                            loc.declaration.end,
                            format!("variable `{name}` declared here"),
                        )
                        .with_kind("declaration"),
                    );
                    self.push_warning(w);
                } else {
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNUSED-LOCAL",
                        "type_check",
                        format!("unused variable `{name}`"),
                        self.span(&loc.declaration),
                        format!(
                            "remove `{name}`, prefix with `_{name}`, or suppress with `(void){name};`"
                        ),
                    );
                    w.anchor = Some(format!("fn:{}/unused_local:{name}", self.function));
                    self.push_warning(w);
                }
            }
        }
    }

    pub(super) fn find_local_mut(&mut self, name: &str) -> Option<&mut Local> {
        self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name))
    }

    pub(super) fn clear_guard_refs(&mut self, name: &str) {
        for sc in &mut self.scopes {
            for loc in sc.values_mut() {
                if loc.init_guard.as_deref() == Some(name) {
                    loc.init_guard = None;
                }
            }
        }
    }

    pub(super) fn snapshot_inits(&self) -> Vec<BTreeMap<String, (InitState, bool)>> {
        self.scopes
            .iter()
            .map(|sc| {
                sc.iter()
                    .map(|(k, v)| (k.clone(), (v.init, v.definitely_null)))
                    .collect()
            })
            .collect()
    }

    pub(super) fn restore_inits(&mut self, snap: &[BTreeMap<String, (InitState, bool)>]) {
        for (sc, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (k, (init, dnull)) in saved {
                if let Some(loc) = sc.get_mut(k) {
                    loc.init = *init;
                    loc.definitely_null = *dnull;
                }
            }
        }
    }

    pub(super) fn merge_branch_inits(
        &mut self,
        then_snap: &[BTreeMap<String, (InitState, bool)>],
        else_snap: &[BTreeMap<String, (InitState, bool)>],
        then_term: bool,
        else_term: bool,
        branch_span: &Range<usize>,
        guards: (Option<&str>, Option<&str>),
    ) {
        for (idx, sc) in self.scopes.iter_mut().enumerate() {
            let Some(ts) = then_snap.get(idx) else {
                continue;
            };
            let Some(es) = else_snap.get(idx) else {
                continue;
            };
            for (k, loc) in sc.iter_mut() {
                let (ti, tn) = ts
                    .get(k)
                    .copied()
                    .unwrap_or((loc.init, loc.definitely_null));
                let (ei, en) = es
                    .get(k)
                    .copied()
                    .unwrap_or((loc.init, loc.definitely_null));
                loc.init = match (then_term, else_term) {
                    (true, true) => InitState::Initialized,
                    (true, false) => ei,
                    (false, true) => ti,
                    (false, false) => match (ti, ei) {
                        (InitState::Initialized, InitState::Initialized) => InitState::Initialized,
                        (InitState::Uninitialized, InitState::Uninitialized) => {
                            InitState::Uninitialized
                        }
                        _ => {
                            loc.uninit_branch_span = Some(branch_span.clone());
                            InitState::MaybeInit
                        }
                    },
                };
                loc.definitely_null = match (then_term, else_term) {
                    (true, true) => false,
                    (true, false) => en,
                    (false, true) => tn,
                    (false, false) => tn && en,
                };
                if loc.init == InitState::MaybeInit && loc.init_guard.is_none() {
                    loc.init_guard = match (ti, ei) {
                        (InitState::Initialized, x) if x != InitState::Initialized => {
                            guards.0.map(str::to_owned)
                        }
                        (x, InitState::Initialized) if x != InitState::Initialized => {
                            guards.1.map(str::to_owned)
                        }
                        _ => None,
                    };
                }
                if loc.init != InitState::MaybeInit {
                    loc.init_guard = None;
                }
            }
        }
    }

    pub(super) fn attach_ident_typo_help(&self, name: &str, err: &mut Diagnostic) {
        let mut local_cands: Vec<(String, Range<usize>)> = Vec::new();
        for sc in self.scopes.iter().rev() {
            for (k, loc) in sc {
                if !loc.ty.is_poisoned() && !local_cands.iter().any(|(n, _)| n == k) {
                    local_cands.push((k.clone(), loc.declaration.clone()));
                }
            }
        }
        if let Some(best) = find_similar_name(name, local_cands.iter().map(|(n, _)| n.as_str())) {
            *err.help = vec![format!(
                "a local variable with a similar name exists: `{best}`"
            )];
            if let Some((_, decl)) = local_cands.iter().find(|(n, _)| n == best) {
                err.related.push(
                    RelatedSpan::new(
                        self.file,
                        decl.start,
                        decl.end,
                        format!("similarly named variable `{best}` declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
            return;
        }
        if let Some(best) = find_similar_name(name, self.visible.keys().copied()) {
            *err.help = vec![format!("a function with a similar name exists: `{best}`")];
            if let Some(sp) = self.symbols.spans.get(best) {
                err.related.push(
                    RelatedSpan::new(
                        &sp.file,
                        sp.start,
                        sp.end,
                        format!("similarly named function `{best}` declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
        }
    }

    pub(super) fn check_implicit_narrowing(
        &mut self,
        expr: &Expr,
        from: &C11Type,
        to: &C11Type,
        target_decl_span: Option<&Range<usize>>,
    ) {
        if !self.in_recovery_mode() || from.is_poisoned() || to.is_poisoned() {
            return;
        }
        if matches!(expr, Expr::Cast(..)) {
            return;
        }
        if from.is_real_float() && to.is_integer() && *to != C11Type::Bool {
            let from_s = self.env.display_name(from);
            let to_s = self.env.display_name(to);
            let mut w = Diagnostic::warning_with_span(
                "W-C11-IMPLICIT-NARROWING",
                "type_check",
                format!(
                    "implicit conversion from `{from_s}` to `{to_s}` loses fractional precision"
                ),
                self.span(&expr.span()),
                format!("add an explicit cast `({to_s})` if truncation is intended"),
            );
            w.expected = Some(Box::new(to_s.into()));
            w.actual = Some(Box::new(from_s.into()));
            if let Some(sp) = target_decl_span {
                w.related.push(
                    RelatedSpan::new(self.file, sp.start, sp.end, "target type declared here")
                        .with_kind("declaration"),
                );
            }
            self.push_warning(w);
            return;
        }
        if let (Some((fw, _)), Some((tw, tsigned))) =
            (from.int_info(self.env), to.int_info(self.env))
        {
            if *to == C11Type::Bool || *from == C11Type::Bool {
                return;
            }
            if fw.bits() > tw.bits() {
                if let Some(cv) = expr.const_int_value(self.env) {
                    let (min, max) = int_width_bounds(tw.bits(), tsigned);
                    if cv >= min && cv <= max {
                        return;
                    }
                }
                let from_s = self.env.display_name(from);
                let to_s = self.env.display_name(to);
                let mut w = Diagnostic::warning_with_span(
                    "W-C11-IMPLICIT-NARROWING",
                    "type_check",
                    format!(
                        "implicit narrowing conversion from `{from_s}` to `{to_s}` may truncate value"
                    ),
                    self.span(&expr.span()),
                    format!("add an explicit cast `({to_s})` if narrowing is intended"),
                );
                w.expected = Some(Box::new(to_s.into()));
                w.actual = Some(Box::new(from_s.into()));
                if let Some(sp) = target_decl_span {
                    w.related.push(
                        RelatedSpan::new(self.file, sp.start, sp.end, "target type declared here")
                            .with_kind("declaration"),
                    );
                }
                self.push_warning(w);
            }
        }
    }
}
