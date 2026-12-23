use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lower an ISO C23 `auto name = expr;` local. The type is inferred from
    /// the initializer; a variable that is addressed or holds an aggregate is
    /// wrapped in a slot cell like any other such local.
    pub(super) fn lower_auto_inferred_local(&mut self) -> C11Result<String> {
        let (name, span) = self.expect_ident()?;
        self.expect_sym("=")?;
        let init_expr = self.parse_expr_no_comma()?;
        let init_ty = self.lower_expr(&init_expr)?;
        let needs_cell = self.addressed.contains(&name)
            || matches!(init_ty, C11Type::Array(..) | C11Type::Union(_));
        if needs_cell {
            let cell_ptr_ty = C11Type::Pointer {
                target: Box::new(init_ty.clone()),
                quals: Qualifiers::default(),
            };
            let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
            let tmp_val = self.alloc_slot(&init_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(tmp_val));
            let slot = self.alloc_local_slot(&cell_ptr_ty, span.clone())?;
            self.emit(InstructionV2::StackAllocAt {
                ptr_ty: cell_ptr_ir,
                count_on_stack: false,
                readonly: false,
                source: self.span(&span),
            });
            self.emit(InstructionV2::StoreLocal(slot));
            self.emit(InstructionV2::LoadLocal(slot));
            self.emit(InstructionV2::LoadLocal(tmp_val));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: cell_ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(&span),
            });
            self.register_local(
                name.clone(),
                slot,
                init_ty,
                Qualifiers::default(),
                true,
                false,
                InitState::Initialized,
                false,
                None,
                span,
            )?;
        } else {
            let slot = self.alloc_local_slot(&init_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(slot));
            self.register_local(
                name.clone(),
                slot,
                init_ty,
                Qualifiers::default(),
                false,
                false,
                InitState::Initialized,
                false,
                None,
                span,
            )?;
        }
        Ok(name)
    }

    /// Lowers GNU `__auto_type name = expr;` locals (`c11-native/0.5`,
    /// minmax.h:92/132). clang gnu11 measured semantics
    /// (AC-STD-NATIVE-14, 2026-12-18): the declarator type is the
    /// *decayed* initializer expression type with top-level
    /// qualifiers dropped; every declarator deduces independently and
    /// requires an initializer. Storage is always automatic. Leading
    /// cv qualifiers (W5-G 2026-12-18, asm/string_64.h:34/47) and
    /// trailing ones apply to the deduced type's TOP level.
    pub(super) fn lower_auto_type_locals(
        &mut self,
        mut quals: Qualifiers,
    ) -> C11Result<Vec<String>> {
        let mut declared: Vec<String> = Vec::new();
        self.index += 1; // consume `auto_type`
        loop {
            if self.peek_kw("const") {
                quals.is_const = true;
                self.index += 1;
            } else if self.peek_kw("volatile") {
                quals.is_volatile = true;
                self.index += 1;
            } else if self.peek_kw("restrict") {
                quals.is_restrict = true;
                self.index += 1;
            } else {
                break;
            }
        }
        loop {
            let (name, span) = self.expect_ident()?;
            let _ = self.consume_declarator_tail()?;
            if !self.consume_sym("=") {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-C11-DECLARATION",
                    "type_check",
                    format!(
                        "declaration of variable '{name}' with deduced type '__auto_type' requires an initializer"
                    ),
                ));
            }
            let init_expr = self.parse_expr_no_comma()?;
            // One lowering pass yields BOTH the deduced type and the
            // initializer value on the stack: exactly one evaluation.
            let init_ty = self.lower_expr_decayed(&init_expr)?;
            // W5-G (clang gnu11 measured 2026-12-18; parallel to the plain
            // `unsigned short * const p = s;` spelling, see
            // lower_assignment): the declaration qualifiers live in the
            // LOCAL qualifier slot and the deduced type stays the
            // initializer's type verbatim — no qualifier is merged into
            // the type. A write through the deduced pointer (`*s0 = 7;`)
            // stays legal exactly like the plain spelling, while assigning
            // to the variable itself (`s0 = 0;`) is rejected.
            if let Some(prev) = self.scopes.last().and_then(|s| s.get(&name)) {
                let mut err = c11_error(
                    self.file,
                    span,
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("duplicate declaration of {name}"),
                );
                err.related.push(RelatedSpan::new(
                    self.file,
                    prev.declaration.start,
                    prev.declaration.end,
                    "previous declaration",
                ));
                return Err(err);
            }
            let needs_cell = self.addressed.contains(&name) || matches!(init_ty, C11Type::Union(_));
            if needs_cell {
                let cell_ptr_ty = C11Type::Pointer {
                    target: Box::new(init_ty.clone()),
                    quals: Qualifiers::default(),
                };
                let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
                let tmp_val = self.alloc_slot(&init_ty, span.clone())?;
                self.emit(InstructionV2::StoreLocal(tmp_val));
                let slot = self.alloc_local_slot(&cell_ptr_ty, span.clone())?;
                self.emit(InstructionV2::StackAllocAt {
                    ptr_ty: cell_ptr_ir,
                    count_on_stack: false,
                    readonly: false,
                    source: self.span(&span),
                });
                self.emit(InstructionV2::StoreLocal(slot));
                self.emit(InstructionV2::LoadLocal(slot));
                self.emit(InstructionV2::LoadLocal(tmp_val));
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: cell_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&span),
                });
                self.register_local(
                    name.clone(),
                    slot,
                    init_ty,
                    quals,
                    true,
                    false,
                    InitState::Initialized,
                    false,
                    None,
                    span,
                )?;
            } else {
                let slot = self.alloc_local_slot(&init_ty, span.clone())?;
                self.emit(InstructionV2::StoreLocal(slot));
                self.register_local(
                    name.clone(),
                    slot,
                    init_ty,
                    quals,
                    false,
                    false,
                    InitState::Initialized,
                    false,
                    None,
                    span,
                )?;
            }
            declared.push(name);
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(declared)
    }
}
