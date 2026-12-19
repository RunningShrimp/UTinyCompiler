//! W9-B (C11 6.3.2.3): explicit casts between function pointers and integers
//! follow the same rule as object pointers — the mapping is
//! implementation-defined and clang 21.1.8 gnu11 accepts it silently on
//! x86-64 (narrowing casts warn with `-Wpointer-to-int-cast`). The shared
//! `emit_explicit_cast` only handled `Pointer`-shaped operands, so
//! `(unsigned long)func` fell through to the implicit-conversion error
//! (`E-TYPE-ASSIGN: cannot convert void (*)() to unsigned long`).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Handles the function-pointer-shaped half of an explicit cast.
    /// Returns `Ok(true)` when the cast was emitted here, `Ok(false)` when
    /// the operand pair is not function-pointer↔integer shaped and the
    /// shared explicit/implicit machinery has to decide.
    pub(super) fn emit_func_ptr_explicit_cast(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<bool> {
        // A `_Bool` target is the `!= 0` conversion (C11 6.3.1.2p1) that
        // `emit_implicit_convert` emits; `PtrToInt` into the bool carrier is
        // not a valid IR combination (W9M-2: `(_Bool)func`).
        if matches!(from, C11Type::FuncPtr { .. }) && to.is_integer() && *to != C11Type::Bool {
            self.emit_ptr_int_cast(from, to, CastMode::PtrToInt, span);
            return Ok(true);
        }
        if from.is_integer() && matches!(to, C11Type::FuncPtr { .. }) {
            self.emit_ptr_int_cast(from, to, CastMode::IntToPtr, span);
            return Ok(true);
        }
        Ok(false)
    }
}
