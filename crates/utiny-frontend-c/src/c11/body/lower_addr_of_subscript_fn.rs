//! r19-c1j2: address-of subscript on an array-typed value base (`fs().arr[i]`,
//! `(arr, arr)[i]`, `(cond ? arr : brr)[i]`).

use super::*;
use utiny_ir::v2::types::TypeId;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Whether `base` lowers to an array value, so `&base[idx]` must take the
    /// value path. Decided without emitting: lvalue array shapes stay on the
    /// address path in `lower_addr_of`.
    pub(super) fn index_base_is_array_value(&mut self, base: &Expr) -> C11Result<bool> {
        Ok(match base {
            Expr::Comma(_, r, _) => self.index_base_is_array_value(r)?,
            Expr::Ternary(_, yes, no, _) => {
                self.array_value_static_ty(yes)?.is_some()
                    || self.array_value_static_ty(no)?.is_some()
            }
            _ => self.array_value_static_ty(base)?.is_some(),
        })
    }

    fn index_type_error(&self, base: &Expr) -> Box<Diagnostic> {
        c11_error(
            self.file,
            base.span(),
            "E-TYPE-INDEX",
            "type_check",
            "cannot take address of non-addressable subscript",
        )
    }

    /// The array type an expression lowers to as a value, structurally:
    /// comma and ternary keep an array result only when the selected arms do
    /// (matching `lower_ternary_branches`' compatibility rule); compound and
    /// string literals lower to element pointers and are not array values.
    fn array_value_static_ty(&mut self, expr: &Expr) -> C11Result<Option<(C11Type, u64)>> {
        Ok(match expr {
            Expr::Comma(_, r, _) => self.array_value_static_ty(r)?,
            Expr::Ternary(_, yes, no, _) => {
                let Some((ye, yl)) = self.array_value_static_ty(yes)? else {
                    return Ok(None);
                };
                let Some((ne, nl)) = self.array_value_static_ty(no)? else {
                    return Ok(None);
                };
                let ya = C11Type::Array(Box::new(ye.clone()), yl);
                let na = C11Type::Array(Box::new(ne), nl);
                if c11_types_compatible(&ya, &na, self.env) {
                    Some((ye, yl))
                } else {
                    None
                }
            }
            Expr::CompoundLiteral(..) | Expr::StringLit(..) | Expr::WideStringLit(..) => None,
            _ => match self.expr_static_ty(expr) {
                Some(ref ty) => match ty.strip_aligned() {
                    C11Type::Array(elem, len) => Some(((**elem).clone(), *len)),
                    _ => None,
                },
                None => None,
            },
        })
    }

    /// A ternary arm of array type becomes `&arm[0]` (array-to-pointer decay
    /// of the original storage); any other arm stays as written.
    fn decay_ternary_array_branch(&mut self, expr: &Expr) -> C11Result<Expr> {
        if self.array_value_static_ty(expr)?.is_none() {
            return Ok(expr.clone());
        }
        let span = expr.span();
        let zero = Expr::IntLit(C11Type::Int, 0, span.clone());
        Ok(Expr::AddrOf(
            Box::new(Expr::Index(
                Box::new(expr.clone()),
                Box::new(zero),
                span.clone(),
            )),
            span,
        ))
    }

    /// Lowers `base` to the element pointer for `&base[idx]` when `base` is
    /// an array-typed value; the shared tail in `lower_addr_of` then applies
    /// the subscript. Emits the base pointer and returns its C and IR type.
    pub(super) fn lower_array_value_subscript_addr(
        &mut self,
        base: &Expr,
        idx_expr: &Expr,
    ) -> C11Result<(C11Type, TypeId)> {
        match base {
            Expr::Comma(l, r, _) => {
                let lty = self.lower_expr(l)?;
                if lty != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
                if !self.index_base_is_array_value(r)? {
                    return Err(self.index_type_error(base));
                }
                self.lower_array_value_subscript_addr(r, idx_expr)
            }
            Expr::Ternary(cond, yes, no, span) => {
                if let Some((elem, len)) = self.array_value_static_ty(base)? {
                    self.check_array_subscript_bounds(base, idx_expr, len)?;
                    self.reject_i128_elem_ptr(&elem, &idx_expr.span())?;
                }
                let yes_decay = self.decay_ternary_array_branch(yes)?;
                let no_decay = self.decay_ternary_array_branch(no)?;
                let synth = Expr::Ternary(
                    cond.clone(),
                    Box::new(yes_decay),
                    Box::new(no_decay),
                    span.clone(),
                );
                let pty = self.lower_expr(&synth)?;
                let C11Type::Pointer { .. } = pty else {
                    return Err(self.index_type_error(base));
                };
                let pir = self.env.intern_ir(&pty);
                Ok((pty, pir))
            }
            _ => {
                if matches!(
                    base,
                    Expr::Var(..)
                        | Expr::Field(..)
                        | Expr::Arrow(..)
                        | Expr::Index(..)
                        | Expr::Deref(..)
                        | Expr::Generic { .. }
                ) && self.asm_input_lvalue(base)?
                {
                    let espan = base.span();
                    let addr_ty = self.lower_addr_of(base, &espan)?;
                    let C11Type::Pointer { ref target, quals } = addr_ty else {
                        return Err(self.index_type_error(base));
                    };
                    let C11Type::Array(elem, len) = target.strip_aligned() else {
                        return Err(self.index_type_error(base));
                    };
                    let elem = (**elem).clone();
                    self.check_array_subscript_bounds(base, idx_expr, *len)?;
                    self.reject_i128_elem_ptr(&elem, &idx_expr.span())?;
                    let elem_ptr_ty = C11Type::Pointer {
                        target: Box::new(elem),
                        quals,
                    };
                    let addr_ir = self.env.intern_ir(&addr_ty);
                    let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                    self.emit(InstructionV2::CastAt {
                        from: addr_ir,
                        to: elem_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(&espan),
                    });
                    return Ok((elem_ptr_ty, elem_ptr_ir));
                }
                let bty = self.lower_expr(base)?;
                match bty {
                    C11Type::Array(elem, len) => {
                        self.check_array_subscript_bounds(base, idx_expr, len)?;
                        self.reject_i128_elem_ptr(&elem, &idx_expr.span())?;
                        let elem_ptr_ty = C11Type::Pointer {
                            target: elem.clone(),
                            quals: Qualifiers::default(),
                        };
                        let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                        let arr_ir = self.env.intern_ir(&C11Type::Array(elem, len));
                        self.emit(InstructionV2::CastAt {
                            from: arr_ir,
                            to: elem_ptr_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(&base.span()),
                        });
                        Ok((elem_ptr_ty, elem_ptr_ir))
                    }
                    C11Type::Pointer { target, quals } => {
                        let target = match *target {
                            C11Type::IncompleteArray(elem) => elem,
                            other => Box::new(other),
                        };
                        let pty = C11Type::Pointer { target, quals };
                        let pir = self.env.intern_ir(&pty);
                        Ok((pty, pir))
                    }
                    C11Type::Vla(elem) => {
                        let pty = C11Type::Pointer {
                            target: elem,
                            quals: Qualifiers::default(),
                        };
                        let pir = self.env.intern_ir(&pty);
                        Ok((pty, pir))
                    }
                    _ => Err(self.index_type_error(base)),
                }
            }
        }
    }
}
