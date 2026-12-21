//! r18-c51: file-scope initialization of a struct with a flexible array
//! member. The fixed field value is stored through the global cell as before;
//! the tail array is built as a separate `MakeArray` value and stored at
//! `(uint8_t *)cell + flex_off` through a `Pointer<Array(elem, tail_len)>`,
//! keeping every tail byte in the IR for the backend (r18-c52).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_global_flex_initializer(
        &mut self,
        init: &InitItem,
        gv: &GlobalVarDecl,
        slot: usize,
        cell_ptr_ir: utiny_ir::v2::types::TypeId,
    ) -> C11Result<bool> {
        let C11Type::Struct(sid) = gv.ty.strip_aligned() else {
            return Ok(false);
        };
        let sid = *sid;
        let Some((_, fty, flex_off, _)) = self.env.structs[sid].flex_member.clone() else {
            return Ok(false);
        };
        let elem = flex_member_elem_type(&fty);
        let InitItem::List(items, lspan) = init else {
            return Ok(false);
        };
        let tree = self.build_init_tree(items, &gv.ty, lspan)?;
        let InitTree::Struct(slots, flex) = &tree else {
            return Ok(false);
        };
        let Some(tail) = flex else {
            return Ok(false);
        };
        let source = self.span(&gv.span);
        self.emit(InstructionV2::LoadLocal(slot));
        self.lower_struct_fixed_tree(slots, sid, lspan)?;
        self.emit(InstructionV2::StorePtrAt {
            ptr_ty: cell_ptr_ir,
            volatile: gv.quals.is_volatile,
            atomic: gv.quals.is_atomic,
            source: source.clone(),
        });
        let byte_ptr_ty = C11Type::Pointer {
            target: Box::new(C11Type::UChar),
            quals: Qualifiers::default(),
        };
        let byte_ptr_ir = self.env.intern_ir(&byte_ptr_ty);
        self.emit(InstructionV2::LoadLocal(slot));
        self.emit(InstructionV2::CastAt {
            from: cell_ptr_ir,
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
        let tail_len = self.flex_tail_len(tail, lspan)?;
        let tail_c11 = C11Type::Array(Box::new(elem.clone()), tail_len);
        let ptr_ty = C11Type::Pointer {
            target: Box::new(tail_c11),
            quals: Qualifiers::default(),
        };
        let ptr_ir = self.env.intern_ir(&ptr_ty);
        self.emit(InstructionV2::CastAt {
            from: byte_ptr_ir,
            to: ptr_ir,
            mode: CastMode::PtrToPtr,
            source: source.clone(),
        });
        let emitted = self.lower_flex_tail_value(tail, &elem, lspan)?;
        debug_assert_eq!(emitted, tail_len);
        self.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr_ir,
            volatile: gv.quals.is_volatile,
            atomic: gv.quals.is_atomic,
            source,
        });
        Ok(true)
    }
}
