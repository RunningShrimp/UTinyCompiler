use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn parse_local_decl_with_attrs(
        &mut self,
        mut attrs: super::super::C23Attrs,
    ) -> C11Result<()> {
        let extra_attrs =
            parse_c23_attributes(self.tokens, &mut self.index, self.file, self.source_len)?;
        attrs.merge(extra_attrs);
        // ISO C23 §6.7.1: `auto x = expr;` object type inference
        if self.env.mode.is_c23()
            && self.peek_kw("auto")
            && matches!(
                (
                    self.tokens.get(self.index + 1),
                    self.tokens.get(self.index + 2)
                ),
                (
                    Some(Token { kind: TokenKind::Ident(_), .. }),
                    Some(Token { kind: TokenKind::Symbol(s), .. })
                ) if s == "="
            )
        {
            self.index += 1; // consume `auto`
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
                let slot = self.alloc_slot(&cell_ptr_ty, span.clone())?;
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
                let slot = self.alloc_slot(&init_ty, span.clone())?;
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
            if attrs.maybe_unused {
                if let Some(loc) = self.find_local_mut(&name) {
                    loc.suppressed_unused = true;
                }
            }
            return Ok(());
        }

        let is_static_local = self.peek_kw("static");
        let is_constexpr_local = self.peek_kw("constexpr");
        // Handle C23 `typeof(local_var)` / `typeof_unqual(local_var)` cleanly before global type parser
        let (base_ty, mut base_quals) = if matches!(
            self.peek(),
            Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "typeof" || k == "typeof_unqual"
        ) {
            let strip_quals = self.peek_kw("typeof_unqual");
            let save = self.index;
            self.index += 1;
            if self.consume_sym("(") {
                if let Some(Token {
                    kind: TokenKind::Ident(vname),
                    ..
                }) = self.peek().cloned()
                {
                    if let Some(loc) = self.find_local(&vname) {
                        if matches!(
                            self.tokens.get(self.index + 1),
                            Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ")"
                        ) {
                            self.index += 2;
                            let q = if strip_quals {
                                Qualifiers::default()
                            } else {
                                loc.quals
                            };
                            (loc.ty, q)
                        } else {
                            self.index = save;
                            parse_type_specifier_with_quals(
                                self.tokens,
                                &mut self.index,
                                self.file,
                                self.source_len,
                                self.env,
                            )?
                        }
                    } else {
                        self.index = save;
                        parse_type_specifier_with_quals(
                            self.tokens,
                            &mut self.index,
                            self.file,
                            self.source_len,
                            self.env,
                        )?
                    }
                } else {
                    self.index = save;
                    parse_type_specifier_with_quals(
                        self.tokens,
                        &mut self.index,
                        self.file,
                        self.source_len,
                        self.env,
                    )?
                }
            } else {
                self.index = save;
                parse_type_specifier_with_quals(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?
            }
        } else {
            parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?
        };
        if is_constexpr_local {
            base_quals.is_const = true;
        }
        let mut declared_names: Vec<String> = Vec::new();
        loop {
            let saved = self.index;
            let (ty_stars, star_quals) = parse_pointer_stars(
                base_ty.clone(),
                base_quals,
                self.tokens,
                &mut self.index,
                self.file,
                self.env,
            )?;
            let is_vla_candidate = matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Ident(_), .. }),
                    Some(Token { kind: TokenKind::Symbol(s), .. })
                ) if s == "["
            );
            let mut unsized_array_decl: Option<(String, C11Type, Qualifiers, Range<usize>)> = None;
            if is_vla_candidate {
                let (name, span) = self.expect_ident()?;
                self.expect_sym("[")?;
                if self.consume_sym("]") {
                    // ISO C11 §6.7.9p22: unsized local array `T arr[] = { ... };`
                    let inferred_len = count_initializer_elements(self.tokens, self.index);
                    if inferred_len > 0 {
                        let arr_ty = C11Type::Array(Box::new(ty_stars.clone()), inferred_len);
                        self.env.intern_ir(&arr_ty);
                        unsized_array_decl = Some((name, arr_ty, star_quals, span));
                    } else {
                        self.index = saved;
                    }
                } else {
                    let len_expr = self.parse_expr()?;
                    self.expect_sym("]")?;
                    if len_expr.const_int_value(self.env).is_some() {
                        self.index = saved;
                    } else {
                        if star_quals.is_atomic {
                            return Err(c11_error(
                                self.file,
                                span,
                                "E-TYPE-ATOMIC-INVALID",
                                "type_check",
                                "'_Atomic' qualifier cannot be applied to a VLA",
                            ));
                        }
                        let len_ty = self.lower_expr(&len_expr)?;
                        if !len_ty.is_integer() {
                            return Err(c11_error(
                                self.file,
                                len_expr.span(),
                                "E-TYPE-ARRAY-LENGTH",
                                "type_check",
                                "VLA length must have integer type",
                            ));
                        }
                        let vla_ty = C11Type::Vla(Box::new(ty_stars));
                        let ptr_ir = self.env.intern_ir(&vla_ty);
                        let slot = self.alloc_slot(&vla_ty, span.clone())?;
                        self.emit(InstructionV2::StackAllocAt {
                            ptr_ty: ptr_ir,
                            count_on_stack: true,
                            readonly: false,
                            source: self.span(&span),
                        });
                        self.emit(InstructionV2::StoreLocal(slot));
                        self.register_local(
                            name,
                            slot,
                            vla_ty,
                            star_quals,
                            false,
                            false,
                            InitState::Initialized,
                            false,
                            None,
                            span,
                        )?;
                        if !self.consume_sym(",") {
                            break;
                        }
                        continue;
                    }
                }
            } else {
                self.index = saved;
            }

            let (name, ty, quals, span) = if let Some(inferred) = unsized_array_decl {
                inferred
            } else {
                parse_declarator(
                    base_ty.clone(),
                    base_quals,
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?
            };
            if ty == C11Type::Void {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    "variable cannot have incomplete type void",
                ));
            }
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

            let needs_cell = self.addressed.contains(&name)
                || matches!(ty, C11Type::Union(_) | C11Type::Array(..));
            if needs_cell {
                let cell_ptr_ty = C11Type::Pointer {
                    target: Box::new(ty.clone()),
                    quals: Qualifiers::default(),
                };
                let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
                let slot = self.alloc_slot(&cell_ptr_ty, span.clone())?;
                if is_static_local {
                    self.emit(InstructionV2::HeapAllocAt {
                        ptr_ty: cell_ptr_ir,
                        count_on_stack: false,
                        source: self.span(&span),
                    });
                } else {
                    self.emit(InstructionV2::StackAllocAt {
                        ptr_ty: cell_ptr_ir,
                        count_on_stack: false,
                        readonly: false,
                        source: self.span(&span),
                    });
                }
                self.emit(InstructionV2::StoreLocal(slot));
                let mut poisoned_fp: Option<Option<String>> = None;
                let mut has_init = false;
                let mut init_is_null = false;
                let mut null_sp: Option<Range<usize>> = None;
                if self.consume_sym("=") {
                    has_init = true;
                    let init = self.parse_initializer()?;
                    if let InitItem::Expr(ref e) = init {
                        if matches!(ty, C11Type::Pointer { .. })
                            && (matches!(e, Expr::Null(_))
                                || e.const_int_value(self.env) == Some(0))
                        {
                            init_is_null = true;
                            null_sp = Some(e.span());
                        }
                    }
                    self.emit(InstructionV2::LoadLocal(slot));
                    match self.lower_initializer(&init, &ty, &span) {
                        Ok(()) => {
                            if let Some(root) = self.last_poison_root.clone() {
                                self.poison_local_symbol(&name, &root);
                                poisoned_fp = Some(Some(root));
                            } else {
                                self.emit(InstructionV2::StorePtrAt {
                                    ptr_ty: cell_ptr_ir,
                                    volatile: quals.is_volatile,
                                    atomic: quals.is_atomic,
                                    source: self.span(&span),
                                });
                            }
                        }
                        Err(mut err) if self.in_recovery_mode() => {
                            if err.anchor.is_none() {
                                err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                            }
                            err.related.push(
                                RelatedSpan::new(
                                    self.file,
                                    span.start,
                                    span.end,
                                    "variable declared here",
                                )
                                .with_kind("declaration"),
                            );
                            let fp = self.push_diag(err);
                            self.poison_local_symbol(&name, &fp);
                            poisoned_fp = Some(Some(fp));
                        }
                        Err(mut err) => {
                            if err.anchor.is_none() {
                                err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                            }
                            return Err(err);
                        }
                    }
                }
                if let Some(root) = poisoned_fp {
                    self.bind_poisoned_local(name, span, root);
                } else {
                    if quals.is_const {
                        self.emit(InstructionV2::LoadLocal(slot));
                        self.emit(InstructionV2::MarkReadonly {
                            ptr_ty: cell_ptr_ir,
                        });
                    }
                    let is_agg = matches!(
                        ty,
                        C11Type::Array(..) | C11Type::Struct(_) | C11Type::Union(_)
                    );
                    let init_state = if has_init || is_static_local || is_agg {
                        InitState::Initialized
                    } else {
                        InitState::Uninitialized
                    };
                    declared_names.push(name.clone());
                    self.register_local(
                        name,
                        slot,
                        ty,
                        quals,
                        true,
                        is_static_local,
                        init_state,
                        init_is_null,
                        null_sp,
                        span,
                    )?;
                }
            } else {
                let slot = self.alloc_slot(&ty, span.clone())?;
                let mut poisoned_fp: Option<Option<String>> = None;
                let mut has_init = false;
                let mut init_is_null = false;
                let mut null_sp: Option<Range<usize>> = None;
                if self.consume_sym("=") {
                    has_init = true;
                    let init = self.parse_initializer()?;
                    if is_constexpr_local {
                        let is_const_ok = match &init {
                            InitItem::Expr(e) => {
                                e.const_int_value(self.env).is_some()
                                    || matches!(e, Expr::FloatLit(..))
                            }
                            _ => true,
                        };
                        if !is_const_ok {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-C23-CONSTEXPR",
                                "type_check",
                                "constexpr local initializer must be a compile-time constant expression",
                            ));
                        }
                        if let InitItem::Expr(e) = &init {
                            if let Some(cv) = e.const_int_value(self.env) {
                                self.env
                                    .constexpr_vals
                                    .insert(name.clone(), (ty.clone(), cv));
                            }
                        }
                    }
                    if let InitItem::Expr(ref e) = init {
                        if matches!(ty, C11Type::Pointer { .. })
                            && (matches!(e, Expr::Null(_) | Expr::Nullptr(_))
                                || e.const_int_value(self.env) == Some(0))
                        {
                            init_is_null = true;
                            null_sp = Some(e.span());
                        }
                    }
                    match self.lower_initializer(&init, &ty, &span) {
                        Ok(()) => {
                            if let Some(root) = self.last_poison_root.clone() {
                                self.poison_local_symbol(&name, &root);
                                poisoned_fp = Some(Some(root));
                            }
                        }
                        Err(mut err) if self.in_recovery_mode() => {
                            if err.anchor.is_none() {
                                err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                            }
                            err.related.push(
                                RelatedSpan::new(
                                    self.file,
                                    span.start,
                                    span.end,
                                    "variable declared here",
                                )
                                .with_kind("declaration"),
                            );
                            let fp = self.push_diag(err);
                            self.poison_local_symbol(&name, &fp);
                            poisoned_fp = Some(Some(fp));
                        }
                        Err(mut err) => {
                            if err.anchor.is_none() {
                                err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                            }
                            return Err(err);
                        }
                    }
                } else {
                    if is_constexpr_local {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-C23-CONSTEXPR",
                            "type_check",
                            "constexpr local declaration requires a constant initializer",
                        ));
                    }
                    let ir_ty = self.env.intern_ir(&ty);
                    self.emit(InstructionV2::ZeroInit(ir_ty));
                }
                if let Some(root) = poisoned_fp {
                    self.bind_poisoned_local(name, span, root);
                } else {
                    self.emit(InstructionV2::StoreLocal(slot));
                    let is_agg = matches!(
                        ty,
                        C11Type::Array(..) | C11Type::Struct(_) | C11Type::Union(_)
                    );
                    let init_state = if has_init || is_static_local || is_agg {
                        InitState::Initialized
                    } else {
                        InitState::Uninitialized
                    };
                    declared_names.push(name.clone());
                    self.register_local(
                        name,
                        slot,
                        ty,
                        quals,
                        false,
                        is_static_local,
                        init_state,
                        init_is_null,
                        null_sp,
                        span,
                    )?;
                }
            }
            if !self.consume_sym(",") {
                break;
            }
        }
        if attrs.maybe_unused {
            for dname in declared_names {
                if let Some(loc) = self.find_local_mut(&dname) {
                    loc.suppressed_unused = true;
                }
            }
        }
        Ok(())
    }
}
