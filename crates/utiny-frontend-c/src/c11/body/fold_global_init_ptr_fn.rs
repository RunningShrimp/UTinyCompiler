//! r18-c50: fold pointer-typed file-scope constant initializers in the
//! synthetic globals-init function(s). A table such as kernel ucount.c's
//! `[0 ... 1023] = HLIST_NULLS_HEAD_INIT(0)` repeats a pointer cast of a
//! constant integer expression 1024 times; lowering each element's shift
//! temporary consumed one local slot per element and hit the 1024-slot
//! limit. Folding the cast to a constant pointer value keeps the initializer
//! equivalent with no temporaries.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn try_fold_global_init_pointer(
        &mut self,
        expr: &Expr,
        expected: &C11Type,
    ) -> Option<()> {
        if !self
            .function
            .starts_with(super::global_init_fn::GLOBALS_INIT_FN_NAME)
        {
            return None;
        }
        let Expr::Cast(target, inner, span) = expr else {
            return None;
        };
        if target.strip_aligned() != expected.strip_aligned() {
            return None;
        }
        if !matches!(target.strip_aligned(), C11Type::Pointer { .. }) {
            return None;
        }
        let (size, _) = self.env.size_and_align(expected)?;
        if size != 8 {
            return None;
        }
        let (val, _) = self.fold_int_expr(inner)?;
        let target_ir = self.env.intern_ir(target);
        if val == 0 {
            self.emit(InstructionV2::ConstNull(target_ir));
        } else {
            let u64_id = self.env.table.u64_id();
            self.emit(InstructionV2::ConstInt {
                ty: u64_id,
                bits: val as u64,
            });
            self.emit(InstructionV2::CastAt {
                from: u64_id,
                to: target_ir,
                mode: CastMode::IntToPtr,
                source: self.span(span),
            });
        }
        Some(())
    }
}
