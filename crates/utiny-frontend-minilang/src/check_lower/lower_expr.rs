use super::*;

impl<'a, 'b> FnLowerer<'a, 'b> {
    pub(super) fn lower_expr(&mut self, expr: &Expr, expected: Option<MiniType>) -> ExprResult {
        match &expr.kind {
            ExprKind::Error => {
                self.emit_ir = false;
                ExprResult::error(None, true)
            }
            ExprKind::BoolLit(b) => {
                self.push_inst(InstructionV2::ConstBool(*b));
                ExprResult::ok(MiniType::Bool)
            }
            ExprKind::FloatLit(v) => {
                let ty = self.env.table.f64_id();
                self.push_inst(InstructionV2::ConstFloat {
                    ty,
                    bits: v.to_bits(),
                });
                ExprResult::ok(MiniType::F64)
            }
            ExprKind::IntLit(v) => self.lower_int_lit(*v, false, &expr.span, expected),
            ExprKind::Ident(name) => {
                let Some(var) = self.lookup_var(name).cloned() else {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-BIND",
                        "bind",
                        format!("undefined identifier `{name}`"),
                        self.span(&expr.span),
                        format!("declare `{name}` before referencing it"),
                    );
                    diag.anchor = Some(format!("fn:{}/ident:{name}", self.fn_name));
                    self.attach_ident_typo_help(name, &mut diag);
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                };
                if let Some(vm) = self.lookup_var_mut(name) {
                    vm.read_count += 1;
                }
                if self.env.collect_facts {
                    self.env.facts.local(self.file, &expr.span, &var.decl_span);
                }
                if var.ty == MiniType::Error {
                    return ExprResult::error(var.poison_root, false);
                }
                self.push_inst(InstructionV2::LoadLocal(var.slot));
                ExprResult::ok_ident(var.ty, var.decl_file, var.decl_span, name.clone())
            }
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg => {
                    if let ExprKind::IntLit(v) = inner.kind {
                        return self.lower_int_lit(v, true, &expr.span, expected);
                    }
                    let inner_res = self.lower_expr(inner, expected);
                    if inner_res.ty == MiniType::Error {
                        self.emit_ir = false;
                        return self.record_cascade_once(&inner_res);
                    }
                    match inner_res.ty {
                        MiniType::I32 | MiniType::I64 => {
                            let ir_ty = self.env.ir_type(inner_res.ty).unwrap();
                            self.push_inst(InstructionV2::IntOpAt {
                                ty: ir_ty,
                                op: IntOp::Neg,
                                overflow: OverflowMode::Checked,
                                source: self.span(&expr.span),
                            });
                            ExprResult::ok(inner_res.ty)
                        }
                        MiniType::F64 => {
                            let ir_ty = self.env.table.f64_id();
                            self.push_inst(InstructionV2::FloatOpAt {
                                ty: ir_ty,
                                op: FloatOp::Neg,
                                source: self.span(&expr.span),
                            });
                            ExprResult::ok(MiniType::F64)
                        }
                        other => {
                            self.op_counter += 1;
                            let act_s = self.env.type_name(other);
                            let mut diag = Diagnostic::user_source_with_span(
                                "E-MINILANG-TYPE-OP",
                                "type_check",
                                format!("unary `-` cannot be applied to `{act_s}`"),
                                self.span(&expr.span),
                                "apply `-` only to `i32`, `i64`, or `f64`",
                            );
                            diag.actual = Some(Box::new(json!(act_s)));
                            diag.anchor =
                                Some(format!("fn:{}/op:neg:{}", self.fn_name, self.op_counter));
                            let fp = self.env.push_diag(*diag);
                            self.emit_ir = false;
                            ExprResult::error(Some(fp), true)
                        }
                    }
                }
                UnaryOp::Not => {
                    let inner_res = self.lower_expr(inner, Some(MiniType::Bool));
                    if inner_res.ty == MiniType::Error {
                        self.emit_ir = false;
                        return self.record_cascade_once(&inner_res);
                    }
                    if inner_res.ty != MiniType::Bool {
                        self.op_counter += 1;
                        let act_s = self.env.type_name(inner_res.ty);
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-TYPE-OP",
                            "type_check",
                            format!("unary `!` requires `bool`, found `{act_s}`"),
                            self.span(&expr.span),
                            "apply `!` only to `bool` expressions",
                        );
                        diag.expected = Some(Box::new(json!("bool")));
                        diag.actual = Some(Box::new(json!(act_s)));
                        diag.anchor =
                            Some(format!("fn:{}/op:not:{}", self.fn_name, self.op_counter));
                        let fp = self.env.push_diag(*diag);
                        self.emit_ir = false;
                        return ExprResult::error(Some(fp), true);
                    }
                    self.push_inst(InstructionV2::Not);
                    ExprResult::ok(MiniType::Bool)
                }
            },
            ExprKind::Binary { op, lhs, rhs } => {
                self.lower_binary(*op, lhs, rhs, &expr.span, expected)
            }
            ExprKind::Cast {
                target,
                expr: inner,
            } => {
                let target_ty = match target {
                    CastTarget::I32 => MiniType::I32,
                    CastTarget::I64 => MiniType::I64,
                    CastTarget::F64 => MiniType::F64,
                };
                let inner_hint =
                    if target_ty.is_integer() && matches!(inner.kind, ExprKind::IntLit(_)) {
                        Some(target_ty)
                    } else {
                        None
                    };
                let inner_res = self.lower_expr(inner, inner_hint);
                if inner_res.ty == MiniType::Error {
                    self.emit_ir = false;
                    return self.record_cascade_once(&inner_res);
                }
                if !inner_res.ty.is_numeric() {
                    self.op_counter += 1;
                    let act_s = self.env.type_name(inner_res.ty);
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-OP",
                        "type_check",
                        format!("cannot convert `{act_s}` to `{}`", target.as_str()),
                        self.span(&expr.span),
                        "explicit numeric conversions accept `i32`, `i64`, or `f64`",
                    );
                    diag.expected = Some(Box::new(json!("numeric (i32 | i64 | f64)")));
                    diag.actual = Some(Box::new(json!(act_s)));
                    diag.anchor = Some(format!("fn:{}/cast:{}", self.fn_name, self.op_counter));
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                }
                if inner_res.ty != target_ty {
                    let from_ir = self.env.ir_type(inner_res.ty).unwrap();
                    let to_ir = self.env.ir_type(target_ty).unwrap();
                    let mode = match (inner_res.ty, target_ty) {
                        (MiniType::I32 | MiniType::I64, MiniType::I32 | MiniType::I64) => {
                            CastMode::IntToInt
                        }
                        (MiniType::I32 | MiniType::I64, MiniType::F64) => CastMode::IntToFloat,
                        (MiniType::F64, MiniType::I32 | MiniType::I64) => CastMode::FloatToIntGo,
                        _ => CastMode::FloatToFloat,
                    };
                    self.push_inst(InstructionV2::CastAt {
                        from: from_ir,
                        to: to_ir,
                        mode,
                        source: self.span(&expr.span),
                    });
                }
                ExprResult::ok(target_ty)
            }
            ExprKind::StructLit {
                module,
                name,
                name_span,
                fields,
            } => {
                let tref = TypeRef {
                    module: module.clone(),
                    name: name.clone(),
                    span: name_span.clone(),
                };
                let sty = self.env.resolve_type_ref(
                    self.file,
                    &tref,
                    &format!("fn:{}/struct_lit:{name}", self.fn_name),
                );
                let MiniType::Struct(sidx) = sty else {
                    for f in fields {
                        let _ = self.lower_expr(&f.value, None);
                    }
                    self.emit_ir = false;
                    return ExprResult::error(None, true);
                };
                let sdef_fields = self.env.structs[sidx].fields.clone();
                let sdisplay = self.env.structs[sidx].display_name.clone();
                let s_ir = self.env.structs[sidx].ir_id;

                let mut seen: BTreeMap<String, usize> = BTreeMap::new();
                let mut ordered_exact = fields.len() == sdef_fields.len();
                let mut field_eval_plan: Vec<(usize, &Expr, MiniType)> = Vec::new();
                let mut lit_error = false;

                for (pos, lit_f) in fields.iter().enumerate() {
                    if seen.contains_key(&lit_f.name) {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-TYPE-FIELD",
                            "type_check",
                            format!("duplicate field `{}` in `{sdisplay}` literal", lit_f.name),
                            self.span(&lit_f.name_span),
                            "specify each struct field only once",
                        );
                        diag.anchor = Some(format!(
                            "fn:{}/struct_lit:{name}/dup:{}",
                            self.fn_name, lit_f.name
                        ));
                        self.env.push_diag(*diag);
                        let _ = self.lower_expr(&lit_f.value, None);
                        lit_error = true;
                        continue;
                    }
                    let Some((fidx, fdef)) = sdef_fields
                        .iter()
                        .enumerate()
                        .find(|(_, d)| d.name == lit_f.name)
                    else {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-TYPE-FIELD",
                            "type_check",
                            format!("struct `{sdisplay}` has no field named `{}`", lit_f.name),
                            self.span(&lit_f.name_span),
                            format!("check the declared fields of `{sdisplay}`"),
                        );
                        diag.anchor = Some(format!(
                            "fn:{}/struct_lit:{name}/unknown:{}",
                            self.fn_name, lit_f.name
                        ));
                        self.env.push_diag(*diag);
                        let _ = self.lower_expr(&lit_f.value, None);
                        lit_error = true;
                        continue;
                    };
                    seen.insert(lit_f.name.clone(), fidx);
                    if fidx != pos {
                        ordered_exact = false;
                    }
                    field_eval_plan.push((fidx, &lit_f.value, fdef.ty));
                }

                for fdef in &sdef_fields {
                    if !seen.contains_key(&fdef.name) {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-TYPE-FIELD",
                            "type_check",
                            format!("missing field `{}` in `{sdisplay}` literal", fdef.name),
                            self.span(name_span),
                            format!("initialize `{}: ...` in the struct literal", fdef.name),
                        );
                        diag.anchor = Some(format!(
                            "fn:{}/struct_lit:{name}/missing:{}",
                            self.fn_name, fdef.name
                        ));
                        self.env.push_diag(*diag);
                        lit_error = true;
                    }
                }

                if lit_error || s_ir.is_none() {
                    for (_, fexpr, fty) in field_eval_plan {
                        let res = self.lower_expr(fexpr, (fty != MiniType::Error).then_some(fty));
                        if res.ty == MiniType::Error {
                            let _ = self.record_cascade_once(&res);
                        }
                    }
                    self.emit_ir = false;
                    return ExprResult::ok(MiniType::Struct(sidx));
                }

                if ordered_exact {
                    for (_, fexpr, fty) in field_eval_plan {
                        let res = self.lower_expr(fexpr, Some(fty));
                        if res.ty == MiniType::Error {
                            let _ = self.record_cascade_once(&res);
                            self.emit_ir = false;
                        } else if res.ty != fty {
                            self.emit_field_type_mismatch(&sdisplay, fty, &res, &fexpr.span);
                            self.emit_ir = false;
                        }
                    }
                } else {
                    let mut tmp_slots: Vec<Option<usize>> = vec![None; sdef_fields.len()];
                    for (fidx, fexpr, fty) in field_eval_plan {
                        let res = self.lower_expr(fexpr, Some(fty));
                        if res.ty == MiniType::Error {
                            let _ = self.record_cascade_once(&res);
                            self.emit_ir = false;
                        } else if res.ty != fty {
                            self.emit_field_type_mismatch(&sdisplay, fty, &res, &fexpr.span);
                            self.emit_ir = false;
                        } else if self.emit_ir {
                            if let Some(slot) = self.alloc_slot(&fexpr.span, fty) {
                                self.push_inst(InstructionV2::StoreLocal(slot));
                                tmp_slots[fidx] = Some(slot);
                            }
                        }
                    }
                    if self.emit_ir {
                        for slot in tmp_slots.into_iter().flatten() {
                            self.push_inst(InstructionV2::LoadLocal(slot));
                        }
                    }
                }

                if let Some(ir_id) = s_ir {
                    self.push_inst(InstructionV2::MakeStruct { ty: ir_id });
                }
                ExprResult::ok(MiniType::Struct(sidx))
            }
            ExprKind::FieldAccess {
                base,
                field,
                field_span,
            } => {
                let base_res = self.lower_expr(base, None);
                if base_res.ty == MiniType::Error {
                    self.emit_ir = false;
                    return self.record_cascade_once(&base_res);
                }
                let MiniType::Struct(sidx) = base_res.ty else {
                    let act_s = self.env.type_name(base_res.ty);
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-FIELD",
                        "type_check",
                        format!("cannot access field `.{field}` on non-struct type `{act_s}`"),
                        self.span(field_span),
                        "field access `.field` is only valid on struct values",
                    );
                    diag.actual = Some(Box::new(json!(act_s)));
                    diag.anchor = Some(format!("fn:{}/field:{field}:non_struct", self.fn_name));
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                };
                let Some((fidx, fty)) = self.env.structs[sidx]
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name == *field)
                    .map(|(i, f)| (i, f.ty))
                else {
                    let sdisplay = self.env.structs[sidx].display_name.clone();
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-FIELD",
                        "type_check",
                        format!("struct `{sdisplay}` has no field named `{field}`"),
                        self.span(field_span),
                        format!("check the declared fields on struct `{sdisplay}`"),
                    );
                    diag.anchor = Some(format!("fn:{}/field:{sdisplay}.{field}", self.fn_name));
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                };
                if let Some(ir_id) = self.env.structs[sidx].ir_id {
                    self.push_inst(InstructionV2::ProjectField {
                        ty: ir_id,
                        field_idx: fidx,
                    });
                }
                ExprResult::ok(fty)
            }
            ExprKind::Call {
                module,
                callee,
                callee_span,
                args,
            } => self.lower_call(module.as_deref(), callee, callee_span, args, &expr.span),
        }
    }
}
