//! r18-c58: 128-bit integer pointers cannot use arithmetic, indexing or
//! compound memory writes: the IR v2 carrier for `__int128` /
//! `unsigned __int128` is 64 bits, so one IR pointer step advances 8 bytes
//! instead of the C object size 16. Direct `*` dereferences are lowered
//! as (lo, hi) pairs by `lower_i128_load_fn.rs`, and plain memory stores of
//! an integer or supported 128-bit rvalue write both halves explicitly.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    fn i128_ptr_error(&self, span: &Range<usize>, message: &str) -> Box<Diagnostic> {
        let mut err = c11_error(
            self.file,
            span.clone(),
            "E-ABI-INT128-UNSUPPORTED",
            "link",
            message,
        );
        err.anchor = Some(format!("fn:{}/int128_ptr:{}", self.function, span.start));
        err.help.push(
            "IR v2 scalar integers cap at 64 bits, so a pointer to a 128-bit \
             integer cannot stride by 16 bytes; keep only direct `*` \
             dereferences or use byte pointers with explicit offsets"
                .to_owned(),
        );
        err
    }

    pub(super) fn reject_i128_ptr_arith(
        &self,
        op: BinOp,
        lty: &C11Type,
        rty: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if !matches!(op, BinOp::Add | BinOp::Sub) {
            return Ok(());
        }
        let is_i128_ptr = |ty: &C11Type| {
            matches!(
                ty.strip_aligned(),
                C11Type::Pointer { target, .. } if Self::is_i128_type(target.as_ref())
            )
        };
        if is_i128_ptr(lty) || is_i128_ptr(rty) {
            return Err(self.i128_ptr_error(
                span,
                "pointer arithmetic on 128-bit integer pointers cannot be lowered: \
                 the IR carrier advances 8 bytes per step, not 16",
            ));
        }
        Ok(())
    }

    pub(super) fn reject_i128_elem_ptr(&self, ty: &C11Type, span: &Range<usize>) -> C11Result<()> {
        let elem = match ty.strip_aligned() {
            C11Type::Pointer { target, .. } => target.as_ref(),
            other => other,
        };
        if Self::is_i128_type(elem) {
            return Err(self.i128_ptr_error(
                span,
                "pointer arithmetic or indexing over 128-bit integer elements \
                 cannot be lowered: the IR carrier advances 8 bytes per step, not 16",
            ));
        }
        Ok(())
    }

    fn is_pointer_derived_lvalue(expr: &Expr) -> bool {
        match expr {
            Expr::Deref(..) | Expr::Arrow(..) => true,
            Expr::Field(base, _, _) | Expr::Index(base, _, _) => {
                Self::is_pointer_derived_lvalue(base)
            }
            _ => false,
        }
    }

    pub(super) fn i128_mem_store(
        &mut self,
        lhs: &Expr,
        compound: Option<BinOp>,
        rhs: &Expr,
        ptr_ty: &C11Type,
        ptr_slot: usize,
        span: &Range<usize>,
    ) -> C11Result<bool> {
        let leaf_ty = match ptr_ty.strip_aligned() {
            C11Type::Pointer { target, .. } => target.as_ref(),
            _ => return Ok(false),
        };
        if !Self::is_i128_type(leaf_ty) || !Self::is_pointer_derived_lvalue(lhs) {
            return Ok(false);
        }
        if compound.is_some() {
            return Err(self.i128_ptr_error(
                span,
                "compound assignment to a 128-bit memory lvalue cannot be lowered",
            ));
        }
        let Some(rhs_ty) = self.expr_static_ty(rhs) else {
            return Err(self.i128_ptr_error(
                span,
                "128-bit memory store requires an integer or supported 128-bit rvalue",
            ));
        };
        let rhs_i128 = Self::is_i128_type(&rhs_ty);
        if rhs_i128 {
            if !self.i128_pair_supported(rhs) {
                // Kernel union-half writeback (`*(_oldp) = o.full`) is the
                // existing carrier-width copy policy; keep its old path.
                if matches!(rhs, Expr::Field(..) | Expr::Arrow(..)) {
                    return Ok(false);
                }
                return Err(self.i128_ptr_error(
                    span,
                    "128-bit memory store requires a supported 128-bit rvalue",
                ));
            }
        } else if !rhs_ty.is_integer() {
            return Err(self.i128_ptr_error(
                span,
                "128-bit memory store requires an integer or supported 128-bit rvalue",
            ));
        }
        let (lo, hi) = self.lower_i128_operand(rhs, span)?;
        let ptr_ir = self.env.intern_ir(ptr_ty);
        let (volatile, atomic) = match ptr_ty.strip_aligned() {
            C11Type::Pointer { quals, .. } => (quals.is_volatile, quals.is_atomic),
            _ => (false, false),
        };
        let signed = matches!(leaf_ty.strip_aligned(), C11Type::Int128);
        self.emit(InstructionV2::LoadLocal(ptr_slot));
        self.load_u64(lo);
        if signed {
            self.u64_to_i64(span);
        }
        self.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr_ir,
            volatile,
            atomic,
            source: self.span(span),
        });
        self.emit(InstructionV2::LoadLocal(ptr_slot));
        self.push_u64(1);
        self.emit(InstructionV2::PtrAddAt {
            ptr_ty: ptr_ir,
            source: self.span(span),
        });
        self.load_u64(hi);
        if signed {
            self.u64_to_i64(span);
        }
        self.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr_ir,
            volatile,
            atomic,
            source: self.span(span),
        });
        self.load_u64(lo);
        if signed {
            self.u64_to_i64(span);
        }
        Ok(true)
    }
}
