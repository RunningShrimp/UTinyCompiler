//! Variadic stdio shim dispatch (N-15): printf/sprintf/sscanf/fprintf are
//! lowered to fixed-arity `utiny_*` VM helpers, since IR v2 cannot express
//! varargs (ABI-CC-07); the FILE* stream argument is dropped (VM exposes a
//! single diagnostics stream).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_variadic_stdio_call(
        &mut self,
        name: &str,
        sig: &Signature,
        nspan: &Range<usize>,
        span: &Range<usize>,
        args: &[Expr],
        from_block_decl: bool,
    ) -> C11Result<C11Type> {
        let target_name = if name == "sscanf" && args.len() == 3 {
            let double_ptr = self.expr_static_ty(&args[2]).is_some_and(|t| {
                matches!(
                    t.strip_aligned(),
                    C11Type::Pointer { target, .. }
                        if matches!(target.strip_aligned(), C11Type::Double)
                )
            });
            if !double_ptr {
                return self.lower_variadic_call(sig, nspan, span, args, from_block_decl);
            }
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
                        if !self.stdio_arg_is_string(&args[1]) {
                            return self.lower_variadic_call(
                                sig,
                                nspan,
                                span,
                                args,
                                from_block_decl,
                            );
                        }
                        "utiny_printf_s"
                    } else if self.stdio_arg_is_integer(&args[1]) {
                        "utiny_printf_i"
                    } else if self.stdio_arg_is_arith(&args[1]) {
                        "utiny_printf_d"
                    } else {
                        return self.lower_variadic_call(sig, nspan, span, args, from_block_decl);
                    }
                }
                _ => {
                    return self.lower_variadic_call(sig, nspan, span, args, from_block_decl);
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
                        if !self.stdio_arg_is_string(&rest[1]) {
                            return self.lower_variadic_call(
                                sig,
                                nspan,
                                span,
                                args,
                                from_block_decl,
                            );
                        }
                        "utiny_printf_s"
                    } else if self.stdio_arg_is_integer(&rest[1]) {
                        "utiny_printf_i"
                    } else if self.stdio_arg_is_arith(&rest[1]) {
                        "utiny_printf_d"
                    } else {
                        return self.lower_variadic_call(sig, nspan, span, args, from_block_decl);
                    }
                }
                _ => {
                    return self.lower_variadic_call(sig, nspan, span, args, from_block_decl);
                }
            }
        } else if name == "sprintf" {
            match args.len() {
                2 => "utiny_sprintf_0",
                3 => {
                    // Inspect the format string's conversion specifier (not
                    // literal letters like "value=%d") to pick the helper.
                    let is_float_fmt = matches!(
                        &args[1],
                        Expr::StringLit(bytes, _) if fmt_has_float_spec(bytes)
                    );
                    if is_float_fmt && self.stdio_arg_is_arith(&args[2]) {
                        "utiny_sprintf_d"
                    } else if !is_float_fmt && self.stdio_arg_is_integer(&args[2]) {
                        "utiny_sprintf_i"
                    } else {
                        return self.lower_variadic_call(sig, nspan, span, args, from_block_decl);
                    }
                }
                5 if args[2..5].iter().all(|a| self.stdio_arg_is_integer(a)) => "utiny_sprintf_iii",
                _ => {
                    return self.lower_variadic_call(sig, nspan, span, args, from_block_decl);
                }
            }
        } else {
            return self.lower_variadic_call(sig, nspan, span, args, from_block_decl);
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

    fn stdio_arg_is_integer(&mut self, arg: &Expr) -> bool {
        self.expr_static_ty(arg).is_some_and(|t| t.is_integer())
    }

    fn stdio_arg_is_arith(&mut self, arg: &Expr) -> bool {
        self.expr_static_ty(arg).is_some_and(|t| t.is_arithmetic())
    }

    fn stdio_arg_is_string(&mut self, arg: &Expr) -> bool {
        self.expr_static_ty(arg).is_some_and(|t| {
            matches!(
                t.strip_aligned(),
                C11Type::Pointer { .. } | C11Type::Array(..)
            )
        })
    }
}

/// True when the format literal contains a float conversion specifier
/// (`%[flags][width][.precision][length]f/F/e/E/g/G`). `%%` and literal
/// letters such as the `e` of `"value=%d"` do not count.
fn fmt_has_float_spec(fmt: &[u8]) -> bool {
    let mut i = 0;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            i += 1;
            continue;
        }
        i += 1;
        if i < fmt.len() && fmt[i] == b'%' {
            i += 1;
            continue;
        }
        while i < fmt.len() && matches!(fmt[i], b'-' | b'+' | b' ' | b'#' | b'0') {
            i += 1;
        }
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            i += 1;
        }
        if i < fmt.len() && fmt[i] == b'.' {
            i += 1;
            while i < fmt.len() && fmt[i].is_ascii_digit() {
                i += 1;
            }
        }
        while i < fmt.len() && matches!(fmt[i], b'l' | b'L' | b'h' | b'z' | b'j' | b't') {
            i += 1;
        }
        if i < fmt.len() {
            if matches!(fmt[i], b'f' | b'F' | b'e' | b'E' | b'g' | b'G') {
                return true;
            }
            i += 1;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::fmt_has_float_spec;

    #[test]
    fn detects_float_conversion_specifiers_only() {
        assert!(fmt_has_float_spec(b"%f"));
        assert!(fmt_has_float_spec(b"|prec=%.2f"));
        assert!(fmt_has_float_spec(b"wide=%1.15g"));
        assert!(fmt_has_float_spec(b"%+.2E"));
        assert!(fmt_has_float_spec(b"%lf"));
        assert!(!fmt_has_float_spec(b"value=%d"));
        assert!(!fmt_has_float_spec(b"hello"));
        assert!(!fmt_has_float_spec(b"100%% f"));
    }
}
