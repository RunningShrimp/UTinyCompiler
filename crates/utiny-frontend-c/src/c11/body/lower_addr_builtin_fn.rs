//! r14 card 3: the GNU address builtins of the kernel headers:
//! `__builtin_frame_address(level)`, `__builtin_return_address(level)` and
//! `__builtin_prefetch(addr [, rw [, locality]])`.
//!
//! `frame_address` / `return_address` need an integer constant level (clang
//! rejects non-constants); they lower to `FrameAddr` / `ReturnAddr` IR
//! instructions, which c11-emit renders as the same clang builtins. Prefetch
//! is a hint with no observable effect: its arguments are lowered for their
//! side effects and dropped, so there is no IR instruction for it.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_addr_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        match name {
            "__builtin_prefetch" => self.lower_prefetch_builtin(args, span),
            "__builtin_frame_address" | "__builtin_return_address" => {
                self.lower_address_builtin(name, args, span)
            }
            "__builtin_extract_return_addr" => {
                if args.len() != 1 {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "`__builtin_extract_return_addr` takes exactly one argument",
                    ));
                }
                let ty = self.lower_expr_decayed(&args[0])?;
                if !ty.is_poisoned() && !matches!(ty, C11Type::Pointer { .. }) {
                    return Err(c11_error(
                        self.file,
                        args[0].span(),
                        "E-C11-TYPE",
                        "type_check",
                        "`__builtin_extract_return_addr` argument must be a pointer",
                    ));
                }
                Ok(ty)
            }
            _ => unreachable!("lower_call dispatches only the address builtins"),
        }
    }

    fn lower_address_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if args.len() != 1 {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("`{name}` takes exactly one argument"),
            ));
        }
        let Some(level) = args[0].const_int_value(self.env) else {
            return Err(c11_error(
                self.file,
                args[0].span(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("`{name}` requires a non-negative constant integer level"),
            ));
        };
        if !(0..=u32::MAX as i128).contains(&level) {
            return Err(c11_error(
                self.file,
                args[0].span(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("`{name}` level is out of range"),
            ));
        }
        let void_ptr = C11Type::Pointer {
            target: Box::new(C11Type::Void),
            quals: Qualifiers::default(),
        };
        let ptr_ty = self.env.intern_ir(&void_ptr);
        let source = self.span(span);
        if name == "__builtin_frame_address" {
            self.emit(InstructionV2::FrameAddr {
                ptr_ty,
                level: level as u32,
                source,
            });
        } else {
            self.emit(InstructionV2::ReturnAddr {
                ptr_ty,
                level: level as u32,
                source,
            });
        }
        Ok(void_ptr)
    }

    fn lower_prefetch_builtin(&mut self, args: &[Expr], span: &Range<usize>) -> C11Result<C11Type> {
        if args.is_empty() || args.len() > 3 {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                "`__builtin_prefetch` takes 1 to 3 arguments",
            ));
        }
        let aty = self.lower_expr_decayed(&args[0])?;
        if !aty.is_poisoned() {
            if !matches!(aty, C11Type::Pointer { .. }) {
                return Err(c11_error(
                    self.file,
                    args[0].span(),
                    "E-C11-TYPE",
                    "type_check",
                    "`__builtin_prefetch` address argument must be a pointer",
                ));
            }
            self.emit(InstructionV2::Drop);
        }
        for arg in args.iter().skip(1) {
            let ty = self.lower_expr_decayed(arg)?;
            if !ty.is_poisoned() {
                if !ty.is_integer() {
                    return Err(c11_error(
                        self.file,
                        arg.span(),
                        "E-C11-TYPE",
                        "type_check",
                        "`__builtin_prefetch` rw/locality arguments must be integers",
                    ));
                }
                self.emit(InstructionV2::Drop);
            }
        }
        Ok(C11Type::Void)
    }
}
