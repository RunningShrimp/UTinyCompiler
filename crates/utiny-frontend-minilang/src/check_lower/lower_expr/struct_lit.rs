use super::*;
use crate::ast::StructLitField;

impl<'a, 'b> FnLowerer<'a, 'b> {
    /// Lowers a struct literal: resolves the nominal type, validates the field
    /// set (duplicate, unknown, missing), then evaluates the initializers in
    /// declaration order, staging out-of-order values through temporaries.
    pub(super) fn lower_struct_lit(
        &mut self,
        module: &Option<String>,
        name: &str,
        name_span: &Range<usize>,
        fields: &[StructLitField],
    ) -> ExprResult {
        let tref = TypeRef {
            module: module.clone(),
            name: name.to_owned(),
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
}
