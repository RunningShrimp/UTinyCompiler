use super::super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_builtin_option_result(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
            B::SomeCtor => {
                self.lower_expr(&args[0]);
                self.apply_coercion(&args[0].span);
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
            }
            B::NoneCtor => {
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 1,
                });
            }
            B::OkCtor => {
                self.lower_ctor_payload(&args[0]);
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 0,
                });
            }
            B::ErrCtor => {
                self.lower_ctor_payload(&args[0]);
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 1,
                });
            }
            B::OptionUnwrap | B::ResultUnwrap | B::OptionExpect | B::ResultExpect => {
                let is_result = matches!(b, B::ResultUnwrap | B::ResultExpect);
                if matches!(b, B::OptionExpect | B::ResultExpect) {
                    self.lower_expr(&args[0]);
                    self.emit(Inst::Drop);
                }
                let recv = receiver.expect("unwrap receiver");
                let recv_ty = self.expr_ty(recv);
                self.lower_expr(recv);
                self.lower_unwrap(&recv_ty, is_result, span);
            }
            B::OptionUnwrapOr => {
                let recv = receiver.expect("unwrap_or receiver");
                let opt_ty = self.expr_ty(recv);
                let e = self.ty_id(&opt_ty);
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                self.lower_expr(recv);
                let scrut = self.new_cell_slot(&opt_ty);
                self.alloc_cell(scrut);
                self.store_slot(scrut);
                self.load_slot(scrut);
                self.emit(Inst::TaggedEnumTag { ty: e });
                self.const_int(&Ty::Int(crate::types::IntKind::U32), 0);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.u32_id(),
                    op: CompareOpV2::Eq,
                    source: span.clone(),
                });
                let some_block = self.new_block();
                let none_block = self.new_block();
                let end_block = self.new_block();
                self.branch(some_block, none_block);
                self.set_block(some_block);
                self.load_slot(scrut);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(none_block);
                self.lower_expr(&args[0]);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
            }
            B::OptionIsSome | B::OptionIsNone | B::ResultIsOk | B::ResultIsErr => {
                let recv = receiver.expect("is_x receiver");
                let opt_ty = self.expr_ty(recv);
                let e = self.ty_id(&opt_ty);
                self.lower_expr(recv);
                self.emit(Inst::TaggedEnumTag { ty: e });
                self.const_int(&Ty::Int(crate::types::IntKind::U32), 0);
                let (op, negate) = match b {
                    B::OptionIsSome | B::ResultIsOk => (CompareOpV2::Eq, false),
                    _ => (CompareOpV2::Ne, false),
                };
                let _ = negate;
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.u32_id(),
                    op,
                    source: span.clone(),
                });
            }
            B::OptionMap
            | B::OptionAndThen
            | B::OptionUnwrapOrElse
            | B::OptionOkOr
            | B::OptionAsRef => {
                self.lower_option_combine(
                    b,
                    receiver.expect("option receiver"),
                    args.first(),
                    ty,
                    span,
                );
            }
            B::ResultMap | B::ResultMapErr | B::ResultAndThen => {
                self.lower_result_combine(
                    b,
                    receiver.expect("result receiver"),
                    args.first(),
                    ty,
                    span,
                );
            }
            B::ResultAsRef => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("option_result builtins stay in the option_result family"),
        }
    }
}
