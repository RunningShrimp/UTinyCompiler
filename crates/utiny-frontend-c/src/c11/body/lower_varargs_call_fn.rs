//! W12-A (ABI-CC-07; the user ruled on 2026-12-19 that variadic calls and
//! definitions are supported): the call side. The declared fixed parameters
//! type the leading arguments exactly as in any call; every argument past
//! them is a variadic tail operand and receives the C11 6.5.2.2p7 default
//! argument promotions. An aggregate has no defined variadic ABI here, so
//! it is rejected before any argument is lowered: a mid-statement error
//! would otherwise leave half-emitted operands on the live stack and
//! recovery would keep verifier-rejected IR (the W5-Q lesson).

use super::*;

/// C11 6.5.2.2p7: an integer type of rank below `int` promotes and `float`
/// becomes `double`; every other type is unchanged after the lvalue
/// conversion (6.3.2.1p2-p3) that turns an array into a pointer.
pub(crate) fn default_argument_promotion(ty: &C11Type, env: &C11TypeEnv) -> C11Type {
    let base = env.unwrap_enum(ty.strip_aligned()).clone();
    if base == C11Type::Float {
        return C11Type::Double;
    }
    base.integer_promotion(env)
}

/// The type a tail argument delivers to the call: its static type after the
/// lvalue conversion and the default argument promotion.
fn tail_operand_ty(ty: &C11Type, env: &C11TypeEnv) -> C11Type {
    let decayed = match ty.strip_aligned() {
        C11Type::Array(elem, _) | C11Type::IncompleteArray(elem) | C11Type::Vla(elem) => {
            C11Type::Pointer {
                target: Box::new((**elem).clone()),
                quals: Qualifiers::default(),
            }
        }
        other => other.clone(),
    };
    default_argument_promotion(&decayed, env)
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers the arguments of a variadic call: the leading `params.len()`
    /// against the declared fixed parameter types, the rest as promoted tail
    /// operands (the last one on top). Returns the tail length.
    pub(super) fn lower_variadic_args(
        &mut self,
        name: &str,
        params: &[C11Type],
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<u32> {
        if args.len() < params.len() {
            return self.call_arity_error(name, params, args, span);
        }
        let tail = &args[params.len()..];
        // Reject before lowering anything: a tail argument of statically
        // known type must be a scalar or a pointer.
        for (offset, arg) in tail.iter().enumerate() {
            if let Some(ty) = self.expr_static_ty(arg) {
                if !ty.is_poisoned() {
                    let delivered = tail_operand_ty(&ty, self.env);
                    if !delivered.is_scalar() {
                        return self.variadic_argument_error(
                            name,
                            params.len() + offset + 1,
                            &delivered,
                            &arg.span(),
                        );
                    }
                }
            }
        }
        // The spill rule of the fixed-arity call covers the whole argument
        // list: when a later argument can branch, every argument is lowered
        // into a slot first and the operands are reloaded in order once all
        // of them exist.
        if self.current.is_some() && args.iter().skip(1).any(Expr::can_branch) {
            let mut slots = Vec::with_capacity(args.len());
            for (index, arg) in args.iter().enumerate() {
                let slot_ty = if index < params.len() {
                    self.lower_expr_converted(arg, &params[index])?;
                    params[index].clone()
                } else {
                    self.lower_tail_arg(name, arg, index + 1)?
                };
                let slot = self.alloc_slot(&slot_ty, arg.span())?;
                self.emit(InstructionV2::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(InstructionV2::LoadLocal(slot));
            }
            return Ok(tail.len() as u32);
        }
        self.lower_call_args(&args[..params.len()], params)?;
        for (offset, arg) in tail.iter().enumerate() {
            self.lower_tail_arg(name, arg, params.len() + offset + 1)?;
        }
        Ok(tail.len() as u32)
    }

    /// Lowers one tail argument and returns the type it delivers (the
    /// promoted type of the operand that now sits on the operand stack).
    fn lower_tail_arg(&mut self, name: &str, arg: &Expr, position: usize) -> C11Result<C11Type> {
        if let Some(ty) = self.expr_static_ty(arg) {
            // Array lvalues (e.g. `d->name` through a const pointer) carry
            // qualifiers in the decayed pointer, which the static Array type
            // cannot represent; lower the expression to get the qualified
            // pointer before promotion (r14 card 14).
            let decays = matches!(
                ty.strip_aligned(),
                C11Type::Array(..) | C11Type::IncompleteArray(..) | C11Type::Vla(..)
            );
            if !ty.is_poisoned() && !decays {
                let delivered = tail_operand_ty(&ty, self.env);
                self.lower_expr_converted(arg, &delivered)?;
                return Ok(delivered);
            }
        }
        // A statically unknown type (a call result) is checked once the
        // operand exists.
        let actual = self.lower_expr_decayed(arg)?;
        if !actual.is_scalar() && !actual.is_poisoned() {
            return self.variadic_argument_error(name, position, &actual, &arg.span());
        }
        let promoted = default_argument_promotion(&actual, self.env);
        self.emit_implicit_convert(&actual, &promoted, &arg.span())?;
        Ok(promoted)
    }

    /// A call of the variadic function `sig`: the fixed parameters and the
    /// promoted tail, bound like the fixed-arity call it replaces (TU
    /// definition, import, block-scope `extern` placeholder).
    pub(super) fn lower_variadic_call(
        &mut self,
        sig: &Signature,
        nspan: &Range<usize>,
        span: &Range<usize>,
        args: &[Expr],
        from_block_decl: bool,
    ) -> C11Result<C11Type> {
        let name = sig.name.as_str();
        let tail = self.lower_variadic_args(name, &sig.params, args, span)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.call(self.file, nspan, self.function, name);
        }
        if let Some(&function) = self.symbols.indices.get(name) {
            self.emit(InstructionV2::CallDirectVariadic { function, tail });
            return Ok(sig.return_type.clone());
        }
        if let Some(&import_idx) = self.symbols.extern_imports.and_then(|map| map.get(name)) {
            self.emit(InstructionV2::CallExternVariadic { import_idx, tail });
            return Ok(sig.return_type.clone());
        }
        if from_block_decl {
            // K-14: the block-scope `extern` placeholder index, as in the
            // fixed-arity path in `lower_call`.
            if let (Some(slot), Some(import_map)) = (
                self.env.block_extern_fns.get(name).map(|(slot, _)| *slot),
                self.symbols.extern_imports,
            ) {
                let import_idx = import_map.len() + slot;
                self.emit(InstructionV2::CallExternVariadic { import_idx, tail });
                return Ok(sig.return_type.clone());
            }
        }
        Err(c11_error(
            self.file,
            span.clone(),
            "E-C11-UNDEFINED-FUNCTION",
            "type_check",
            format!("function {name} has no definition"),
        ))
    }

    /// A call through a variadic function pointer: the callee sits below
    /// the fixed parameters and the promoted tail, the operand order of
    /// `CallIndirectVariadic`. Like the fixed-arity indirect call, every
    /// argument is evaluated into a slot first and the operands are loaded
    /// in call order at the end, so a branching argument cannot strand a
    /// value on the operand stack.
    pub(super) fn lower_variadic_indirect_call(
        &mut self,
        callee: &Expr,
        fptr_ty: &C11Type,
        params: &[C11Type],
        return_type: &C11Type,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if args.len() < params.len() {
            return self.call_arity_error("<function pointer>", params, args, span);
        }
        let name = match callee {
            Expr::Var(name, _) => name.clone(),
            _ => "<function pointer>".to_owned(),
        };
        // Reject an aggregate tail argument before anything is lowered.
        for (offset, arg) in args[params.len()..].iter().enumerate() {
            if let Some(ty) = self.expr_static_ty(arg) {
                if !ty.is_poisoned() {
                    let delivered = tail_operand_ty(&ty, self.env);
                    if !delivered.is_scalar() {
                        return self.variadic_argument_error(
                            &name,
                            params.len() + offset + 1,
                            &delivered,
                            &arg.span(),
                        );
                    }
                }
            }
        }
        let fn_slot = self.alloc_slot(fptr_ty, callee.span())?;
        self.emit(InstructionV2::StoreLocal(fn_slot));
        let mut arg_slots = Vec::with_capacity(args.len());
        for (arg, pty) in args[..params.len()].iter().zip(params) {
            self.lower_expr_converted(arg, pty)?;
            let s = self.alloc_slot(pty, arg.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            arg_slots.push(s);
        }
        for (offset, arg) in args[params.len()..].iter().enumerate() {
            let delivered = self.lower_tail_arg(&name, arg, params.len() + offset + 1)?;
            let s = self.alloc_slot(&delivered, arg.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            arg_slots.push(s);
        }
        self.emit(InstructionV2::LoadLocal(fn_slot));
        for s in arg_slots {
            self.emit(InstructionV2::LoadLocal(s));
        }
        let func_ty = self.env.intern_ir(fptr_ty);
        self.emit(InstructionV2::CallIndirectVariadic {
            func_ty,
            tail: (args.len() - params.len()) as u32,
            source: self.span(span),
        });
        Ok(return_type.clone())
    }

    fn call_arity_error<T>(
        &self,
        name: &str,
        params: &[C11Type],
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<T> {
        let mut err = c11_error(
            self.file,
            span.clone(),
            "E-C11-CALL-TYPE",
            "type_check",
            "argument count does not match function declaration",
        );
        err.expected = Some(Box::new(params.len().into()));
        err.actual = Some(Box::new(args.len().into()));
        if let Some(sp) = self.symbols.spans.get(name) {
            err.related.push(RelatedSpan::new(
                sp.file.clone(),
                sp.start,
                sp.end,
                "function declared here",
            ));
        }
        Err(err)
    }

    /// The diagnostic keeps the registered `E-ABI-VARARGS-UNSUPPORTED`: an
    /// aggregate argument is a variadic shape utiny cannot lower, like a
    /// definition that consumes its tail. The message names the shape.
    fn variadic_argument_error<T>(
        &self,
        name: &str,
        position: usize,
        ty: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<T> {
        let mut err = c11_error(
            self.file,
            span.clone(),
            "E-ABI-VARARGS-UNSUPPORTED",
            "link",
            format!(
                "cannot pass argument {position} of variadic function '{name}': '{}' is not \
                 a scalar or a pointer (ABI-CC-07)",
                self.env.display_name(ty)
            ),
        );
        err.actual = Some(Box::new(self.env.display_name(ty).into()));
        err.help.push(
            "only promoted scalar and pointer arguments may follow the fixed parameters; \
             pass a pointer to the aggregate instead"
                .to_owned(),
        );
        Err(err)
    }
}
