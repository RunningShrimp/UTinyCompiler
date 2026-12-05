use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[inline(never)]
    pub(super) fn parse_primary_non_paren(&mut self, tok: &'a Token<'a>) -> Go1Result<Expr> {
        let span = tok.span.clone();
        match tok.text {
            "+" | "-" | "!" | "^" => self.parse_unary(tok),
            "<-" => {
                let ch_expr = self.parse_operand()?;
                let end = ch_expr.span.end;
                let cty = ch_expr.concrete_ty();
                let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        format!(
                            "cannot receive from non-channel type {}",
                            self.env.display_name(&cty)
                        ),
                    ));
                };
                if dir == ChanDir::SendOnly {
                    return Err(go1_error(
                        self.cursor.file,
                        span.start..end,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "cannot receive from send-only channel",
                    ));
                }
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(*elem),
                    multi: Vec::new(),
                    kind: ExprKind::ChanRecv {
                        chan: Box::new(ch_expr),
                        chan_ty: cty,
                        checked: false,
                    },
                })
            }
            "&" => {
                let inner = self.parse_operand()?;
                let end = inner.span.end;
                let inner_ty = inner.concrete_ty();
                let ptr_ty = GoType::Pointer(Box::new(inner_ty));
                self.env.intern_ir(&ptr_ty);
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(ptr_ty),
                    multi: Vec::new(),
                    kind: ExprKind::AddrOf(Box::new(inner)),
                })
            }
            "*" => {
                let inner = self.parse_operand()?;
                let end = inner.span.end;
                let deref_span = span.start..end;
                let inner_ty = inner.concrete_ty();
                let GoType::Pointer(target) = self.env.underlying(&inner_ty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        format!(
                            "cannot dereference non-pointer type {}",
                            self.env.display_name(&inner_ty)
                        ),
                    ));
                };
                self.check_nil_deref(&inner, &deref_span)?;
                Ok(Expr {
                    span: deref_span,
                    ty: Some(*target),
                    multi: Vec::new(),
                    kind: ExprKind::Deref(Box::new(inner)),
                })
            }
            "(" => {
                let mut inner = self.parse_expr(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                inner.span = span.start..end;
                Ok(inner)
            }
            "[" => self.parse_bracket_expr(span),
            "true" => Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Bool(true)),
            }),
            "false" => Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Bool(false)),
            }),
            "nil" => Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Nil),
            }),
            "iota" => {
                let val = self.iota.ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        span.clone(),
                        "E-GO1-BIND",
                        "bind",
                        "cannot use iota outside a const declaration",
                    )
                })?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Int(BigInt::from_i64(val))),
                })
            }
            text if text.starts_with('"') || text.starts_with('`') => {
                let bytes = decode_go_string(text).ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        span.clone(),
                        "E-GO1-SYNTAX",
                        "parse",
                        format!("invalid string literal {text}"),
                    )
                })?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Str(bytes)),
                })
            }
            text if text.starts_with('\'') => {
                let ch = decode_go_rune(text).ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        span.clone(),
                        "E-GO1-SYNTAX",
                        "parse",
                        format!("invalid rune literal {text}"),
                    )
                })?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Rune(BigInt::from_i64(i64::from(ch as u32)))),
                })
            }
            text if text.as_bytes()[0].is_ascii_digit() || text.starts_with('.') => {
                let val = parse_go_number_literal(text, self.cursor.file, span.clone())?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(val),
                })
            }
            "new" if self.cursor.consume("(") => {
                // Go 1.26: `new` accepts either a type `new(T)` OR an arbitrary expression `new(expr)`.
                let saved = self.cursor.clone();
                let mut parsed_type_only: Option<GoType> = None;
                if let Ok(Some(ty)) = self.consume_type_with_generics() {
                    if self.cursor.peek().is_some_and(|t| t.text == ")") {
                        parsed_type_only = Some(ty);
                    } else {
                        self.cursor = saved;
                    }
                } else {
                    self.cursor = saved;
                }
                if let Some(ty) = parsed_type_only {
                    let end = self
                        .cursor
                        .peek()
                        .map_or(self.cursor.source_len, |t| t.span.end);
                    self.cursor.expect(")")?;
                    let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
                    self.env.intern_ir(&ptr_ty);
                    Ok(Expr {
                        span: span.start..end,
                        ty: Some(ptr_ty),
                        multi: Vec::new(),
                        kind: ExprKind::BuiltinNew(ty),
                    })
                } else {
                    let init_expr = self.parse_expr(1)?;
                    let end = self
                        .cursor
                        .peek()
                        .map_or(self.cursor.source_len, |t| t.span.end);
                    self.cursor.expect(")")?;
                    let elem_ty = self.resolve_expr_type(&init_expr, None)?;
                    let ptr_ty = GoType::Pointer(Box::new(elem_ty.clone()));
                    self.env.intern_ir(&ptr_ty);
                    Ok(Expr {
                        span: span.start..end,
                        ty: Some(ptr_ty),
                        multi: Vec::new(),
                        kind: ExprKind::BuiltinNewExpr {
                            elem_ty,
                            init: Box::new(init_expr),
                        },
                    })
                }
            }
            "recover" if self.cursor.consume("(") => {
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(GoType::Interface(0)),
                    multi: Vec::new(),
                    kind: ExprKind::BuiltinRecover,
                })
            }
            "struct" => {
                // Inline anonymous empty struct composite literal: `struct{}{}`
                let ty = if self.cursor.consume("{") && self.cursor.consume("}") {
                    let sname = "__empty_struct".to_owned();
                    if let Some(existing) = self.env.by_name.get(&sname).cloned() {
                        existing
                    } else {
                        let def_digest = digest_bytes(b"go1.struct:__empty_struct");
                        let ir_id = self.env.table.intern(TypeKind::Struct {
                            nominal_id: NominalId {
                                profile: GO1_PROFILE.to_owned(),
                                file: self.cursor.file.to_owned(),
                                name: sname.clone(),
                                def_digest: def_digest.clone(),
                            },
                            fields: Vec::new(),
                            size: 0,
                            align: 1,
                            has_flex_array: false,
                        });
                        let sid = self.env.structs.len();
                        self.env.structs.push(GoStructDef {
                            name: sname.clone(),
                            file: self.cursor.file.to_owned(),
                            span: span.clone(),
                            fields: Vec::new(),
                            size: 0,
                            align: 1,
                            ir_id,
                            def_digest,
                        });
                        let st = GoType::Struct(sid);
                        self.env.by_name.insert(sname, st.clone());
                        st
                    }
                } else {
                    return Err(self.cursor.error("expected '{}' after inline struct"));
                };
                self.cursor.expect("{")?;
                self.parse_struct_literal(ty, span)
            }
            "map" => self.parse_map_literal(span),
            "func" => self.parse_closure_literal(span),
            "make" if self.cursor.consume("(") => {
                let ty = self.cursor.expect_type(self.env)?;
                match ty.clone() {
                    GoType::Slice(_) => {
                        self.cursor.expect(",")?;
                        let len = self.parse_expr(1)?;
                        let cap = if self.cursor.consume(",") {
                            Some(Box::new(self.parse_expr(1)?))
                        } else {
                            None
                        };
                        let end = self
                            .cursor
                            .peek()
                            .map_or(self.cursor.source_len, |t| t.span.end);
                        self.cursor.expect(")")?;
                        Ok(Expr {
                            span: span.start..end,
                            ty: Some(ty.clone()),
                            multi: Vec::new(),
                            kind: ExprKind::BuiltinMakeSlice {
                                slice_ty: ty,
                                len: Box::new(len),
                                cap,
                            },
                        })
                    }
                    GoType::Map(_, _) => {
                        if self.cursor.consume(",") {
                            // Optional size hint ignored deterministically
                            let _ = self.parse_expr(1)?;
                        }
                        let end = self
                            .cursor
                            .peek()
                            .map_or(self.cursor.source_len, |t| t.span.end);
                        self.cursor.expect(")")?;
                        Ok(Expr {
                            span: span.start..end,
                            ty: Some(ty.clone()),
                            multi: Vec::new(),
                            kind: ExprKind::MapMake { map_ty: ty },
                        })
                    }
                    GoType::Chan(_, dir) => {
                        if dir != ChanDir::Both {
                            return Err(go1_error(
                                self.cursor.file,
                                span,
                                "E-TYPE-CHAN-DIR",
                                "type_check",
                                "make() requires a bidirectional channel type",
                            ));
                        }
                        let cap = if self.cursor.consume(",") {
                            Some(Box::new(self.parse_expr(1)?))
                        } else {
                            None
                        };
                        let end = self
                            .cursor
                            .peek()
                            .map_or(self.cursor.source_len, |t| t.span.end);
                        self.cursor.expect(")")?;
                        Ok(Expr {
                            span: span.start..end,
                            ty: Some(ty.clone()),
                            multi: Vec::new(),
                            kind: ExprKind::ChanMake { chan_ty: ty, cap },
                        })
                    }
                    _ => Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        "make() requires a slice, map, or chan type",
                    )),
                }
            }
            "append" if self.cursor.consume("(") => {
                let slice = self.parse_expr(1)?;
                let st = slice.concrete_ty();
                let GoType::Slice(elem_ty) = self.env.underlying(&st).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        slice.span,
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        "append() first argument must be a slice",
                    ));
                };
                let mut elems = Vec::new();
                let mut spread = false;
                while self.cursor.consume(",") {
                    let e = self.parse_expr(1)?;
                    if self.cursor.consume("...") {
                        spread = true;
                        let ety = e.concrete_ty();
                        let ok_spread = self.env.underlying(&ety) == self.env.underlying(&st)
                            || (*elem_ty == GoType::Uint8
                                && *self.env.underlying(&ety) == GoType::String);
                        if !ok_spread {
                            self.check_assignable(&e, &st, None, "E-TYPE-ARGUMENT")?;
                        }
                        elems.push(e);
                        break;
                    }
                    self.check_assignable(&e, &elem_ty, None, "E-TYPE-ARGUMENT")?;
                    elems.push(e);
                }
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(st.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::BuiltinAppend {
                        slice: Box::new(slice),
                        elems,
                        slice_ty: st,
                        spread,
                    },
                })
            }
            "copy" if self.cursor.consume("(") => {
                let dst = self.parse_expr(1)?;
                self.cursor.expect(",")?;
                let src = self.parse_expr(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                let dty = dst.concrete_ty();
                let sty = src.concrete_ty();
                if dty != sty || !matches!(self.env.underlying(&dty), GoType::Slice(_)) {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        "copy() requires matching slice types",
                    ));
                }
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(GoType::Int),
                    multi: Vec::new(),
                    kind: ExprKind::BuiltinCopy {
                        dst: Box::new(dst),
                        src: Box::new(src),
                        slice_ty: dty,
                    },
                })
            }
            "complex" if self.cursor.consume("(") => {
                let r = self.parse_expr(1)?;
                self.cursor.expect(",")?;
                let i = self.parse_expr(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                self.check_builtin_complex(r, i, span.start..end)
            }
            "real" | "imag" if self.cursor.consume("(") => {
                let is_real = tok.text == "real";
                let arg = self.parse_expr(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                self.check_builtin_real_imag(is_real, arg, span.start..end)
            }
            "min" | "max"
                if self.scopes.iter().all(|s| !s.contains_key(tok.text))
                    && !self.definitions.contains_key(tok.text)
                    && self.cursor.consume("(") =>
            {
                let is_min = tok.text == "min";
                let mut args = Vec::new();
                while !self.cursor.consume(")") {
                    args.push(self.parse_expr(1)?);
                    if self.cursor.consume(")") {
                        break;
                    }
                    self.cursor.expect(",")?;
                }
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.start);
                if args.is_empty() {
                    return Err(go1_error(
                        self.cursor.file,
                        span.start..end,
                        "E-GO1-CALL-ARITY",
                        "type_check",
                        format!("{}() requires at least 1 argument", tok.text),
                    ));
                }
                if args.iter().any(Expr::is_poisoned) {
                    let root = args.iter().find_map(|a| a.poison_info().0);
                    return Ok(Expr::error_expr(span.start..end, root, true));
                }
                // Determine unified target type from first typed argument (or default to first resolved type)
                let target_ty = if let Some(typed) = args.iter().find_map(|a| a.ty.clone()) {
                    typed
                } else {
                    self.resolve_expr_type(&args[0], None)?
                };
                for arg in &args {
                    self.check_assignable(arg, &target_ty, None, "E-TYPE-ARGUMENT")?;
                }
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(target_ty),
                    multi: Vec::new(),
                    kind: ExprKind::BuiltinMinMax { is_min, args },
                })
            }
            "len" | "cap" if self.cursor.consume("(") => {
                let is_len = tok.text == "len";
                let arg = self.parse_expr(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                let arg_ty = arg.concrete_ty();
                match self.env.underlying(&arg_ty).clone() {
                    GoType::Array(_, len) => Ok(Expr {
                        span: span.start..end,
                        ty: None,
                        multi: Vec::new(),
                        kind: ExprKind::Const(ConstValue::Int(BigInt::from_u64(len))),
                    }),
                    GoType::Slice(_) | GoType::Chan(_, _) => Ok(Expr {
                        span: span.start..end,
                        ty: Some(GoType::Int),
                        multi: Vec::new(),
                        kind: if is_len {
                            ExprKind::BuiltinLen(Box::new(arg))
                        } else {
                            ExprKind::BuiltinCap(Box::new(arg))
                        },
                    }),
                    GoType::String | GoType::Map(_, _) if is_len => Ok(Expr {
                        span: span.start..end,
                        ty: Some(GoType::Int),
                        multi: Vec::new(),
                        kind: ExprKind::BuiltinLen(Box::new(arg)),
                    }),
                    _ => Err(go1_error(
                        self.cursor.file,
                        arg.span,
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        format!(
                            "{}() does not accept {}",
                            tok.text,
                            self.env.display_name(&arg_ty)
                        ),
                    )),
                }
            }
            text if self.templates.types.contains_key(text) => {
                let target = self.parse_generic_type_instantiation(text, span.clone())?;
                if self.cursor.consume("{") {
                    return self.parse_struct_literal(target, span);
                }
                self.cursor.expect("(")?;
                let inner = self.parse_expr(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                self.check_conversion(target, inner, span.start..end)
            }
            text if self.env.lookup_type(text).is_some() => {
                let target = self.env.lookup_type(text).unwrap();
                if self.cursor.consume("{") {
                    return self.parse_struct_literal(target, span);
                }
                self.cursor.expect("(")?;
                let inner = self.parse_expr(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                self.check_conversion(target, inner, span.start..end)
            }
            name if is_identifier(name) => {
                if self.templates.funcs.contains_key(name) {
                    if self
                        .cursor
                        .peek()
                        .is_some_and(|t| matches!(t.text, "(" | "["))
                    {
                        return self.parse_generic_call(tok);
                    }
                    // Go 1.27: uninstantiated generic function used as value (inferred in assignment/conversion/composite/send context)
                    return Ok(Expr {
                        span,
                        ty: None,
                        multi: Vec::new(),
                        kind: ExprKind::GenericFuncRef(name.to_owned()),
                    });
                }
                if self.cursor.consume("(") {
                    if let Some(intr) = self.try_parse_stdlib_intrinsic(tok)? {
                        return Ok(intr);
                    }
                    if let Some(local) = self.find_local(name) {
                        self.mark_local_read(name);
                        let callee = Expr {
                            span: span.clone(),
                            ty: Some(local.ty.clone()),
                            multi: Vec::new(),
                            kind: if local.is_heap_cell {
                                ExprKind::LoadCell {
                                    slot: local.slot,
                                    ty: local.ty,
                                }
                            } else {
                                ExprKind::Load(local.slot)
                            },
                        };
                        return self.parse_indirect_call(callee);
                    }
                    return self.parse_call(tok);
                }
                if let Some(local) = self.find_local(name) {
                    self.mark_local_read(name);
                    if let Some(facts) = self.facts.as_deref_mut() {
                        facts.local(self.cursor.file, &span, &local.declaration);
                    }
                    if local.ty.is_poisoned() {
                        return Ok(Expr::error_expr(span, local.poison_root, false));
                    }
                    let kind = if local.is_heap_cell {
                        ExprKind::LoadCell {
                            slot: local.slot,
                            ty: local.ty.clone(),
                        }
                    } else {
                        ExprKind::Load(local.slot)
                    };
                    return Ok(Expr {
                        span,
                        ty: Some(local.ty),
                        multi: Vec::new(),
                        kind,
                    });
                }
                if let Some(cdef) = self.find_const(name) {
                    return Ok(Expr {
                        span,
                        ty: cdef.ty.clone(),
                        multi: Vec::new(),
                        kind: ExprKind::Const(cdef.value.clone()),
                    });
                }
                let pkgvar_name = format!("__utiny_pkgvar_{name}");
                if let Some(vdecl) = self.definitions.get(&pkgvar_name) {
                    if let Some(&vidx) = self.indices.get(&pkgvar_name) {
                        let ty = vdecl.results.first().cloned().unwrap_or(GoType::Unit);
                        return Ok(Expr {
                            span,
                            ty: Some(ty),
                            multi: Vec::new(),
                            kind: ExprKind::CallDirectTyped {
                                function: vidx,
                                param_tys: Vec::new(),
                                args: Vec::new(),
                            },
                        });
                    }
                }
                if let Some(fdecl) = self.definitions.get(name) {
                    if fdecl.receiver.is_none() {
                        let func_ty = GoType::Func {
                            params: fdecl.params.iter().map(|p| p.ty.clone()).collect(),
                            results: fdecl.results.clone(),
                        };
                        self.env.intern_ir(&func_ty);
                        return Ok(Expr {
                            span,
                            ty: Some(func_ty.clone()),
                            multi: Vec::new(),
                            kind: ExprKind::FuncValue {
                                func_ty,
                                function: self.indices[name],
                            },
                        });
                    }
                }
                let mut err = go1_error(
                    self.cursor.file,
                    span.clone(),
                    "E-GO1-BIND",
                    "bind",
                    format!("undeclared identifier {name:?}"),
                );
                err.anchor = Some(format!("fn:{}/ident:{name}", self.function));
                self.attach_ident_typo_help(name, &mut err);
                if self.in_recovery_mode() {
                    let fp = self.push_diag(err);
                    return Ok(Expr::error_expr(span, Some(fp), true));
                }
                Err(err)
            }
            _ => Err(go1_error(
                self.cursor.file,
                span,
                "E-GO1-SYNTAX",
                "parse",
                "expected expression",
            )),
        }
    }
}
