use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// ISO C11 6.7.2.1p18: a flexible array member lvalue decays to
    /// `elem_ty *` at `(uint8_t *)ptr + flex_off`; qualifiers of the
    /// aggregate (e.g. `const struct F`) qualify the element pointer.
    pub(super) fn lower_flex_member_pointer(
        &mut self,
        ptr_ty: &C11Type,
        elem_ty: C11Type,
        flex_off: u64,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let C11Type::Pointer { quals, .. } = ptr_ty else {
            unreachable!("flex member base must be a pointer");
        };
        let src_ir = self.env.intern_ir(ptr_ty);
        let byte_ptr_ty = C11Type::Pointer {
            target: Box::new(C11Type::UChar),
            quals: *quals,
        };
        let byte_ptr_ir = self.env.intern_ir(&byte_ptr_ty);
        let out_ptr_ty = C11Type::Pointer {
            target: Box::new(elem_ty),
            quals: *quals,
        };
        let out_ptr_ir = self.env.intern_ir(&out_ptr_ty);
        let source = self.span(span);
        self.emit(InstructionV2::CastAt {
            from: src_ir,
            to: byte_ptr_ir,
            mode: CastMode::PtrToPtr,
            source: source.clone(),
        });
        if flex_off > 0 {
            let i64_id = self.env.table.i64_id();
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: flex_off,
            });
            self.emit(InstructionV2::PtrAddAt {
                ptr_ty: byte_ptr_ir,
                source: source.clone(),
            });
        }
        self.emit(InstructionV2::CastAt {
            from: byte_ptr_ir,
            to: out_ptr_ir,
            mode: CastMode::PtrToPtr,
            source,
        });
        Ok(out_ptr_ty)
    }
}
