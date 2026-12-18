//! Variadic stdio shim dispatch (N-15): printf/sprintf/sscanf/fprintf are
//! lowered to fixed-arity `utiny_*` VM helpers, since IR v2 cannot express
//! varargs (ABI-CC-07); the FILE* stream argument is dropped (VM exposes a
//! single diagnostics stream).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_variadic_stdio_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let target_name = if name == "sscanf" && args.len() == 3 {
            "utiny_sscanf_d"
        } else if name == "printf" {
            match args.len() {
                1 => "utiny_printf_0",
                2 => {
                    let is_str_fmt = matches!(
                        &args[0],
                        Expr::StringLit(bytes, _) if bytes.windows(2).any(|w| w == b"%s")
                    );
                    if is_str_fmt {
                        "utiny_printf_s"
                    } else {
                        "utiny_printf_i"
                    }
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "unsupported variadic printf argument count",
                    ));
                }
            }
        } else if name == "fprintf" {
            // N-15 (C11 7.21.6.1): fprintf(stream, fmt, ...) — VM exposes a single
            // diagnostics stream, so the FILE* argument is dropped and the rest is
            // forwarded through the same fixed-arity printf shims.
            let rest = if args.is_empty() {
                &args[..0]
            } else {
                &args[1..]
            };
            match rest.len() {
                1 => "utiny_printf_0",
                2 => {
                    let is_str_fmt = matches!(
                        &rest[0],
                        Expr::StringLit(bytes, _) if bytes.windows(2).any(|w| w == b"%s")
                    );
                    if is_str_fmt {
                        "utiny_printf_s"
                    } else {
                        "utiny_printf_i"
                    }
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "unsupported variadic fprintf argument count",
                    ));
                }
            }
        } else if name == "sprintf" {
            match args.len() {
                2 => "utiny_sprintf_0",
                3 => {
                    // Inspect format string literal to choose double vs integer helper
                    let is_float_fmt = matches!(
                        &args[1],
                        Expr::StringLit(bytes, _) if bytes.iter().any(|b| matches!(b, b'f' | b'g' | b'e' | b'G' | b'F' | b'E'))
                    );
                    if is_float_fmt {
                        "utiny_sprintf_d"
                    } else {
                        "utiny_sprintf_i"
                    }
                }
                5 => "utiny_sprintf_iii",
                _ => {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "unsupported variadic sprintf argument count",
                    ));
                }
            }
        } else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("unsupported variadic call to {name}"),
            ));
        };
        let target_sig: Signature = self
            .visible
            .get(target_name)
            .copied()
            .ok_or_else(|| {
                c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("virtual stdlib helper {target_name} is not declared"),
                )
            })?
            .clone();
        // fprintf drops the leading FILE* argument before forwarding to the shim.
        let call_args: &[Expr] = if name == "fprintf" && !args.is_empty() {
            &args[1..]
        } else {
            args
        };
        self.lower_call_args(call_args, &target_sig.params)?;
        if let Some(&fidx) = self.symbols.indices.get(target_name) {
            self.emit(InstructionV2::CallDirect { function: fidx });
        } else if let Some(&imp_idx) = self.symbols.extern_imports.and_then(|m| m.get(target_name))
        {
            self.emit(InstructionV2::CallExtern {
                import_idx: imp_idx,
            });
        }
        Ok(target_sig.return_type)
    }
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// W5-Q (AC-STD-NATIVE-20, 2026-12-18): a variadic stdio-shim name in a
    /// freestanding (`stdlib=false`) TU is an ordinary declared function: the
    /// declared fixed parameters type the leading arguments, a variadic tail
    /// keeps the natural argument types, and the call binds like any external
    /// function (TU definition first, file-scope prototype import otherwise).
    pub(super) fn lower_freestanding_variadic_call(
        &mut self,
        name: &str,
        params: &[C11Type],
        return_type: C11Type,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if args.len() < params.len() {
            let mut err = c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                "argument count does not match function declaration",
            );
            err.expected = Some(Box::new(params.len().into()));
            err.actual = Some(Box::new(args.len().into()));
            return Err(err);
        }
        if args.len() > params.len() {
            // W5-Q (AC-STD-NATIVE-20): IR v2 cannot carry arguments past the
            // declared fixed parameters (ABI-CC-07). Reject BEFORE lowering
            // any argument: a mid-statement error would otherwise leave
            // half-emitted operands on the live stack and recovery would
            // keep verifier-rejected IR (observed as E-IR-TYPE on ww20).
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-ABI-VARARGS-UNSUPPORTED",
                "link",
                "variadic function: IR v2 cannot express varargs (ABI-CC-07); a freestanding call must match the declared fixed parameters",
            ));
        }
        let fixed = &args[..params.len()];
        self.lower_call_args(fixed, params)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.call(self.file, span, self.function, name);
        }
        if let Some(&fidx) = self.symbols.indices.get(name) {
            self.emit(InstructionV2::CallDirect { function: fidx });
        } else if let Some(&import_idx) = self.symbols.extern_imports.and_then(|m| m.get(name)) {
            self.emit(InstructionV2::CallExtern { import_idx });
        } else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-UNDEFINED-FUNCTION",
                "type_check",
                format!("function {name} has no definition"),
            ));
        }
        Ok(return_type)
    }
}
