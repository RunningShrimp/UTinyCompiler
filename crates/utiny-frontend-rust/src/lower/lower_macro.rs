use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Built-in macros & format machinery
    // ------------------------------------------------------------------

    pub(super) fn lower_macro(
        &mut self,
        name: &str,
        args: &[super::super::lexer::Token],
        expr: &Expr,
        ty: &Ty,
    ) {
        let file = expr.span.file.clone();
        match name {
            "println" | "print" | "eprintln" | "eprint" => {
                let parsed = self.parse_macro_exprs(&file, args);
                self.lower_format_call(name, &parsed, expr);
            }
            "format" => {
                let parsed = self.parse_macro_exprs(&file, args);
                self.build_format_string(&parsed, expr);
            }
            "panic" => {
                let parsed = self.parse_macro_exprs(&file, args);
                if parsed.is_empty() {
                    self.emit_panic_str("explicit panic", &expr.span);
                } else {
                    self.build_format_string(&parsed, expr);
                    self.wrap_any();
                    self.emit(Inst::PanicAt {
                        any_ty: self.empty_iface_ty,
                        source: expr.span.clone(),
                    });
                }
            }
            "vec" => {
                let parsed = self.parse_vec_macro(&file, args);
                match parsed {
                    super::super::parser::VecMacroArgs::Elements(elems) => {
                        let vec_slot = self.new_cell_slot(ty);
                        self.alloc_cell(vec_slot);
                        self.emit_zero_value(ty);
                        self.store_slot(vec_slot);
                        let slice_ty = self.ty_id(ty);
                        for e in &elems {
                            self.load_slot(vec_slot);
                            self.lower_expr(e);
                            self.apply_coercion(&e.span);
                            self.mark_moved(e);
                            self.emit(Inst::SliceAppendAt {
                                slice_ty,
                                source: expr.span.clone(),
                            });
                            self.store_slot(vec_slot);
                        }
                        self.load_slot(vec_slot);
                    }
                    super::super::parser::VecMacroArgs::Repeat { elem, count } => {
                        let vec_slot = self.new_cell_slot(ty);
                        self.alloc_cell(vec_slot);
                        self.emit_zero_value(ty);
                        self.store_slot(vec_slot);
                        let n = super::super::sema::const_eval_int_prog_pub(
                            self.prog,
                            &count,
                            &self.fdef.module,
                        )
                        .unwrap_or(0);
                        let slice_ty = self.ty_id(ty);
                        for _ in 0..n.max(0) {
                            self.load_slot(vec_slot);
                            self.lower_expr(&elem);
                            self.emit(Inst::SliceAppendAt {
                                slice_ty,
                                source: expr.span.clone(),
                            });
                            self.store_slot(vec_slot);
                        }
                        self.load_slot(vec_slot);
                    }
                }
            }
            "assert" => {
                let parsed = self.parse_macro_exprs(&file, args);
                if let Some(cond) = parsed.first() {
                    let ok_b = self.new_block();
                    let panic_b = self.new_block();
                    self.lower_expr(cond);
                    self.branch(ok_b, panic_b);
                    self.set_block(panic_b);
                    self.emit_panic_str("assertion failed", &expr.span);
                    self.jump(ok_b);
                    self.set_block(ok_b);
                }
            }
            "assert_eq" | "assert_ne" => {
                let parsed = self.parse_macro_exprs(&file, args);
                if parsed.len() >= 2 {
                    let lt = self.expr_ty(&parsed[0]);
                    self.lower_expr(&parsed[0]);
                    self.lower_expr(&parsed[1]);
                    let id = self.ty_id(&lt);
                    self.emit(Inst::CompareAt {
                        ty: id,
                        op: if name == "assert_eq" {
                            CompareOpV2::Eq
                        } else {
                            CompareOpV2::Ne
                        },
                        source: expr.span.clone(),
                    });
                    let ok_b = self.new_block();
                    let panic_b = self.new_block();
                    self.branch(ok_b, panic_b);
                    self.set_block(panic_b);
                    self.emit_panic_str("assertion failed: left != right", &expr.span);
                    self.jump(ok_b);
                    self.set_block(ok_b);
                }
            }
            "matches" => {
                let parsed = self.parse_matches_macro(&file, args);
                if let Some((scrut, pat, guard)) = parsed {
                    let scrut_ty = self.expr_ty(&scrut);
                    let scrut_slot = self.new_cell_slot(&scrut_ty);
                    self.alloc_cell(scrut_slot);
                    self.lower_expr(&scrut);
                    self.store_slot(scrut_slot);
                    let matched_b = self.new_block();
                    let failed_b = self.new_block();
                    let end_b = self.new_block();
                    let result = self.new_cell_slot(&Ty::Bool);
                    self.alloc_cell(result);
                    self.lower_pattern_test(&pat, scrut_slot, &scrut_ty, matched_b, failed_b);
                    self.set_block(matched_b);
                    if let Some(g) = guard {
                        self.lower_expr(&g);
                    } else {
                        self.const_bool(true);
                    }
                    self.store_slot(result);
                    self.jump(end_b);
                    self.set_block(failed_b);
                    self.const_bool(false);
                    self.store_slot(result);
                    self.jump(end_b);
                    self.set_block(end_b);
                    self.load_slot(result);
                } else {
                    self.const_bool(false);
                }
            }
            "unreachable" => {
                self.emit_panic_str("internal error: entered unreachable code", &expr.span);
            }
            "todo" => {
                self.emit_panic_str("not yet implemented", &expr.span);
            }
            "dbg" => {
                let parsed = self.parse_macro_exprs(&file, args);
                if let Some(first) = parsed.first() {
                    self.lower_expr(first);
                } else {
                    self.emit(Inst::ConstUnit);
                }
            }
            _ => {
                self.emit_zero_value(ty);
            }
        }
    }

    fn parse_macro_exprs(&mut self, file: &str, args: &[super::super::lexer::Token]) -> Vec<Expr> {
        let mut bag = DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default());
        super::super::parser::parse_macro_arg_exprs(
            file,
            args,
            utiny_core::diagnostic::DiagnosticLimits::default(),
            &mut bag,
        )
    }

    fn parse_vec_macro(
        &mut self,
        file: &str,
        args: &[super::super::lexer::Token],
    ) -> super::super::parser::VecMacroArgs {
        let mut bag = DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default());
        super::super::parser::parse_vec_macro_args(
            file,
            args,
            utiny_core::diagnostic::DiagnosticLimits::default(),
            &mut bag,
        )
    }

    #[allow(clippy::type_complexity)]
    fn parse_matches_macro(
        &mut self,
        file: &str,
        args: &[super::super::lexer::Token],
    ) -> Option<(Expr, Pattern, Option<Expr>)> {
        let mut bag = DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default());
        super::super::parser::parse_matches_macro_args(
            file,
            args,
            utiny_core::diagnostic::DiagnosticLimits::default(),
            &mut bag,
        )
    }

    /// println!/print!/eprintln!/eprint!: build the string and write it.
    fn lower_format_call(&mut self, name: &str, parsed: &[Expr], expr: &Expr) {
        self.build_format_string(parsed, expr);
        let op = if name.starts_with('e') {
            StdlibBuiltinOp::WriteStderrStr
        } else {
            StdlibBuiltinOp::WriteStdoutStr
        };
        self.emit(Inst::BuiltinAt {
            op,
            aux_ty: None,
            source: expr.span.clone(),
        });
        self.emit(Inst::Drop);
    }
}
