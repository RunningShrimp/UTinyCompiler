use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn check_assignable(
        &mut self,
        expr: &Expr,
        expected: &GoType,
        decl_span: Option<&Range<usize>>,
        code: &str,
    ) -> Go1Result<()> {
        if expected.is_poisoned() || expr.is_poisoned() {
            if expr.is_poisoned() {
                let (root_fp, recorded) = expr.poison_info();
                if !recorded {
                    self.record_suppressed(root_fp.as_deref());
                }
            }
            return Ok(());
        }
        let (constraint_id, explain_id) = match code {
            "E-TYPE-ARGUMENT" => ("type.argument.exact", "type.argument.exact"),
            "E-TYPE-RETURN" => ("type.return.exact", "type.return.exact"),
            _ => ("type.assign.exact", "type.assign.exact"),
        };
        if let Some(ref actual) = expr.ty {
            if actual == expected {
                return Ok(());
            }
            // Go Spec §Assignability: identical underlying types when at least one is an unnamed composite/function type
            let is_unnamed_type = |t: &GoType| {
                matches!(
                    t,
                    GoType::Func { .. }
                        | GoType::Slice(_)
                        | GoType::Array(..)
                        | GoType::Map(..)
                        | GoType::Chan(..)
                        | GoType::Pointer(_)
                )
            };
            if (matches!(expected, GoType::Named(_))
                && is_unnamed_type(actual)
                && self.env.underlying(expected) == actual)
                || (matches!(actual, GoType::Named(_))
                    && is_unnamed_type(expected)
                    && self.env.underlying(actual) == expected)
            {
                return Ok(());
            }
            // Bidirectional channel is assignable to directional channel with same element type
            if let (GoType::Chan(e1, ChanDir::Both), GoType::Chan(e2, _)) =
                (self.env.underlying(actual), self.env.underlying(expected))
            {
                if e1 == e2 {
                    return Ok(());
                }
            }
            // Interface assignability: concrete -> interface or interface -> super-interface
            if let GoType::Interface(dst_iid) = *self.env.underlying(expected) {
                if let GoType::Interface(src_iid) = *self.env.underlying(actual) {
                    let dst_methods = &self.env.interfaces[dst_iid].methods;
                    let src_methods = &self.env.interfaces[src_iid].methods;
                    for dm in dst_methods {
                        if !src_methods.iter().any(|sm| sm == dm) {
                            return Err(go1_error(
                                self.cursor.file,
                                expr.span.clone(),
                                "E-TYPE-INTERFACE-IMPL",
                                "type_check",
                                format!(
                                    "interface {} does not implement {} (missing method {})",
                                    self.env.display_name(actual),
                                    self.env.display_name(expected),
                                    dm.name
                                ),
                            ));
                        }
                    }
                    return Ok(());
                }
                let _ = self.env.check_interface_impl(
                    dst_iid,
                    actual,
                    self.cursor.file,
                    expr.span.clone(),
                )?;
                return Ok(());
            }
            let mut err = type_mismatch(
                self.cursor.file,
                expr.span.clone(),
                code,
                expected,
                actual,
                self.env,
                constraint_id,
                explain_id,
            );
            if let Some(ds) = decl_span {
                err.related.push(
                    RelatedSpan::new(self.cursor.file, ds.start, ds.end, "target declared here")
                        .with_kind("declaration"),
                );
            }
            return Err(err);
        }
        if let ExprKind::Const(ref val) = expr.kind {
            if matches!(val, ConstValue::Nil)
                && matches!(
                    self.env.underlying(expected),
                    GoType::Pointer(_)
                        | GoType::Slice(_)
                        | GoType::Map(_, _)
                        | GoType::Func { .. }
                        | GoType::Interface(_)
                        | GoType::Chan(_, _)
                )
            {
                return Ok(());
            }
            // Untyped constant assigned to empty interface `any` boxes its default concrete type
            if let GoType::Interface(dst_iid) = *self.env.underlying(expected) {
                if self.env.interfaces[dst_iid].methods.is_empty() {
                    let def_ty = val.default_go_type();
                    return validate_const_representable(
                        self.cursor.file,
                        &expr.span,
                        val,
                        &def_ty,
                        self.env,
                        code,
                    );
                }
            }
            return validate_const_representable(
                self.cursor.file,
                &expr.span,
                val,
                expected,
                self.env,
                code,
            );
        }
        Err(go1_error(
            self.cursor.file,
            expr.span.clone(),
            code,
            "type_check",
            "cannot assign multi-value expression to single target",
        ))
    }

    // ---- IR v2 Emission ----

    pub(super) fn emit_unwrap_to_underlying(&mut self, ty: &GoType) -> GoType {
        let mut cur = ty.clone();
        while let GoType::Named(nid) = cur {
            let from_ir = self.env.named[nid].ir_id;
            let next = self.env.named[nid].underlying.clone();
            let to_ir = self.env.intern_ir(&next);
            self.emit(InstructionV2::UnwrapNamed {
                from: from_ir,
                to: to_ir,
            });
            cur = next;
        }
        cur
    }

    pub(super) fn emit_wrap_from_underlying(&mut self, target: &GoType) {
        let mut chain = Vec::new();
        let mut cur = target.clone();
        while let GoType::Named(nid) = cur {
            let to_ir = self.env.named[nid].ir_id;
            let next = self.env.named[nid].underlying.clone();
            let from_ir = self.env.intern_ir(&next);
            chain.push((from_ir, to_ir));
            cur = next;
        }
        for (from_ir, to_ir) in chain.into_iter().rev() {
            self.emit(InstructionV2::WrapNamed {
                from: from_ir,
                to: to_ir,
            });
        }
    }
}
