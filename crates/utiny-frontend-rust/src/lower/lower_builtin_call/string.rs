use super::super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_builtin_str(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
            B::StrNew => {
                self.const_string("");
            }
            B::StrFrom => {
                self.lower_expr(&args[0]);
            }
            B::StrLen => {
                self.lower_expr(receiver.expect("str len receiver"));
                self.emit(Inst::StringLen);
                self.emit_cast(
                    &Ty::Int(crate::types::IntKind::I64),
                    &Ty::Int(crate::types::IntKind::Usize),
                );
            }
            B::StrIsEmpty => {
                self.lower_expr(receiver.expect("str is_empty receiver"));
                self.emit(Inst::StringLen);
                self.const_i64(0);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.i64_id(),
                    op: CompareOpV2::Eq,
                    source: span.clone(),
                });
            }
            B::StrPush => {
                let recv = receiver.expect("push receiver");
                let recv_ty = self.expr_ty(recv);
                let str_ptr = self.cx.table.intern(TypeKind::Pointer {
                    target: self.cx.table.string_id(),
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                self.place_ptr_of_receiver(recv);
                let slot = self.new_raw_slot(str_ptr);
                self.emit(Inst::StoreLocal(slot));
                self.emit(Inst::LoadLocal(slot));
                self.emit(Inst::LoadPtrAt {
                    ptr_ty: str_ptr,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                });
                self.lower_expr(&args[0]);
                self.emit(Inst::CastAt {
                    from: self.cx.table.i32_id(),
                    to: self.cx.table.string_id(),
                    mode: CastMode::RuneToString,
                    source: span.clone(),
                });
                self.emit(Inst::StringConcatAt {
                    source: span.clone(),
                });
                let tmp = self.new_raw_slot(self.cx.table.string_id());
                self.emit(Inst::StoreLocal(tmp));
                self.emit(Inst::LoadLocal(slot));
                self.emit(Inst::LoadLocal(tmp));
                self.emit(Inst::StorePtrAt {
                    ptr_ty: str_ptr,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                });
                let _ = recv_ty;
            }
            B::StrPushStr => {
                let recv = receiver.expect("push_str receiver");
                let str_ptr = self.cx.table.intern(TypeKind::Pointer {
                    target: self.cx.table.string_id(),
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                self.place_ptr_of_receiver(recv);
                let slot = self.new_raw_slot(str_ptr);
                self.emit(Inst::StoreLocal(slot));
                self.emit(Inst::LoadLocal(slot));
                self.emit(Inst::LoadPtrAt {
                    ptr_ty: str_ptr,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                });
                self.lower_expr(&args[0]);
                self.apply_coercion(&args[0].span);
                self.emit(Inst::StringConcatAt {
                    source: span.clone(),
                });
                let tmp = self.new_raw_slot(self.cx.table.string_id());
                self.emit(Inst::StoreLocal(tmp));
                self.emit(Inst::LoadLocal(slot));
                self.emit(Inst::LoadLocal(tmp));
                self.emit(Inst::StorePtrAt {
                    ptr_ty: str_ptr,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                });
            }
            B::StrBytes => {
                self.lower_expr(receiver.expect("bytes receiver"));
                self.make_str_bytes_iterator(span);
            }
            B::StrChars => {
                self.lower_expr(receiver.expect("chars receiver"));
                self.make_str_chars_iterator(span);
            }
            B::StrSplit => {
                self.lower_expr(receiver.expect("split receiver"));
                self.lower_expr(&args[0]);
                self.make_str_split_iterator(span);
            }
            B::StrParse => {
                self.lower_expr(receiver.expect("parse receiver"));
                self.lower_str_parse(ty, span);
            }
            B::StrCharAt => {
                self.lower_expr(receiver.expect("char_at receiver"));
                self.lower_expr(&args[0]);
                self.emit(Inst::StringIndexAt {
                    source: span.clone(),
                });
            }
            B::StrAsStr => {
                self.lower_expr(receiver.expect("as_slice receiver"));
            }
            B::StrAsBytes => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("string builtins stay in the string family"),
        }
    }
}
