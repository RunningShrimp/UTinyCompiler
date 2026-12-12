use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if let Expr::Var(name, nspan) = callee {
            if self.find_local(name).is_none() {
                if self.in_recovery_mode()
                    && self.env.fn_attrs.get(name).is_some_and(|a| a.deprecated)
                {
                    let mut w = Diagnostic::warning_with_span(
                        "W-C23-DEPRECATED",
                        "type_check",
                        format!("use of `[[deprecated]]` function `{name}`"),
                        self.span(nspan),
                        format!("migrate away from deprecated function `{name}`"),
                    );
                    w.anchor = Some(format!(
                        "fn:{}/deprecated:{name}:{}",
                        self.function, nspan.start
                    ));
                    self.push_warning(w);
                }
                let Some(sig) = self.visible.get(name) else {
                    return Err(c11_error(
                        self.file,
                        nspan.clone(),
                        "E-C11-DECLARATION",
                        "type_check",
                        format!("function {name} is not declared at this point"),
                    ));
                };
                if sig.is_variadic
                    && matches!(name.as_str(), "printf" | "sprintf" | "sscanf" | "fprintf")
                {
                    return self.lower_variadic_stdio_call(name, args, span);
                }
                if sig.is_variadic {
                    return Err(c11_error(
                        self.file,
                        nspan.clone(),
                        "E-ABI-VARARGS-UNSUPPORTED",
                        "link",
                        format!(
                            "variadic function '{name}' cannot cross the C ABI boundary: \
                             IR v2 cannot express varargs (ABI-CC-07); call a fixed-arity shim instead"
                        ),
                    ));
                }
                if sig.params.len() != args.len() {
                    let mut err = c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "argument count does not match function declaration",
                    );
                    err.expected = Some(Box::new(sig.params.len().into()));
                    err.actual = Some(Box::new(args.len().into()));
                    if let Some(sp) = self.symbols.spans.get(name) {
                        err.related.push(RelatedSpan::new(
                            sp.file.clone(),
                            sp.start,
                            sp.end,
                            "function declared here",
                        ));
                    }
                    return Err(err);
                }
                if let Some(&callee_idx) = self.symbols.indices.get(name) {
                    self.lower_call_args(args, &sig.params)?;
                    if let Some(facts) = self.facts.as_deref_mut() {
                        facts.call(self.file, nspan, self.function, name);
                    }
                    self.emit(InstructionV2::CallDirect {
                        function: callee_idx,
                    });
                    return Ok(sig.return_type.clone());
                }
                if let Some(&import_idx) = self.symbols.extern_imports.and_then(|map| map.get(name))
                {
                    self.lower_call_args(args, &sig.params)?;
                    if let Some(facts) = self.facts.as_deref_mut() {
                        facts.call(self.file, nspan, self.function, name);
                    }
                    self.emit(InstructionV2::CallExtern { import_idx });
                    return Ok(sig.return_type.clone());
                }
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-UNDEFINED-FUNCTION",
                    "type_check",
                    format!("function {name} has no definition"),
                ));
            }
        }
        let callee_ty = self.lower_expr(callee)?;
        // C11 6.5.2.2p1: "pointer to function returning T" adjusts to its pointed-to type.
        let fptr_ty = match callee_ty {
            ty @ C11Type::FuncPtr { .. } => ty,
            C11Type::Pointer { target, .. } if matches!(*target, C11Type::FuncPtr { .. }) => {
                *target
            }
            _ => {
                return Err(c11_error(
                    self.file,
                    callee.span(),
                    "E-C11-TYPE",
                    "type_check",
                    "called object is not a function or function pointer",
                ));
            }
        };
        let C11Type::FuncPtr {
            params,
            return_type,
        } = fptr_ty.clone()
        else {
            unreachable!("callee normalized to FuncPtr above");
        };
        if params.len() != args.len() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                "argument count does not match function pointer signature",
            ));
        }
        let fn_slot = self.alloc_slot(&fptr_ty, callee.span())?;
        self.emit(InstructionV2::StoreLocal(fn_slot));
        let mut arg_slots = Vec::with_capacity(args.len());
        for (arg, pty) in args.iter().zip(&params) {
            self.lower_expr_converted(arg, pty)?;
            let s = self.alloc_slot(pty, arg.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            arg_slots.push(s);
        }
        self.emit(InstructionV2::LoadLocal(fn_slot));
        for s in arg_slots {
            self.emit(InstructionV2::LoadLocal(s));
        }
        let func_ir = self.env.intern_ir(&fptr_ty);
        self.emit(InstructionV2::CallIndirectAt {
            func_ty: func_ir,
            source: self.span(span),
        });
        Ok(*return_type)
    }

    pub(super) fn infer_generic_ctrl_type(&self, expr: &Expr) -> C11Result<C11Type> {
        let raw = match expr {
            Expr::IntLit(t, _, _) | Expr::FloatLit(t, _, _, _) => t.clone(),
            Expr::BoolLit(..) => C11Type::Bool,
            Expr::Null(_) => C11Type::Pointer {
                target: Box::new(C11Type::Void),
                quals: Qualifiers::default(),
            },
            Expr::Nullptr(_) => C11Type::Nullptr,
            Expr::StringLit(..) => C11Type::Pointer {
                target: Box::new(C11Type::Char),
                quals: Qualifiers::default(),
            },
            Expr::SizeofType(..) | Expr::SizeofValue(..) | Expr::AlignofType(..) => C11Type::ULong,
            Expr::Cast(t, _, _) | Expr::CompoundLiteral(t, _, _) => t.clone(),
            Expr::Var(name, _) => {
                if let Some(loc) = self.find_local(name) {
                    loc.ty
                } else if let Some((t, _)) = self
                    .env
                    .enum_consts
                    .get(name)
                    .or_else(|| self.env.constexpr_vals.get(name))
                {
                    t.clone()
                } else if let Some(sig) = self.visible.get(name) {
                    C11Type::FuncPtr {
                        params: sig.params.clone(),
                        return_type: Box::new(sig.return_type.clone()),
                    }
                } else {
                    C11Type::Int
                }
            }
            Expr::AddrOf(inner, _) => {
                let it = self.infer_generic_ctrl_type(inner)?;
                C11Type::Pointer {
                    target: Box::new(it),
                    quals: Qualifiers::default(),
                }
            }
            Expr::Deref(inner, _) => match self.infer_generic_ctrl_type(inner)? {
                C11Type::Pointer { target, .. } | C11Type::Array(target, _) => *target,
                _ => C11Type::Int,
            },
            Expr::Index(base, _, _) => match self.infer_generic_ctrl_type(base)? {
                C11Type::Pointer { target, .. }
                | C11Type::Array(target, _)
                | C11Type::Vla(target) => *target,
                _ => C11Type::Int,
            },
            Expr::Field(base, fname, _) => match self.infer_generic_ctrl_type(base)? {
                C11Type::Struct(sid) => self
                    .env
                    .resolve_member_path(false, sid, fname)
                    .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                    .unwrap_or(C11Type::Int),
                C11Type::Union(uid) => self
                    .env
                    .resolve_member_path(true, uid, fname)
                    .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                    .unwrap_or(C11Type::Int),
                _ => C11Type::Int,
            },
            Expr::Arrow(base, fname, _) => match self.infer_generic_ctrl_type(base)? {
                C11Type::Pointer { target, .. } => match *target {
                    C11Type::Struct(sid) => self.env.structs[sid]
                        .flex_member
                        .as_ref()
                        .filter(|(n, _, _)| n == fname)
                        .map(|(_, elem_ty, _)| C11Type::Pointer {
                            target: Box::new(elem_ty.clone()),
                            quals: Qualifiers::default(),
                        })
                        .or_else(|| {
                            self.env
                                .resolve_member_path(false, sid, fname)
                                .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                        })
                        .unwrap_or(C11Type::Int),
                    C11Type::Union(uid) => self
                        .env
                        .resolve_member_path(true, uid, fname)
                        .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                        .unwrap_or(C11Type::Int),
                    _ => C11Type::Int,
                },
                _ => C11Type::Int,
            },
            Expr::Call(callee, _, _) => {
                if let Expr::Var(name, _) = callee.as_ref() {
                    self.visible
                        .get(name)
                        .map(|s| s.return_type.clone())
                        .unwrap_or(C11Type::Int)
                } else {
                    C11Type::Int
                }
            }
            Expr::Unary(UnaryOp::Not, _, _) => C11Type::Int,
            Expr::Unary(_, inner, _) => self.infer_generic_ctrl_type(inner)?,
            Expr::Binary(op, l, r, _) => {
                if matches!(
                    op,
                    BinOp::Eq
                        | BinOp::Ne
                        | BinOp::Lt
                        | BinOp::Le
                        | BinOp::Gt
                        | BinOp::Ge
                        | BinOp::And
                        | BinOp::Or
                ) {
                    C11Type::Int
                } else {
                    let lt = self.infer_generic_ctrl_type(l)?;
                    let rt = self.infer_generic_ctrl_type(r)?;
                    C11Type::usual_arith_conv(&lt, &rt, self.env)
                }
            }
            Expr::Ternary(_, y, n, _) => {
                let yt = self.infer_generic_ctrl_type(y)?;
                let nt = self.infer_generic_ctrl_type(n)?;
                if yt.is_arithmetic() && nt.is_arithmetic() {
                    C11Type::usual_arith_conv(&yt, &nt, self.env)
                } else {
                    yt
                }
            }
            Expr::Comma(_, r, _) => self.infer_generic_ctrl_type(r)?,
            Expr::PostIncDec(inner, _, _) | Expr::Assign(inner, _, _, _) => {
                self.infer_generic_ctrl_type(inner)?
            }
            Expr::Generic { .. } => C11Type::Int,
        };
        // C11 §6.5.1.1p2: array-to-pointer decay + strip top-level pointer target const
        Ok(match raw {
            C11Type::Array(elem, _) | C11Type::Vla(elem) => C11Type::Pointer {
                target: elem,
                quals: Qualifiers::default(),
            },
            other => other,
        })
    }
}
