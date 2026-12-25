use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_field_ptr_from_ptr(
        &mut self,
        ptr_ty: &C11Type,
        fname: &str,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let C11Type::Pointer { target, quals } = ptr_ty else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                "arrow operator '->' requires pointer to struct or union",
            ));
        };
        let stripped_target = target.strip_aligned();
        let (is_union, agg_id, agg_desc) = match stripped_target {
            C11Type::Struct(sid) => {
                if let Some((_, fty, flex_off, _)) = self.env.structs[*sid]
                    .flex_member
                    .as_ref()
                    .filter(|(n, _, _, _)| n == fname)
                    .cloned()
                {
                    let elem_ty = flex_member_elem_type(&fty);
                    let src_ir = self.env.intern_ir(ptr_ty);
                    let byte_ptr_ty = C11Type::Pointer {
                        target: Box::new(C11Type::UChar),
                        quals: *quals,
                    };
                    let byte_ptr_ir = self.env.intern_ir(&byte_ptr_ty);
                    let out_ptr_ty = C11Type::Pointer {
                        target: Box::new(C11Type::Array(Box::new(elem_ty), 0)),
                        quals: *quals,
                    };
                    let out_ptr_ir = self.env.intern_ir(&out_ptr_ty);
                    let i64_id = self.env.table.i64_id();
                    self.emit(InstructionV2::CastAt {
                        from: src_ir,
                        to: byte_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    if flex_off > 0 {
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: flex_off,
                        });
                        self.emit(InstructionV2::PtrAddAt {
                            ptr_ty: byte_ptr_ir,
                            source: self.span(span),
                        });
                    }
                    self.emit(InstructionV2::CastAt {
                        from: byte_ptr_ir,
                        to: out_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    return Ok(out_ptr_ty);
                }
                (
                    false,
                    *sid,
                    format!("struct {}", self.env.structs[*sid].name),
                )
            }
            C11Type::Union(uid) => (true, *uid, format!("union {}", self.env.unions[*uid].name)),
            _ => {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-UNKNOWN-FIELD",
                    "type_check",
                    "member access requires struct or union type",
                ));
            }
        };
        if self.env.member_ambiguous(stripped_target, fname) {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!(
                    "{agg_desc} has ambiguous field {fname}: redeclared through anonymous struct/union members"
                ),
            ));
        }
        let Some(path) = self.env.resolve_member_path(is_union, agg_id, fname) else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!("{agg_desc} has no field {fname}"),
            ));
        };
        let mut cur_ptr_ty = ptr_ty.clone();
        for (step_is_union, step_agg_id, fidx, fty) in path {
            if !step_is_union
                && self.env.structs[step_agg_id].fields[fidx]
                    .bitfield
                    .is_some()
            {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "cannot take address of a bit-field",
                ));
            }
            let cur_ptr_ir = self.env.intern_ir(&cur_ptr_ty);
            let next_ptr_ty = C11Type::Pointer {
                target: Box::new(fty),
                quals: *quals,
            };
            let next_ptr_ir = self.env.intern_ir(&next_ptr_ty);
            self.emit(InstructionV2::FieldPtr {
                ptr_ty: cur_ptr_ir,
                field_idx: fidx,
                out_ptr_ty: next_ptr_ir,
            });
            cur_ptr_ty = next_ptr_ty;
        }
        Ok(cur_ptr_ty)
    }
}
