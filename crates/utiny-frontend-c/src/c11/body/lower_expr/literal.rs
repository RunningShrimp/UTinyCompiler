use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_literal_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::IntLit(ty, bits, _) => {
                let ir_ty = self.env.intern_ir(ty);
                self.emit(InstructionV2::ConstInt {
                    ty: ir_ty,
                    bits: *bits,
                });
                Ok(ty.clone())
            }
            Expr::FloatLit(ty, bits, is_imag, _) => {
                let ir_ty = self.env.intern_ir(ty);
                if *is_imag {
                    self.emit(InstructionV2::ConstComplex {
                        ty: ir_ty,
                        re_bits: 0,
                        im_bits: *bits,
                    });
                } else {
                    self.emit(InstructionV2::ConstFloat {
                        ty: ir_ty,
                        bits: *bits,
                    });
                }
                Ok(ty.clone())
            }
            Expr::StringLit(bytes, span) => {
                let total_len = bytes.len() + 1;
                let arr_ty = C11Type::Array(Box::new(C11Type::Char), total_len as u64);
                let arr_ir = self.env.intern_ir(&arr_ty);
                let arr_ptr_ty = C11Type::Pointer {
                    target: Box::new(arr_ty),
                    quals: Qualifiers::default(),
                };
                let arr_ptr_ir = self.env.intern_ir(&arr_ptr_ty);
                // C11 6.4.5p5: a string literal has type `char[N+1]`, so
                // after the decay below it yields plain `char *` (decision
                // 28a / C11 6.5.16.1p1). Read-only enforcement stays in the
                // VM via MarkReadonly: writing through the pointer is
                // undefined behavior in C, not a type error.
                let char_ptr = C11Type::Pointer {
                    target: Box::new(C11Type::Char),
                    quals: Qualifiers::default(),
                };
                let char_ptr_ir = self.env.intern_ir(&char_ptr);
                let char_ir = self.env.intern_ir(&C11Type::Char);
                let cell_slot = self.alloc_slot(&arr_ptr_ty, span.clone())?;
                self.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: arr_ptr_ir,
                    count_on_stack: false,
                    source: self.span(span),
                });
                self.emit(InstructionV2::StoreLocal(cell_slot));
                self.emit(InstructionV2::LoadLocal(cell_slot));
                for &b in bytes.iter().chain(std::iter::once(&0u8)) {
                    self.emit(InstructionV2::ConstInt {
                        ty: char_ir,
                        bits: (b as i8) as u64,
                    });
                }
                self.emit(InstructionV2::MakeArray {
                    ty: arr_ir,
                    len: total_len as u64,
                });
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: arr_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(span),
                });
                self.emit(InstructionV2::LoadLocal(cell_slot));
                self.emit(InstructionV2::MarkReadonly { ptr_ty: arr_ptr_ir });
                self.emit(InstructionV2::LoadLocal(cell_slot));
                self.emit(InstructionV2::CastAt {
                    from: arr_ptr_ir,
                    to: char_ptr_ir,
                    mode: CastMode::PtrToPtr,
                    source: self.span(span),
                });
                Ok(char_ptr)
            }
            Expr::WideStringLit(units, span) => {
                let elem_ty = self
                    .env
                    .typedefs
                    .get("wchar_t")
                    .map(|b| b.ty.clone())
                    .unwrap_or(C11Type::UShort);
                let total_len = units.len() + 1;
                let arr_ty = C11Type::Array(Box::new(elem_ty.clone()), total_len as u64);
                let arr_ir = self.env.intern_ir(&arr_ty);
                let arr_ptr_ty = C11Type::Pointer {
                    target: Box::new(arr_ty),
                    quals: Qualifiers::default(),
                };
                let arr_ptr_ir = self.env.intern_ir(&arr_ptr_ty);
                let elem_ptr = C11Type::Pointer {
                    target: Box::new(elem_ty.clone()),
                    quals: Qualifiers::default(),
                };
                let elem_ptr_ir = self.env.intern_ir(&elem_ptr);
                let elem_ir = self.env.intern_ir(&elem_ty);
                let cell_slot = self.alloc_slot(&arr_ptr_ty, span.clone())?;
                self.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: arr_ptr_ir,
                    count_on_stack: false,
                    source: self.span(span),
                });
                self.emit(InstructionV2::StoreLocal(cell_slot));
                self.emit(InstructionV2::LoadLocal(cell_slot));
                for &u in units.iter().chain(std::iter::once(&0u16)) {
                    self.emit(InstructionV2::ConstInt {
                        ty: elem_ir,
                        bits: u64::from(u),
                    });
                }
                self.emit(InstructionV2::MakeArray {
                    ty: arr_ir,
                    len: total_len as u64,
                });
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: arr_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(span),
                });
                self.emit(InstructionV2::LoadLocal(cell_slot));
                self.emit(InstructionV2::MarkReadonly { ptr_ty: arr_ptr_ir });
                self.emit(InstructionV2::LoadLocal(cell_slot));
                self.emit(InstructionV2::CastAt {
                    from: arr_ptr_ir,
                    to: elem_ptr_ir,
                    mode: CastMode::PtrToPtr,
                    source: self.span(span),
                });
                Ok(elem_ptr)
            }
            Expr::BoolLit(b, _) => {
                self.emit(InstructionV2::ConstBool(*b));
                Ok(C11Type::Bool)
            }
            Expr::Nullptr(_) => {
                let ir = self.env.intern_ir(&C11Type::Nullptr);
                self.emit(InstructionV2::ConstNull(ir));
                Ok(C11Type::Nullptr)
            }
            Expr::Null(_) => {
                let void_ptr = C11Type::Pointer {
                    target: Box::new(C11Type::Void),
                    quals: Qualifiers::default(),
                };
                let ir = self.env.intern_ir(&void_ptr);
                self.emit(InstructionV2::ConstNull(ir));
                Ok(void_ptr)
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}
