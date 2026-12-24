use super::*;
use crate::c11::{CStandardMode, reject_reserved_init_name};

impl<'a> BodyLowerer<'a, '_, '_> {
    /// c11-native/0.5 kernel builtins (include/linux/compiler.h):
    pub(super) fn lower_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if let Expr::Var(name, nspan) = callee {
            if self.find_local(name).is_none() {
                reject_reserved_init_name(self.file, name, nspan.clone())?;
                // W13-A (VA-1 D): `__builtin_va_start` / `__builtin_va_end` /
                // `__builtin_va_copy` in every C mode.
                if matches!(
                    name.as_str(),
                    "__builtin_va_start" | "__builtin_va_end" | "__builtin_va_copy"
                ) {
                    return self.lower_va_builtin(name, args, span);
                }
                if self.env.mode == CStandardMode::C11Native
                    && matches!(
                        name.as_str(),
                        "__builtin_frame_address"
                            | "__builtin_return_address"
                            | "__builtin_extract_return_addr"
                            | "__builtin_prefetch"
                    )
                {
                    return self.lower_addr_builtin(name, args, span);
                }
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
                if self.env.mode == CStandardMode::C11Native
                    && matches!(name.as_str(), "__builtin_expect" | "__builtin_unreachable")
                {
                    return self.lower_branch_hint_builtin(name, args, span);
                }
                if self.env.mode == CStandardMode::C11Native
                    && matches!(
                        name.as_str(),
                        "__builtin_bswap16" | "__builtin_bswap32" | "__builtin_bswap64"
                    )
                {
                    return self.lower_bswap_builtin(name, args, span);
                }
                if self.env.mode == CStandardMode::C11Native
                    && matches!(
                        name.as_str(),
                        "__builtin_add_overflow"
                            | "__builtin_sub_overflow"
                            | "__builtin_mul_overflow"
                    )
                {
                    return self.lower_overflow_builtin(name, args, span);
                }
                let mut from_block_decl = false;
                let block_sig;
                let sig = match self.visible.get(name.as_str()) {
                    Some(s) => s,
                    None => match self.lookup_block_fn(name) {
                        Some(s) => {
                            from_block_decl = true;
                            block_sig = s;
                            &block_sig
                        }
                        None => {
                            // K-11 (2026-12-18): the GNU bit-count family
                            // (`clz/ctz/ffs/popcount/parity/clrsb{,_l,_ll}`,
                            // `abs`) with a non-constant operand lowers to
                            // branchless SWAR integer arithmetic in the live
                            // flow — exactly what clang accepts and computes
                            // (see `lower_bitops_fn.rs`).
                            if self.env.mode == CStandardMode::C11Native
                                && matches!(
                                    name.as_str(),
                                    "__builtin_clz"
                                        | "__builtin_clzl"
                                        | "__builtin_clzll"
                                        | "__builtin_ctz"
                                        | "__builtin_ctzl"
                                        | "__builtin_ctzll"
                                        | "__builtin_ffs"
                                        | "__builtin_ffsl"
                                        | "__builtin_ffsll"
                                        | "__builtin_popcount"
                                        | "__builtin_popcountl"
                                        | "__builtin_popcountll"
                                        | "__builtin_parity"
                                        | "__builtin_parityl"
                                        | "__builtin_parityll"
                                        | "__builtin_clrsb"
                                        | "__builtin_clrsbl"
                                        | "__builtin_clrsbll"
                                        | "__builtin_abs"
                                )
                            {
                                return self.lower_bitops_builtin(name, args, span);
                            }
                            if self.env.mode == CStandardMode::C11Native
                                && matches!(
                                    name.as_str(),
                                    "__builtin_memset"
                                        | "__builtin_memcpy"
                                        | "__builtin_memmove"
                                        | "__builtin_memcmp"
                                        | "__builtin_strlen"
                                        | "__builtin_strcmp"
                                )
                            {
                                return self.lower_mem_builtin(name, args, span);
                            }
                            return Err(c11_error(
                                self.file,
                                nspan.clone(),
                                "E-C11-DECLARATION",
                                "type_check",
                                format!("function {name} is not declared at this point"),
                            ));
                        }
                    },
                };
                if sig.is_variadic
                    && matches!(name.as_str(), "printf" | "sprintf" | "sscanf" | "fprintf")
                {
                    if self.env.stdlib {
                        return self.lower_variadic_stdio_call(
                            name,
                            sig,
                            nspan,
                            span,
                            args,
                            from_block_decl,
                        );
                    }
                    // W5-Q (AC-STD-NATIVE-20): freestanding (`stdlib=false`) has no
                    // virtual stdio surface — the name is an ordinary TU-declared
                    // function and keeps its own declaration. W12-A: a tail is a
                    // variadic tail like any other variadic call; a call with no
                    // tail is an ordinary fixed-arity call and falls through.
                    if args.len() > sig.params.len() {
                        return self.lower_variadic_call(sig, nspan, span, args, from_block_decl);
                    }
                }
                if sig.is_variadic && args.len() > sig.params.len() {
                    return self.lower_variadic_call(sig, nspan, span, args, from_block_decl);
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
                if from_block_decl {
                    // K-14: a block-scope `extern` function follows the
                    // file-scope path (C11 6.2.2p5): a TU definition wins via
                    // the `indices` branch above, otherwise the call is an
                    // external import. The import table cannot grow
                    // mid-descent, so the index is a placeholder past the
                    // pre-collected candidates; the real imports are appended
                    // in declaration order when body descent ends (see
                    // `append_block_extern_imports`) and the link stage
                    // reports `E-LINK-UNRESOLVED-SYMBOL` for unresolved ones,
                    // exactly like a file-scope prototype.
                    if let (Some(slot), Some(import_map)) = (
                        self.env.block_extern_fns.get(name).map(|(slot, _)| *slot),
                        self.symbols.extern_imports,
                    ) {
                        let import_idx = import_map.len() + slot;
                        self.lower_call_args(args, &sig.params)?;
                        if let Some(facts) = self.facts.as_deref_mut() {
                            facts.call(self.file, nspan, self.function, name);
                        }
                        self.emit(InstructionV2::CallExtern { import_idx });
                        return Ok(sig.return_type.clone());
                    }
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
            is_variadic,
        } = fptr_ty.clone()
        else {
            unreachable!("callee normalized to FuncPtr above");
        };
        if is_variadic && args.len() > params.len() {
            return self.lower_variadic_indirect_call(
                callee,
                &fptr_ty,
                &params,
                &return_type,
                args,
                span,
            );
        }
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
}
