//! r18-c51: lowering of the fixed part and the dynamic flexible-array tail
//! of a brace initializer tree. The fixed part keeps the existing MakeStruct
//! shape; the tail is lowered as a normal dynamically sized array value so
//! the globals-init function can store it at the flexible member offset.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_struct_fixed_tree<'e>(
        &mut self,
        slots: &[Option<InitTree<'e>>],
        sid: usize,
        span: &Range<usize>,
    ) -> C11Result<()> {
        let sdef = self.env.structs[sid].clone();
        if slots.iter().flatten().any(InitTree::can_branch) {
            let mut built: Vec<Option<usize>> = Vec::with_capacity(slots.len());
            for (fdef, slot) in sdef.fields.iter().zip(slots) {
                if let Some(child) = slot {
                    let s = self.alloc_slot(&fdef.ty, span.clone())?;
                    self.lower_init_tree(child, &fdef.ty, span)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    built.push(Some(s));
                } else {
                    built.push(None);
                }
            }
            for (fdef, s) in sdef.fields.iter().zip(built) {
                if let Some(slot) = s {
                    self.emit(InstructionV2::LoadLocal(slot));
                } else {
                    let fir = self.env.intern_ir(&fdef.ty);
                    self.emit(InstructionV2::ZeroInit(fir));
                }
            }
        } else {
            for (fdef, slot) in sdef.fields.iter().zip(slots) {
                if let Some(child) = slot {
                    self.lower_init_tree(child, &fdef.ty, span)?;
                } else {
                    let fir = self.env.intern_ir(&fdef.ty);
                    self.emit(InstructionV2::ZeroInit(fir));
                }
            }
        }
        self.emit(InstructionV2::MakeStruct { ty: sdef.ir_id });
        Ok(())
    }

    pub(super) fn lower_array_tree_slots<'e>(
        &mut self,
        slots: &[Option<InitTree<'e>>],
        elem_ty: &C11Type,
        len: u64,
        span: &Range<usize>,
    ) -> C11Result<()> {
        let arr_c11 = C11Type::Array(Box::new(elem_ty.clone()), len);
        let arr_ir = self.env.intern_ir(&arr_c11);
        let elem_ir = self.env.intern_ir(elem_ty);
        if slots.iter().flatten().any(InitTree::can_branch) {
            let mut built: Vec<Option<usize>> = Vec::with_capacity(slots.len());
            for slot in slots {
                if let Some(child) = slot {
                    let s = self.alloc_slot(elem_ty, span.clone())?;
                    self.lower_init_tree(child, elem_ty, span)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    built.push(Some(s));
                } else {
                    built.push(None);
                }
            }
            for s in built {
                if let Some(slot) = s {
                    self.emit(InstructionV2::LoadLocal(slot));
                } else {
                    self.emit(InstructionV2::ZeroInit(elem_ir));
                }
            }
        } else {
            for slot in slots {
                if let Some(child) = slot {
                    self.lower_init_tree(child, elem_ty, span)?;
                } else {
                    self.emit(InstructionV2::ZeroInit(elem_ir));
                }
            }
        }
        self.emit(InstructionV2::MakeArray { ty: arr_ir, len });
        Ok(())
    }

    pub(super) fn lower_flex_tail_value<'e>(
        &mut self,
        tail: &InitTree<'e>,
        elem: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<u64> {
        match tail {
            InitTree::Array(slots) => {
                let len = slots.len() as u64;
                self.lower_array_tree_slots(slots, elem, len, span)?;
                Ok(len)
            }
            InitTree::Leaf(item) => {
                let len = self.flex_string_tail_len(item).ok_or_else(|| {
                    c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-STRUCT-INIT",
                        "type_check",
                        "flexible array member initializer must be a brace list or string literal",
                    )
                })?;
                let expected = C11Type::Array(Box::new(elem.clone()), len);
                self.lower_initializer(item, &expected, span)?;
                Ok(len)
            }
            _ => Err(self.value_error(span, "initializer shape does not match flexible array")),
        }
    }
}
