use super::super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_builtin_value_ops(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        _span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
            B::MemDrop => {
                // `drop(x)`: run the value's drop glue immediately and clear its flag.
                if let Some(arg) = args.first() {
                    let aty = self.expr_ty(arg);
                    self.mark_moved(arg);
                    if self.prog.needs_drop(&aty) {
                        if is_place_expr(arg) {
                            self.lower_place_ptr(arg);
                            let glue = self.drop_glue_for(&aty);
                            self.emit(Inst::CallDirect { function: glue });
                        } else {
                            self.lower_expr(arg);
                            self.emit(Inst::Drop);
                        }
                    } else {
                        self.lower_expr(arg);
                        self.emit(Inst::Drop);
                    }
                }
            }
            B::CloneMethod => {
                let recv = receiver.expect("clone receiver");
                let rt = self.expr_ty(recv);
                if matches!(rt, Ty::Rc(_)) {
                    self.lower_expr(recv);
                    let rc_id2 = self.ty_id(&rt);
                    self.emit(Inst::RcClone { rc_ty: rc_id2 });
                } else {
                    self.lower_expr(recv);
                }
            }
            B::DefaultCtor => {
                self.emit_zero_value(ty);
            }
            B::ToStringMethod => {
                self.lower_expr(receiver.expect("to_string receiver"));
            }
            B::CloneVal => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("value_ops builtins stay in the value_ops family"),
        }
    }
}
