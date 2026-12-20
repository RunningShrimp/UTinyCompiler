//! W13-A (VA-1 D, ABI-CC-07): the C11 7.16 `va_list` builtins of variadic
//! function definitions. `__builtin_va_list` is an array of one synthetic
//! `struct __va_list_tag` (`c11_va_list_type.rs`), so a builtin's storage
//! argument is the decayed array or `&ap` / a `va_list *`; both lower to the
//! canonical storage pointer of `VaStart`/`VaEnd`/`VaCopy`/`VaArg`.
//! Arguments are checked before anything is lowered so a failing call cannot
//! strand an operand on the IR stack.

use super::*;
use utiny_ir::v2::types::TypeId;

impl<'a> BodyLowerer<'a, '_, '_> {
    fn va_list_tag(&self) -> Option<usize> {
        crate::c11::c11_va_list_type::tag_id(self.env)
    }

    fn va_list_canonical(&mut self, tag: usize) -> TypeId {
        let ptr = C11Type::Pointer {
            target: Box::new(C11Type::Struct(tag)),
            quals: Qualifiers::default(),
        };
        self.env.intern_ir(&ptr)
    }

    /// Whether `ty` is a `va_list` object (the array type), a pointer to its
    /// element or a pointer to the array (`&ap`, `va_list *`).
    fn va_list_arg_ok(&self, ty: &C11Type, tag: usize) -> bool {
        let tag_ty = C11Type::Struct(tag);
        match ty.strip_aligned() {
            C11Type::Array(elem, _) => **elem == tag_ty,
            C11Type::Pointer { target, .. } => match target.strip_aligned() {
                C11Type::Struct(id) => *id == tag,
                C11Type::Array(elem, _) => **elem == tag_ty,
                _ => false,
            },
            _ => false,
        }
    }

    fn va_list_arg_error<T>(&self, name: &str, ty: &C11Type, span: &Range<usize>) -> C11Result<T> {
        Err(c11_error(
            self.file,
            span.clone(),
            "E-C11-TYPE",
            "type_check",
            format!(
                "`{name}` expects a `va_list` object or a pointer to one, found `{}`",
                self.env.display_name(ty)
            ),
        ))
    }

    /// Rejects a non-va_list argument from its static type before any IR is
    /// emitted for the call.
    fn precheck_va_list_arg(
        &mut self,
        name: &str,
        ap: &Expr,
        tag: usize,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if let Some(ty) = self.expr_static_ty(ap) {
            if !ty.is_poisoned() && !self.va_list_arg_ok(&ty, tag) {
                return self.va_list_arg_error(name, &ty, span);
            }
        }
        Ok(())
    }

    /// Lowers `ap` to the canonical `struct __va_list_tag *` operand: an
    /// array lvalue decays through `lower_expr_decayed`, `&ap` / `va_list *`
    /// get the pointer-to-storage retype.
    fn lower_va_list_ptr(
        &mut self,
        name: &str,
        ap: &Expr,
        tag: usize,
        span: &Range<usize>,
    ) -> C11Result<TypeId> {
        let ty = self.lower_expr_decayed(ap)?;
        let canonical = self.va_list_canonical(tag);
        if ty.is_poisoned() {
            return Ok(canonical);
        }
        if !self.va_list_arg_ok(&ty, tag) {
            return self.va_list_arg_error(name, &ty, span);
        }
        let actual = self.env.intern_ir(&ty);
        if actual != canonical {
            self.emit(InstructionV2::CastAt {
                from: actual,
                to: canonical,
                mode: CastMode::PtrToPtr,
                source: self.span(span),
            });
        }
        Ok(canonical)
    }

    fn va_arity_error<T>(
        &self,
        name: &str,
        expected: usize,
        found: usize,
        span: &Range<usize>,
    ) -> C11Result<T> {
        let mut err = c11_error(
            self.file,
            span.clone(),
            "E-C11-CALL-TYPE",
            "type_check",
            format!("`{name}` takes exactly {expected} argument(s)"),
        );
        err.expected = Some(Box::new(expected.into()));
        err.actual = Some(Box::new(found.into()));
        Err(err)
    }

    fn va_missing_type<T>(&self, span: &Range<usize>) -> C11Result<T> {
        Err(c11_error(
            self.file,
            span.clone(),
            "E-C11-TYPE",
            "type_check",
            "`__builtin_va_list` is not available in this profile",
        ))
    }

