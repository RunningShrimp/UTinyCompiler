use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn check_unused_scope(&mut self, scope: &BTreeMap<String, Local>) -> Go1Result<()> {
        if self.cursor.file.starts_with("__stdlib/") {
            return Ok(());
        }
        for (name, loc) in scope {
            if loc.is_param
                || loc.is_named_result
                || loc.ty.is_poisoned()
                || name == "_"
                || self.captured_in_closure.contains(name)
            {
                continue;
            }
            if loc.read_count == 0 {
                let mut err = go1_error(
                    self.cursor.file,
                    loc.declaration.clone(),
                    "E-GO1-UNUSED-LOCAL",
                    "type_check",
                    format!("declared and not used: `{name}`"),
                );
                err.anchor = Some(format!("fn:{}/unused_local:{name}", self.function));
                *err.help = vec![format!(
                    "remove `{name}` or assign it to `_ = {name}` if intentionally unused"
                )];
                if self.in_recovery_mode() {
                    self.push_diag(err);
                } else {
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    pub(super) fn pop_scope_checked(&mut self) -> Go1Result<()> {
        if let Some(popped) = self.scopes.pop() {
            self.check_unused_scope(&popped)?;
        }
        Ok(())
    }

    pub(super) fn check_nil_deref(
        &mut self,
        inner: &Expr,
        deref_span: &Range<usize>,
    ) -> Go1Result<()> {
        let mut nil_decl: Option<Range<usize>> = None;
        let is_nil = match &inner.kind {
            ExprKind::Const(ConstValue::Nil) => true,
            ExprKind::Load(slot) | ExprKind::LoadCell { slot, .. } => {
                if let Some((_, loc)) = self.find_local_by_slot(*slot) {
                    if loc.definitely_nil && !loc.ty.is_poisoned() {
                        nil_decl = loc
                            .nil_assign_span
                            .clone()
                            .or(Some(loc.declaration.clone()));
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            _ => false,
        };
        if is_nil {
            let mut err = go1_error(
                self.cursor.file,
                deref_span.clone(),
                "E-CHECK-NULL-DEREF",
                "type_check",
                "dereference of nil pointer",
            );
            err.anchor = Some(format!(
                "fn:{}/nil_deref:{}",
                self.function, deref_span.start
            ));
            if let Some(sp) = nil_decl {
                err.related.push(
                    RelatedSpan::new(self.cursor.file, sp.start, sp.end, "pointer is `nil` here")
                        .with_kind("declaration"),
                );
            }
            if self.in_recovery_mode() {
                self.push_diag(err);
                return Ok(());
            }
            return Err(err);
        }
        Ok(())
    }

    pub(super) fn attach_ident_typo_help(&self, name: &str, err: &mut Diagnostic) {
        let mut local_cands: Vec<(String, Range<usize>)> = Vec::new();
        for sc in self.scopes.iter().rev() {
            for (k, loc) in sc {
                if !loc.ty.is_poisoned() && k != "_" && !local_cands.iter().any(|(n, _)| n == k) {
                    local_cands.push((k.clone(), loc.declaration.clone()));
                }
            }
        }
        if let Some(best) = find_similar_name(name, local_cands.iter().map(|(n, _)| n.as_str())) {
            *err.help = vec![format!(
                "a local variable with a similar name exists: '{best}'"
            )];
            if let Some((_, decl)) = local_cands.iter().find(|(n, _)| n == best) {
                err.related.push(
                    RelatedSpan::new(
                        self.cursor.file,
                        decl.start,
                        decl.end,
                        format!("similarly named variable `{best}` declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
            return;
        }
        let fn_cands: Vec<&str> = self
            .definitions
            .values()
            .filter(|d| d.receiver.is_none() && !d.canonical_name.starts_with("__utiny_"))
            .map(|d| d.name.text)
            .collect();
        if let Some(best) = find_similar_name(name, fn_cands.iter().copied()) {
            *err.help = vec![format!("a function with a similar name exists: '{best}'")];
            if let Some(def) = self.definitions.get(best) {
                err.related.push(
                    RelatedSpan::new(
                        def.file,
                        def.name.span.start,
                        def.name.span.end,
                        format!("similarly named function `{best}` declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
        }
    }

    pub(super) fn record_suppressed(&mut self, root_fp: Option<&str>) {
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.record_suppressed_cascade(root_fp);
        }
    }

    pub(super) fn poison_local_symbol(&mut self, name: &str, fp: &str) {
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.poison_symbol(format!("local:{name}"), fp.to_owned());
        }
    }

    pub(super) fn find_local_by_slot(&self, slot: usize) -> Option<(&str, &Local)> {
        for scope in self.scopes.iter().rev() {
            for (name, loc) in scope {
                if loc.slot == slot {
                    return Some((name.as_str(), loc));
                }
            }
        }
        None
    }

    pub(super) fn enrich_assign_diagnostic(
        &self,
        diag: &mut Diagnostic,
        expr: &Expr,
        expected: &GoType,
    ) {
        let slot_opt = match &expr.kind {
            ExprKind::Load(s) | ExprKind::LoadCell { slot: s, .. } => Some(*s),
            _ => None,
        };
        if let Some(slot) = slot_opt {
            if let Some((vname, loc)) = self.find_local_by_slot(slot) {
                diag.related.push(
                    RelatedSpan::new(
                        self.cursor.file,
                        loc.declaration.start,
                        loc.declaration.end,
                        format!("variable '{vname}' declared here"),
                    )
                    .with_kind("declaration"),
                );
                if let Some(ref actual_ty) = expr.ty {
                    let src_u = self.env.underlying(actual_ty);
                    let tgt_u = self.env.underlying(expected);
                    let convertible = ((src_u.is_integer() || src_u.is_float())
                        && (tgt_u.is_integer() || tgt_u.is_float()))
                        || (src_u.is_complex() && tgt_u.is_complex());
                    if convertible {
                        let exp_name = self.env.display_name(expected);
                        *diag.help = vec![format!("convert explicitly with {exp_name}({vname})")];
                    }
                }
            }
        }
    }

    pub(super) fn bind_poisoned_local(
        &mut self,
        name: &Token<'a>,
        root_fp: Option<String>,
    ) -> Go1Result<()> {
        let slot = self.next_slot;
        self.next_slot += 1;
        self.scopes.last_mut().expect("scope").insert(
            name.text.to_owned(),
            Local::poisoned(slot, name.span.clone(), root_fp),
        );
        Ok(())
    }

    pub(super) fn recover_to_stmt_boundary(&mut self, prev_slice: &[Token<'a>]) -> bool {
        if self.recovery_steps == 0 {
            return false;
        }
        self.recovery_steps -= 1;
        let prev_len = prev_slice.len();
        let consumed = prev_len.saturating_sub(self.cursor.tokens.len());
        let mut brace_depth = 0usize;
        for tok in &prev_slice[..consumed] {
            match tok.text {
                "{" => brace_depth += 1,
                "}" => brace_depth = brace_depth.saturating_sub(1),
                _ => {}
            }
        }
        while let Some(tok) = self.cursor.peek() {
            match tok.text {
                "{" => {
                    brace_depth += 1;
                    self.cursor.tokens.next();
                }
                "}" => {
                    if brace_depth == 0 {
                        break;
                    }
                    brace_depth -= 1;
                    self.cursor.tokens.next();
                }
                ";" if brace_depth == 0 => {
                    self.cursor.tokens.next();
                    break;
                }
                _ => {
                    self.cursor.tokens.next();
                }
            }
        }
        // STRICT MONOTONIC PROGRESS REDLINE
        if self.cursor.tokens.len() >= prev_len && self.cursor.tokens.next().is_none() {
            return false;
        }
        self.cursor.peek().is_some()
    }
}
