//! r14 card 10: constant-condition ternaries and short-circuit logicals only
//! lower their selected arm; the unselected arm is still type-checked
//! against `const_dead` (strict runtime checks such as constant division by
//! zero are suppressed because it is provably never evaluated). Kernel
//! _calc_vm_trans expands nested constant ternaries whose dead arms contain
//! `((bit1)/(bit2))` = 0 divisors.
use super::expr_static_ty_fn::ternary_pointer_result_ty;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    fn ternary_branch_error(&self, span: &Range<usize>) -> Box<Diagnostic> {
        c11_error(
            self.file,
            span.clone(),
            "E-TYPE-OPERATOR",
            "type_check",
            "incompatible branches in ternary expression",
        )
    }

    pub(super) fn ternary_common_type(
        &self,
        y_ty: &C11Type,
        n_ty: &C11Type,
        yes_for_rules: &Expr,
        no_expr: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if *y_ty == C11Type::Void && *n_ty == C11Type::Void {
            Ok(C11Type::Void)
        } else if self.is_gnu_dialect() && (*y_ty == C11Type::Void || *n_ty == C11Type::Void) {
            // GNU conditional with one void arm (kernel `pgd_clear` macro
            // `cond ? native_pgd_clear(pgd) : 0`): used as a statement.
            Ok(C11Type::Void)
        } else if y_ty.is_arithmetic() && n_ty.is_arithmetic() {
            Ok(C11Type::usual_arith_conv(y_ty, n_ty, self.env))
        } else if c11_types_compatible(y_ty, n_ty, self.env) {
            Ok(y_ty.clone())
        } else if matches!(y_ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
            && self.is_null_ptr_const(no_expr)
        {
            // C11 6.5.15: a null pointer constant unifies with a pointer or
            // function-pointer branch.
            Ok(y_ty.clone())
        } else if matches!(n_ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
            && self.is_null_ptr_const(yes_for_rules)
        {
            Ok(n_ty.clone())
        } else if let Some(ptr_ty) = ternary_pointer_result_ty(y_ty, n_ty) {
            Ok(ptr_ty)
        } else if let (C11Type::Array(y_elem, _), C11Type::Array(n_elem, _)) = (y_ty, n_ty) {
            // C11 6.5.15: two compatible-element arrays decay to a pointer.
            if !c11_types_compatible(y_elem, n_elem, self.env) {
                return Err(self.ternary_branch_error(span));
            }
            Ok(C11Type::Pointer {
                target: y_elem.clone(),
                quals: Qualifiers::default(),
            })
        } else if matches!(y_ty, C11Type::Array(..)) && matches!(n_ty, C11Type::Pointer { .. }) {
            Ok(n_ty.clone())
        } else if matches!(n_ty, C11Type::Array(..)) && matches!(y_ty, C11Type::Pointer { .. }) {
            Ok(y_ty.clone())
        } else if let (
            C11Type::Pointer {
                target: t1,
                quals: q1,
            },
            C11Type::Pointer {
                target: t2,
                quals: q2,
            },
        ) = (y_ty, n_ty)
        {
            if c11_types_compatible(t1, t2, self.env) {
                Ok(C11Type::Pointer {
                    target: t1.clone(),
                    quals: Qualifiers {
                        is_const: q1.is_const || q2.is_const,
                        is_volatile: q1.is_volatile || q2.is_volatile,
                        is_restrict: q1.is_restrict || q2.is_restrict,
                        is_atomic: q1.is_atomic || q2.is_atomic,
                    },
                })
            } else {
                Err(self.ternary_branch_error(span))
            }
        } else {
            Err(self.ternary_branch_error(span))
        }
    }

    /// Runs `lower_expr` on an unselected branch for type checking only:
    /// instructions/blocks/slots are rolled back and runtime strict checks
    /// are suppressed through `const_dead`.
    pub(super) fn probe_dead_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        let saved_emit = self.emit_ir;
        let saved_blocks = self.blocks.len();
        let saved_current = self.current;
        let saved_slots = self.slot_alloc.clone();
        self.emit_ir = false;
        self.const_dead += 1;
        let res = self.lower_expr(expr);
        self.const_dead -= 1;
        self.emit_ir = saved_emit;
        self.blocks.truncate(saved_blocks);
        self.current = saved_current;
        self.slot_alloc = saved_slots;
        res
    }

    /// Type-checks a skipped short-circuit RHS condition for diagnosis only.
    pub(super) fn probe_dead_condition(&mut self, expr: &Expr) -> C11Result<()> {
        let saved_emit = self.emit_ir;
        let saved_blocks = self.blocks.len();
        let saved_current = self.current;
        let saved_slots = self.slot_alloc.clone();
        self.emit_ir = false;
        self.const_dead += 1;
        let res = self.lower_condition(expr);
        self.const_dead -= 1;
        self.emit_ir = saved_emit;
        self.blocks.truncate(saved_blocks);
        self.current = saved_current;
        self.slot_alloc = saved_slots;
        res
    }

    pub(super) fn lower_ternary_const(
        &mut self,
        take_yes: bool,
        yes_expr: &Expr,
        no_expr: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let (live_expr, dead_expr) = if take_yes {
            (yes_expr, no_expr)
        } else {
            (no_expr, yes_expr)
        };
        let live_ty = self.lower_expr(live_expr)?;
        let dead_ty = self.probe_dead_expr(dead_expr)?;
        let (y_ty, n_ty) = if take_yes {
            (live_ty.clone(), dead_ty)
        } else {
            (dead_ty, live_ty.clone())
        };
        let res_ty = self.ternary_common_type(&y_ty, &n_ty, yes_expr, no_expr, span)?;
        if live_ty.is_poisoned() || res_ty.is_poisoned() {
            return Ok(res_ty);
        }
        if res_ty == C11Type::Void {
            if live_ty != C11Type::Void {
                self.emit(InstructionV2::Drop);
            }
            return Ok(res_ty);
        }
        if matches!(&res_ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
            && live_expr.const_int_value(self.env) == Some(0)
        {
            self.emit(InstructionV2::Drop);
            let tir = self.env.intern_ir(&res_ty);
            self.emit(InstructionV2::ConstNull(tir));
        } else {
            self.emit_implicit_convert(&live_ty, &res_ty, &live_expr.span())?;
        }
        Ok(res_ty)
    }
}