    /// `__builtin_va_start`, `__builtin_va_end` and `__builtin_va_copy`
    /// (the `__builtin_va_arg` form is parsed into `Expr::VaArg`).
    pub(super) fn lower_va_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        match name {
            "__builtin_va_start" => self.lower_va_start(args, span),
            "__builtin_va_end" => self.lower_va_end(args, span),
            "__builtin_va_copy" => self.lower_va_copy(args, span),
            _ => Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-TYPE",
                "type_check",
                format!("unknown va_list builtin `{name}`"),
            )),
        }
    }

    /// `__builtin_va_start(ap, last)`: `last` names the rightmost named
    /// parameter (C11 7.16.1.4p1); clang rejects a call outside a variadic
    /// function definition, and so does this lowering.
    fn lower_va_start(&mut self, args: &[Expr], span: &Range<usize>) -> C11Result<C11Type> {
        if args.len() != 2 {
            return self.va_arity_error("__builtin_va_start", 2, args.len(), span);
        }
        let Some(tag) = self.va_list_tag() else {
            return self.va_missing_type(span);
        };
        if !self.function_is_variadic {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-TYPE",
                "type_check",
                "`__builtin_va_start` is only valid in a variadic function definition",
            ));
        }
        let Expr::Var(param_name, pspan) = &args[1] else {
            return Err(c11_error(
                self.file,
                args[1].span(),
                "E-C11-TYPE",
                "type_check",
                "the second argument of `__builtin_va_start` must be the last named parameter",
            ));
        };
        if self.find_local(param_name).is_none_or(|l| !l.is_param) {
            return Err(c11_error(
                self.file,
                pspan.clone(),
                "E-C11-TYPE",
                "type_check",
                format!(
                    "`{param_name}` is not a parameter of this function (the second argument of \
                     `__builtin_va_start` must name the last named parameter)"
                ),
            ));
        }
        // W13-A fix (RP17): the last named parameter is identified by its
        // signature index, not its slot (spilling an addressed parameter to a
        // stack cell moves its slot above every parameter slot).
        let last_param = match &self.variadic_last_param {
            Some((name, index)) if name == param_name => *index,
            _ => {
                return Err(c11_error(
                    self.file,
                    pspan.clone(),
                    "E-C11-TYPE",
                    "type_check",
                    format!("`{param_name}` is not the last named parameter of the function"),
                ));
            }
        };
        self.precheck_va_list_arg("__builtin_va_start", &args[0], tag, span)?;
        let ptr_ty = self.lower_va_list_ptr("__builtin_va_start", &args[0], tag, span)?;
        self.emit(InstructionV2::VaStart {
            ptr_ty,
            last_param,
            source: self.span(span),
        });
        Ok(C11Type::Void)
    }

    fn lower_va_end(&mut self, args: &[Expr], span: &Range<usize>) -> C11Result<C11Type> {
        if args.len() != 1 {
            return self.va_arity_error("__builtin_va_end", 1, args.len(), span);
        }
        let Some(tag) = self.va_list_tag() else {
            return self.va_missing_type(span);
        };
        self.precheck_va_list_arg("__builtin_va_end", &args[0], tag, span)?;
        let ptr_ty = self.lower_va_list_ptr("__builtin_va_end", &args[0], tag, span)?;
        self.emit(InstructionV2::VaEnd {
            ptr_ty,
            source: self.span(span),
        });
        Ok(C11Type::Void)
    }

    fn lower_va_copy(&mut self, args: &[Expr], span: &Range<usize>) -> C11Result<C11Type> {
        if args.len() != 2 {
            return self.va_arity_error("__builtin_va_copy", 2, args.len(), span);
        }
        let Some(tag) = self.va_list_tag() else {
            return self.va_missing_type(span);
        };
        self.precheck_va_list_arg("__builtin_va_copy", &args[0], tag, span)?;
        self.precheck_va_list_arg("__builtin_va_copy", &args[1], tag, span)?;
        // VaCopy pops destination then source: push the source first.
        self.lower_va_list_ptr("__builtin_va_copy", &args[1], tag, span)?;
        let ptr_ty = self.lower_va_list_ptr("__builtin_va_copy", &args[0], tag, span)?;
        self.emit(InstructionV2::VaCopy {
            ptr_ty,
            source: self.span(span),
        });
        Ok(C11Type::Void)
    }

    /// `__builtin_va_arg(ap, type-name)`: pops the storage pointer and pushes
    /// a value of the named type. Only a scalar or a pointer has a variadic
    /// ABI here; an aggregate is rejected by name before any lowering.
    pub(super) fn lower_va_arg_expr(
        &mut self,
        ap: &Expr,
        ty: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let ty = ty.strip_aligned().clone();
        if ty.is_poisoned() {
            return Ok(C11Type::Error);
        }
        let Some(tag) = self.va_list_tag() else {
            return self.va_missing_type(span);
        };
        let value_ty = self.env.unwrap_enum(&ty).clone();
        if !value_ty.is_scalar() {
            let mut err = c11_error(
                self.file,
                span.clone(),
                "E-ABI-VARARGS-UNSUPPORTED",
                "link",
                format!(
                    "cannot read a value of type `{}` with `__builtin_va_arg`: only a scalar or \
                     a pointer may be read from a va_list (ABI-CC-07)",
                    self.env.display_name(&ty)
                ),
            );
            err.help.push(
                "read a pointer to the aggregate instead; a by-value aggregate has no variadic \
                 ABI here"
                    .to_owned(),
            );
            return Err(err);
        }
        self.precheck_va_list_arg("__builtin_va_arg", ap, tag, span)?;
        let ptr_ty = self.lower_va_list_ptr("__builtin_va_arg", ap, tag, span)?;
        let ty_ir = self.env.intern_ir(&value_ty);
        self.emit(InstructionV2::VaArg {
            ptr_ty,
            ty: ty_ir,
            source: self.span(span),
        });
        Ok(ty)
    }
}
