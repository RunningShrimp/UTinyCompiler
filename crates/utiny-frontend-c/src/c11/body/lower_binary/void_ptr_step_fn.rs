//! GNU `void*` byte-step arithmetic helpers (c11-native/0.5), split out of
//!
//! `pointer_ops.rs` to stay within the 300-line file budget (W5-C). The
//! pointer reloads through a byte-stepped `unsigned char *` view
//! (`CastAt(PtrToPtr)` keeps the VM lifetime metadata) and steps with
//! `PtrAddAt`, so container_of results stay valid for the object.
use super::*;
use crate::c11::CStandardMode;

/// Operand arrangement of a GNU `void *` byte-step: which side carries the
/// pointer and whether the byte offset is subtracted.
pub(super) enum VoidStepKind {
    /// `ptr + off`
    Add,
    /// `off + ptr` (C11 6.5.6: i + p is equivalent to p + i)
    AddRev,
    /// `ptr - off`
    Sub,
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// GNU byte-step arithmetic on `void *` is allowed in `c11-native/0.5`
    /// (GCC extension; kernel container_of `(void *)(ptr) - offsetof(...)`).
    /// ISO profiles keep the rejection.
    pub(super) fn void_arith_allowed(&self, ty: &C11Type) -> bool {
        self.env.mode == CStandardMode::C11Native
            && matches!(ty, C11Type::Pointer { target, .. } if **target == C11Type::Void)
    }

    pub(super) fn void_ptr_needs_rejection(&self, ty: &C11Type) -> bool {
        matches!(ty, C11Type::Pointer { target, .. } if **target == C11Type::Void)
            && !self.void_arith_allowed(ty)
    }

    /// GNU `void *` byte-step arithmetic (c11-native/0.5) through the integer
    /// address carrier: both stack operands are spilled, the pointer reloads
    /// through `PtrToInt`, the byte offset folds into i64
    /// (`OverflowMode::Checked`), and `IntToPtr` restores the pointer type.
    /// The offset is never scaled: GCC steps `void *` by one byte.
    pub(super) fn lower_void_step(
        &mut self,
        kind: VoidStepKind,
        ptr_ty: &C11Type,
        off_ty: &C11Type,
        left: &Expr,
        right: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let (negate, rev) = match kind {
            VoidStepKind::Add => (false, false),
            VoidStepKind::AddRev => (false, true),
            VoidStepKind::Sub => (true, false),
        };
        let (ptr_span, off_span) = if rev {
            (right.span(), left.span())
        } else {
            (left.span(), right.span())
        };
        // Spill both operands (rhs sits on top of the stack).
        let (lhs_ty, rhs_ty) = if rev {
            (off_ty.clone(), ptr_ty.clone())
        } else {
            (ptr_ty.clone(), off_ty.clone())
        };
        let top_slot = self.alloc_slot(&rhs_ty, right.span())?;
        self.emit(InstructionV2::StoreLocal(top_slot));
        let bot_slot = self.alloc_slot(&lhs_ty, left.span())?;
        self.emit(InstructionV2::StoreLocal(bot_slot));
        let ptr_slot = if rev { top_slot } else { bot_slot };
        let off_slot = if rev { bot_slot } else { top_slot };
        // Byte-stepped view of the pointer: `CastAt(PtrToPtr)` keeps the VM's
        // lifetime metadata, so `PtrAddAt` yields a pointer that stays valid
        // for the object (an `IntToPtr` bare address would trip the VM's
        // E-VM-DANGLING-PTR on the following dereference).
        let stepped_ty = C11Type::Pointer {
            target: Box::new(C11Type::UChar),
            quals: Qualifiers::default(),
        };
        let ptr_ir = self.env.intern_ir(ptr_ty);
        let stepped_ir = self.env.intern_ir(&stepped_ty);
        let i64_id = self.env.table.i64_id();
        // Pointer -> unsigned char * view.
        self.emit(InstructionV2::LoadLocal(ptr_slot));
        self.emit(InstructionV2::CastAt {
            from: ptr_ir,
            to: stepped_ir,
            mode: CastMode::PtrToPtr,
            source: self.span(&ptr_span),
        });
        // Byte offset -> i64 carrier.
        self.emit(InstructionV2::LoadLocal(off_slot));
        let off_ir = self.env.intern_ir(off_ty);
        if off_ir != i64_id {
            self.emit(InstructionV2::CastAt {
                from: off_ir,
                to: i64_id,
                mode: CastMode::IntToInt,
                source: self.span(&off_span),
            });
        }
        if negate {
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Neg,
                overflow: OverflowMode::Checked,
                source: self.span(span),
            });
        }
        // Byte-step the pointer, then restore the void* view.
        self.emit(InstructionV2::PtrAddAt {
            ptr_ty: stepped_ir,
            source: self.span(span),
        });
        self.emit(InstructionV2::CastAt {
            from: stepped_ir,
            to: ptr_ir,
            mode: CastMode::PtrToPtr,
            source: self.span(span),
        });
        Ok(ptr_ty.clone())
    }

    /// GNU `void * - void *` (c11-native/0.5): the raw byte difference through
    /// the integer carrier; the result type stays `ptrdiff` (`Long`).
    pub(super) fn lower_void_ptr_diff(
        &mut self,
        lty: &C11Type,
        rty: &C11Type,
        left: &Expr,
        right: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let top_slot = self.alloc_slot(rty, right.span())?;
        self.emit(InstructionV2::StoreLocal(top_slot));
        let bot_slot = self.alloc_slot(lty, left.span())?;
        self.emit(InstructionV2::StoreLocal(bot_slot));
        let stepped_ty = C11Type::Pointer {
            target: Box::new(C11Type::UChar),
            quals: Qualifiers::default(),
        };
        let stepped_ir = self.env.intern_ir(&stepped_ty);
        let l_ir = self.env.intern_ir(lty);
        let r_ir = self.env.intern_ir(rty);
        self.emit(InstructionV2::LoadLocal(bot_slot));
        self.emit(InstructionV2::CastAt {
            from: l_ir,
            to: stepped_ir,
            mode: CastMode::PtrToPtr,
            source: self.span(&left.span()),
        });
        self.emit(InstructionV2::LoadLocal(top_slot));
        self.emit(InstructionV2::CastAt {
            from: r_ir,
            to: stepped_ir,
            mode: CastMode::PtrToPtr,
            source: self.span(&right.span()),
        });
        let i64_ir = self.env.intern_ir(&C11Type::Long);
        self.emit(InstructionV2::IntOpAt {
            ty: i64_ir,
            op: IntOp::Sub,
            overflow: OverflowMode::Checked,
            source: self.span(span),
        });
        Ok(C11Type::Long)
    }
}
