use super::block_extern_fn::is_direct_fn_declarator;
use super::*;

mod auto_inference;
mod base_type;
mod declare_cell;
mod declare_plain;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn parse_local_decl_with_attrs(
        &mut self,
        mut attrs: super::super::C23Attrs,
    ) -> C11Result<()> {
        let extra_attrs =
            parse_c23_attributes(self.tokens, &mut self.index, self.file, self.source_len)?;
        attrs.merge(extra_attrs);
        // C11 6.7.1 storage-class specifiers may lead the declaration
        // specifiers; GNU/C23 attributes may sit between them. Consumed here
        // so `extern`/`typedef` reach the declarator loop without changing
        // the shared type-specifier parser's signature.
        let mut is_extern_local = false;
        let mut is_typedef_local = false;
        loop {
            if self.peek_kw("extern") {
                is_extern_local = true;
                self.index += 1;
            } else if self.peek_kw("typedef") {
                is_typedef_local = true;
                self.index += 1;
            } else if is_declaration_attribute_start(self.tokens, self.index) {
                consume_declaration_attribute(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                )?;
            } else {
                break;
            }
        }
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
            let name = self.lower_auto_inferred_local()?;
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
        let outer_local_flag = std::mem::replace(&mut self.env.parsing_local_decl, true);
        let (base_ty, mut base_quals) = self.parse_local_decl_base_type()?;
        self.env.parsing_local_decl = outer_local_flag;
        if is_constexpr_local {
            base_quals.is_const = true;
        }
        // ISO C11 §6.7p1: a declaration may consist of declaration-specifiers with no
        // init-declarator (pure type declaration), e.g. `enum { A = 1 };` or
        // `struct S { int x; };` used for local type definitions.
        if matches!(
            self.tokens.get(self.index),
            Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ";"
        ) {
            // leave `;` for the caller, which finishes the declaration
            return Ok(());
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

            let mut direct_fn_declarator = false;
            let (name, ty, quals, span) = if let Some(inferred) = unsized_array_decl {
                inferred
            } else {
                let decl_start = self.index;
                let (name, ty, quals, span) = parse_declarator(
                    base_ty.clone(),
                    base_quals,
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?;
                direct_fn_declarator =
                    is_direct_fn_declarator(self.tokens, decl_start, self.index, &name);
                (name, ty, quals, span)
            };
            // GNU/C23 attributes may trail each declarator, exactly like
            // the file-scope loop (kernel BUILD_BUG_ON emits __error__
            // after the parameter list).
            while is_declaration_attribute_start(self.tokens, self.index) {
                consume_declaration_attribute(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                )?;
            }
            if is_typedef_local {
                self.declare_block_typedef(name, ty)?;
                if !self.consume_sym(",") {
                    break;
                }
                continue;
            }
            let is_fn_decl =
                matches!(ty, C11Type::FuncPtr { .. }) && (is_extern_local || direct_fn_declarator);
            if is_extern_local || is_fn_decl {
                if is_fn_decl {
                    self.declare_block_extern_fn(name, ty, span)?;
                } else {
                    if self.peek_sym("=") {
                        return Err(c11_error(
                            self.file,
                            span,
                            "E-C11-DECLARATION",
                            "type_check",
                            "a block-scope extern declaration with an initializer is not \
                             supported; move the definition to file scope",
                        ));
                    }
                    self.declare_block_extern_var(name, ty, quals, span)?;
                }
                if !self.consume_sym(",") {
                    break;
                }
                continue;
            }
            if ty == C11Type::Void {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    "variable cannot have incomplete type void",
                ));
            }
            // Review r2 stopgaps R2-01/R2-02 (decision 27, reworked
            // 2026-12-13): a mutable `static` local WITH an initializer would
            // replay it at every call entry, so mutations are lost across
            // calls — still rejected. An UNINITIALIZED mutable `static` local
            // now lowers to real program-lifetime storage (a unique
            // GlobalCell, zero-filled per C11 6.7.10; see declare_cell_local
            // and declare_plain_local), which is what cJSON's
            // `static char version[15]` needs.
            if is_static_local && !quals.is_const && self.peek_sym("=") {
                self.push_diag(utiny_frontend_spi::unsupported_feature(
                    self.file,
                    span.clone(),
                    "mutable.static.local.init",
                    &format!(
                        "static local '{name}' is mutable and initialized; uninitialized mutable static locals are supported"
                    ),
                    "drop the initializer, add `const`, or use an automatic (non-static) variable instead",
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
                if self.declare_cell_local(name.clone(), ty, quals, span, is_static_local)? {
                    declared_names.push(name);
                }
            } else if self.declare_plain_local(
                name.clone(),
                ty,
                quals,
                span,
                is_static_local,
                is_constexpr_local,
            )? {
                declared_names.push(name);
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
