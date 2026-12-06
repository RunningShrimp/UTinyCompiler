use super::*;

impl<'a, 'b> FnLowerer<'a, 'b> {
    /// Lowers a `let` declaration: resolves the annotation, checks the
    /// initializer against it, declares the local and stores the value.
    pub(super) fn lower_let_stmt(
        &mut self,
        name: &str,
        name_span: &Range<usize>,
        ty: Option<&TypeRef>,
        init: &Expr,
    ) -> bool {
        let declared_ty = ty.map(|tr| {
            self.env
                .resolve_type_ref(self.file, tr, &format!("fn:{}/let:{name}", self.fn_name))
        });
        let init_res = self.lower_expr(init, declared_ty);

        let (final_ty, poison_root) = match declared_ty {
            Some(MiniType::Error) => (MiniType::Error, init_res.poison_root.clone()),
            Some(exp_ty) => {
                if init_res.ty == MiniType::Error {
                    let suppressed = self.record_cascade_once(&init_res);
                    (MiniType::Error, suppressed.poison_root)
                } else if init_res.ty == exp_ty {
                    (exp_ty, None)
                } else {
                    let fp = self.emit_assign_mismatch(
                        exp_ty,
                        &init_res,
                        &init.span,
                        format!("fn:{}/let:{name}", self.fn_name),
                    );
                    self.env
                        .bag
                        .poison_symbol(format!("fn:{}/local:{name}", self.fn_name), fp.clone());
                    self.emit_ir = false;
                    (MiniType::Error, Some(fp))
                }
            }
            None => {
                if init_res.ty == MiniType::Error {
                    let suppressed = self.record_cascade_once(&init_res);
                    (MiniType::Error, suppressed.poison_root)
                } else {
                    (init_res.ty, None)
                }
            }
        };

        if self.env.collect_facts && final_ty != MiniType::Error {
            let ty_str = self.env.type_name(final_ty);
            self.env
                .facts
                .declare(name, self.file, name_span, EntityKind::LocalV2(ty_str));
        }

        let slot = if self.emit_ir && final_ty != MiniType::Error {
            let s = self.alloc_slot(name_span, final_ty).unwrap_or(0);
            self.push_inst(InstructionV2::StoreLocal(s));
            s
        } else {
            0
        };

        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(
                name.to_owned(),
                LocalVar {
                    slot,
                    ty: final_ty,
                    decl_file: self.file.to_owned(),
                    decl_span: name_span.clone(),
                    poison_root,
                    is_param: false,
                    read_count: 0,
                    write_count: 0,
                    last_write_span: None,
                },
            );
        }
        false
    }

    /// Lowers an assignment: resolves the target local, checks the value
    /// against the declared type and stores into the local's slot.
    pub(super) fn lower_assign_stmt(
        &mut self,
        target: &str,
        target_span: &Range<usize>,
        value: &Expr,
    ) -> bool {
        let existing = self.lookup_var(target).cloned();
        let Some(var) = existing else {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-BIND",
                "bind",
                format!("cannot assign to undeclared variable `{target}`"),
                self.span(target_span),
                format!("declare `{target}` with `let {target}: Type = ...;` before assigning"),
            );
            diag.anchor = Some(format!("fn:{}/assign:{target}:undef", self.fn_name));
            self.attach_ident_typo_help(target, &mut diag);
            self.env.push_diag(*diag);
            self.emit_ir = false;
            let _ = self.lower_expr(value, None);
            return false;
        };
        if let Some(vm) = self.lookup_var_mut(target) {
            vm.write_count += 1;
            vm.last_write_span = Some(target_span.clone());
        }
        if self.env.collect_facts {
            self.env.facts.local(self.file, target_span, &var.decl_span);
        }
        let expected = (var.ty != MiniType::Error).then_some(var.ty);
        let val_res = self.lower_expr(value, expected);
        if var.ty == MiniType::Error {
            if !val_res.cascade_recorded {
                self.env
                    .bag
                    .record_suppressed_cascade(var.poison_root.as_deref());
            }
            self.emit_ir = false;
            return false;
        }
        if val_res.ty == MiniType::Error {
            let _ = self.record_cascade_once(&val_res);
            self.emit_ir = false;
            return false;
        }
        if val_res.ty != var.ty {
            self.emit_assign_mismatch(
                var.ty,
                &val_res,
                &value.span,
                format!("fn:{}/assign:{target}", self.fn_name),
            );
            self.emit_ir = false;
            return false;
        }
        self.push_inst(InstructionV2::StoreLocal(var.slot));
        false
    }
}
