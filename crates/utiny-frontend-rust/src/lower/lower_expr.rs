use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Expressions
    // ------------------------------------------------------------------

    /// Lowers an expression, pushing its value (nothing for unit/never types).
    pub(super) fn lower_expr(&mut self, expr: &Expr) {
        self.rec_depth += 1;
        if self.rec_depth > 50000 {
            panic!("LOWER RECURSION at {:?}", expr.span);
        }
        let ty = self.expr_ty(expr);
        match &expr.kind {
            ExprKind::Lit(lit) => self.lower_lit(lit, &ty),
            ExprKind::Path { segments } => self.lower_path_value(segments, &expr.span, &ty),
            ExprKind::Tuple(elems) => {
                if elems.is_empty() {
                    // `()` is the unit value, not a struct.
                    self.emit(Inst::ConstUnit);
                } else {
                    for e in elems {
                        self.lower_expr(e);
                        self.apply_coercion(&e.span);
                    }
                    let id = self.ty_id(&ty);
                    self.emit(Inst::MakeStruct { ty: id });
                }
            }
            ExprKind::Array(elems) => {
                for e in elems {
                    self.lower_expr(e);
                    self.apply_coercion(&e.span);
                }
                let id = self.ty_id(&ty);
                self.emit(Inst::MakeArray {
                    ty: id,
                    len: elems.len() as u64,
                });
            }
            ExprKind::ArrayRepeat { elem, len } => {
                let n =
                    super::super::sema::const_eval_int_prog_pub(self.prog, len, &self.fdef.module)
                        .unwrap_or(0);
                for _ in 0..n.max(0) {
                    self.lower_expr(elem);
                }
                let id = self.ty_id(&ty);
                self.emit(Inst::MakeArray {
                    ty: id,
                    len: n.max(0) as u64,
                });
            }
            ExprKind::StructLit { path, fields, base } => {
                self.lower_struct_lit(path, fields, base.as_deref(), &ty);
            }
            ExprKind::Block { block, .. } => {
                self.lower_block(block);
            }
            ExprKind::UnsafeBlock(_) | ExprKind::AsyncBlock(_) => {}
            ExprKind::Binary { op, lhs, rhs } => self.lower_binary(*op, lhs, rhs, expr),
            ExprKind::Unary { op, expr: inner } => self.lower_unary(*op, inner, expr),
            ExprKind::Ref { expr: inner, .. } => {
                // `&s[a..b]` / `&v[a..b]`: slicing already produces the reference value.
                if let ExprKind::Index { index, .. } = &inner.kind {
                    if matches!(index.kind, ExprKind::Range { .. }) {
                        self.lower_expr(inner);
                        return;
                    }
                }
                let inner_ty = self.expr_ty(inner);
                if matches!(inner_ty, Ty::Str) {
                    self.lower_expr(inner);
                } else {
                    self.lower_place_ptr(inner);
                }
            }
            ExprKind::Assign { op, lhs, rhs } => {
                self.lower_assign(*op, lhs, rhs);
            }
            ExprKind::Cast { expr: inner, .. } => {
                self.lower_expr(inner);
                let from = self.expr_ty(inner);
                self.emit_cast(&from, &ty);
            }
            ExprKind::Call { callee, args } => self.lower_call(callee, args, &expr.span, &ty),
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } => {
                self.lower_method_call(receiver, method, args, &expr.span, &ty);
            }
            ExprKind::Field { receiver, field } => {
                let rt = self.expr_ty(receiver);
                let (idx, fty) = self.field_index_of(&rt, field);
                if is_place_expr(receiver) {
                    self.lower_place_ptr(receiver);
                    self.adjust_ptr_for_deref(&rt);
                    let out = self.ty_id(&fty);
                    let fptr = self.cx.table.intern(TypeKind::Pointer {
                        target: out,
                        qualifiers: Default::default(),
                        allow_arithmetic: false,
                    });
                    let cell_ptr_ty = self.ptr_ty_id(&peel_ty(&rt));
                    self.emit(Inst::FieldPtr {
                        ptr_ty: cell_ptr_ty,
                        field_idx: idx,
                        out_ptr_ty: fptr,
                    });
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty: fptr,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                } else {
                    self.lower_expr(receiver);
                    let struct_ty = self.ty_id(&peel_ty(&rt));
                    self.emit(Inst::ProjectField {
                        ty: struct_ty,
                        field_idx: idx,
                    });
                }
            }
            ExprKind::TupleIndex { receiver, index } => {
                let rt = self.expr_ty(receiver);
                if is_place_expr(receiver) {
                    self.lower_place_ptr(receiver);
                    self.adjust_ptr_for_deref(&rt);
                    let elem = match peel_ty(&rt) {
                        Ty::Tuple(ts) => ts.get(*index).cloned().unwrap_or(Ty::Infer),
                        _ => Ty::Infer,
                    };
                    let elem_tid = self.ty_id(&elem);
                    let elem_ptr = self.cx.table.intern(TypeKind::Pointer {
                        target: elem_tid,
                        qualifiers: Default::default(),
                        allow_arithmetic: false,
                    });
                    let cell_ptr_ty = self.ptr_ty_id(&peel_ty(&rt));
                    self.emit(Inst::FieldPtr {
                        ptr_ty: cell_ptr_ty,
                        field_idx: *index,
                        out_ptr_ty: elem_ptr,
                    });
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty: elem_ptr,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                } else {
                    self.lower_expr(receiver);
                    let struct_ty = self.ty_id(&peel_ty(&rt));
                    self.emit(Inst::ProjectField {
                        ty: struct_ty,
                        field_idx: *index,
                    });
                }
            }
            ExprKind::Index { receiver, index } => {
                self.lower_index(receiver, index, &expr.span);
            }
            ExprKind::Range { .. } => {
                // Range values are only materialized inside `for` desugaring.
            }
            ExprKind::Try(inner) => self.lower_try(inner, &expr.span),
            ExprKind::Await(_) => {}
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.lower_if(cond, then_block, else_branch.as_deref(), &ty);
            }
            ExprKind::IfLet {
                pat,
                scrutinee,
                then_block,
                else_branch,
            } => {
                self.lower_if_let(pat, scrutinee, then_block, else_branch.as_deref(), &ty);
            }
            ExprKind::Match { scrutinee, arms } => {
                self.lower_match(scrutinee, arms, &ty);
            }
            ExprKind::Loop { body, .. } => {
                let loop_start = self.new_block();
                let loop_end = self.new_block();
                self.loop_stack.push((loop_start, loop_end));
                self.jump(loop_start);
                self.set_block(loop_start);
                self.push_scope();
                self.lower_block(body);
                self.pop_scope();
                self.jump(loop_start);
                self.loop_stack.pop();
                self.set_block(loop_end);
            }
            ExprKind::While { cond, body, .. } => {
                let cond_block = self.new_block();
                let body_block = self.new_block();
                let end_block = self.new_block();
                self.loop_stack.push((cond_block, end_block));
                self.jump(cond_block);
                self.set_block(cond_block);
                self.lower_expr(cond);
                self.branch(body_block, end_block);
                self.set_block(body_block);
                self.push_scope();
                self.lower_block(body);
                self.pop_scope();
                self.jump(cond_block);
                self.loop_stack.pop();
                self.set_block(end_block);
            }
            ExprKind::WhileLet {
                pat,
                scrutinee,
                body,
                ..
            } => {
                self.lower_while_let(pat, scrutinee, body);
            }
            ExprKind::For {
                pat, iter, body, ..
            } => {
                self.lower_for_loop(pat, iter, body);
            }
            ExprKind::Break { value, .. } => {
                if let Some(v) = value {
                    self.lower_expr(v);
                    self.emit(Inst::Drop);
                }
                let (_, break_target) = *self.loop_stack.last().unwrap_or(&(0, 0));
                self.jump(break_target);
                // Emit a valid unreachable continuation block.
                let dead = self.new_block();
                self.set_block(dead);
                self.jump(break_target);
            }
            ExprKind::Continue { .. } => {
                let (cont_target, _) = *self.loop_stack.last().unwrap_or(&(0, 0));
                self.jump(cont_target);
                let dead = self.new_block();
                self.set_block(dead);
                self.jump(cont_target);
            }
            ExprKind::Return(value) => {
                if let Some(v) = value {
                    self.lower_expr(v);
                    self.apply_coercion(&v.span);
                    if let Some(slot) = self.ret_slot {
                        self.store_slot(slot);
                    }
                }
                self.jump(self.ret_block);
                let dead = self.new_block();
                self.set_block(dead);
                self.jump(self.ret_block);
            }
            ExprKind::Closure { .. } => {
                self.lower_closure_value(expr, &ty);
            }
            ExprKind::MacroCall { name, args } => {
                self.lower_macro(name, args, expr, &ty);
            }
            ExprKind::Error => {
                self.emit_zero_value(&ty);
            }
        }
    }
}
