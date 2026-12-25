//! r18-c57: 128-bit memory lvalue lowering (`*(const u128 *)p`).
//!
//! The IR v2 carrier for a pointer to `__int128`/`unsigned __int128` is a
//! pointer to the 64-bit approximation (`Pointer<u64>` / `Pointer<i64>`), so
//! one `PtrAddAt` step advances by 8 bytes. On little-endian x86_64 the low
//! half of the 128-bit object sits at offset 0 and the high half at offset 8:
//! the low half is loaded directly, the high half through one element step.
//! The pair then feeds the existing shift/cast lowering (`lower_i128_fn.rs`).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Whether dereferencing `ptr_expr` reads a 128-bit object. Restricted to
    /// a pointer-to-128-bit static type; stored 128-bit objects and member
    /// accesses stay rejected by `int128_guard_fn.rs`.
    pub(super) fn i128_deref_supported(&mut self, ptr_expr: &Expr) -> bool {
        matches!(
            self.expr_static_ty(ptr_expr),
            Some(C11Type::Pointer { target, .. }) if Self::is_i128_type(target.as_ref())
        )
    }

    /// Evaluates `*ptr_expr` for a 128-bit pointee into `(lo, hi)` u64 locals.
    pub(super) fn lower_i128_memory_load(
        &mut self,
        ptr_expr: &Expr,
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        self.check_null_pointer_deref(ptr_expr, span)?;
        let pty = self.lower_expr_decayed(ptr_expr)?;
        if pty.is_poisoned() {
            self.record_suppressed_once();
            let lo = self.new_half_slot(span)?;
            let hi = self.new_half_slot(span)?;
            self.push_u64(0);
            self.store_u64(lo);
            self.push_u64(0);
            self.store_u64(hi);
            return Ok((lo, hi));
        }
        let (volatile, atomic, signed_pointee) = match &pty {
            C11Type::Pointer { target, quals } if Self::is_i128_type(target.as_ref()) => (
                quals.is_volatile,
                quals.is_atomic,
                matches!(target.strip_aligned(), C11Type::Int128),
            ),
            C11Type::Pointer { .. } => {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "128-bit pair load requires a pointer to a 128-bit integer",
                ));
            }
            _ => {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "cannot dereference non-pointer type",
                ));
            }
        };
        let ptr_ty = self.env.intern_ir(&pty);
        let ptr_slot = self.alloc_slot(&pty, ptr_expr.span())?;
        self.emit(InstructionV2::StoreLocal(ptr_slot));
        let lo = self.new_half_slot(span)?;
        self.load_u64(ptr_slot);
        self.emit(InstructionV2::LoadPtrAt {
            ptr_ty,
            volatile,
            atomic,
            source: self.span(span),
        });
        if signed_pointee {
            self.i64_to_u64(span);
        }
        self.store_u64(lo);
        let hi = self.new_half_slot(span)?;
        self.load_u64(ptr_slot);
        self.push_u64(1);
        self.emit(InstructionV2::PtrAddAt {
            ptr_ty,
            source: self.span(span),
        });
        self.emit(InstructionV2::LoadPtrAt {
            ptr_ty,
            volatile,
            atomic,
            source: self.span(span),
        });
        if signed_pointee {
            self.i64_to_u64(span);
        }
        self.store_u64(hi);
        Ok((lo, hi))
    }
}
