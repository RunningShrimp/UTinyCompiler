//! GNU byte-swap builtins (`__builtin_bswap{16,32,64}`) for the
//! `c11-native/0.5` profile, split out of `lower_call.rs` to keep that
//! dispatcher within budget. Lowering: a constant operand folds to a
//! constant; otherwise the operand is evaluated once into a slot, widened to
//! the unsigned 64-bit domain, masked to the builtin width and rotated by
//! data-driven shift/mask terms — plain `IntOpAt` instructions the VM, the
//! `c11-emit` re-emitter and the `llvm-ir` backend all already understand,
//! so no new IR opcode is introduced. Values pinned against clang/gcc
//! (K-11 differential run, 2026-12-17).

use super::*;

/// (post-shift mask, shift direction, shift amount) per byte term of the
/// swap; mask 0 keeps the full shifted value. `x` below is the operand
/// masked to the builtin width in the unsigned 64-bit domain.
const BSWAP_TERMS: &[(u64, bool, u32)] = &[
    // 16: r = (x << 8) | ((x >> 8) & 0xFF)
    (0xFF00, true, 8),
    (0xFF, false, 8),
    // 32: r = (x << 24) | ((x << 8) & 0xFF0000) | ((x >> 8) & 0xFF00) | (x >> 24)
    (0xFF000000, true, 24),
    (0xFF0000, true, 8),
    (0xFF00, false, 8),
    (0xFF, false, 24),
    // 64: byte terms from both ends
    (0xFF00000000000000, true, 56),
    (0xFF000000000000, true, 40),
    (0xFF0000000000, true, 24),
    (0xFF00000000, true, 8),
    (0xFF000000, false, 8),
    (0xFF0000, false, 24),
    (0xFF00, false, 40),
    (0xFF, false, 56),
];

fn bswap_terms(bits: u32) -> &'static [(u64, bool, u32)] {
    match bits {
        16 => &BSWAP_TERMS[0..2],
        32 => &BSWAP_TERMS[2..6],
        _ => &BSWAP_TERMS[6..14],
    }
}

fn bswap_result_type(bits: u32) -> C11Type {
    match bits {
        16 => C11Type::UShort,
        32 => C11Type::UInt,
        _ => C11Type::ULong,
    }
}

fn bswap_bits_const(value: i128, bits: u32) -> u64 {
    let mask = (1u128 << bits) - 1;
    let uv = (value as u128) & mask;
    let bytes = bits / 8;
    let mut reversed = 0u128;
    for i in 0..bytes {
        reversed |= ((uv >> (8 * i)) & 0xFF) << (8 * (bytes - 1 - i));
    }
    reversed as u64
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers `__builtin_bswap{16,32,64}(x)`; the result type is the
    /// builtin's unsigned width.
    pub(super) fn lower_bswap_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let bits: u32 = if name.ends_with("16") {
            16
        } else if name.ends_with("32") {
            32
        } else {
            64
        };
        let Some(arg) = args.first() else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("{name} requires an operand"),
            ));
        };
        if let Some(value) = arg.const_int_value(self.env) {
            let ty = self.env.intern_ir(&bswap_result_type(bits));
            self.emit(InstructionV2::ConstInt {
                ty,
                bits: bswap_bits_const(value, bits),
            });
            return Ok(bswap_result_type(bits));
        }
        self.lower_bswap_terms(arg, bits, span)?;
        Ok(bswap_result_type(bits))
    }

    /// Evaluates `*arg` once, normalizes to the masked unsigned 64-bit
    /// domain and emits the swap terms OR-combined on the IR stack.
    fn lower_bswap_terms(&mut self, arg: &Expr, bits: u32, span: &Range<usize>) -> C11Result<()> {
        let arg_ty = self.lower_expr(arg)?;
        if !arg_ty.is_integer() {
            return Err(c11_error(
                self.file,
                arg.span(),
                "E-C11-CALL-TYPE",
                "type_check",
                "the operand of a __builtin_bswap builtin must be an integer",
            ));
        }
        let from_ir = self.env.intern_ir(&arg_ty);
        let u64_ty = C11Type::ULong;
        let u64_ir = self.env.intern_ir(&u64_ty);
        if from_ir != u64_ir {
            self.emit(InstructionV2::CastAt {
                from: from_ir,
                to: u64_ir,
                mode: CastMode::IntToInt,
                source: self.span(&arg.span()),
            });
        }
        if bits < 64 {
            self.emit_const_u64((1u64 << bits) - 1);
            self.emit_u64_op(IntOp::BitAnd, span);
        }
        let slot = self.alloc_slot(&u64_ty, arg.span())?;
        self.emit(InstructionV2::StoreLocal(slot));
        // StoreLocal consumes the stack value; the swap terms below reload
        // the normalized operand from the slot.
        self.emit(InstructionV2::LoadLocal(slot));
        let terms = bswap_terms(bits);
        for (i, &(mask, left, shift)) in terms.iter().enumerate() {
            if i > 0 {
                self.emit(InstructionV2::LoadLocal(slot));
            }
            self.emit_const_u64(u64::from(shift));
            self.emit_u64_op(if left { IntOp::Shl } else { IntOp::Shr }, span);
            if mask != 0 {
                self.emit_const_u64(mask);
                self.emit_u64_op(IntOp::BitAnd, span);
            }
            if i > 0 {
                self.emit_u64_op(IntOp::BitOr, span);
            }
        }
        let result_ir = self.env.intern_ir(&bswap_result_type(bits));
        if result_ir != u64_ir {
            self.emit(InstructionV2::CastAt {
                from: u64_ir,
                to: result_ir,
                mode: CastMode::IntToInt,
                source: self.span(span),
            });
        }
        Ok(())
    }

    fn emit_const_u64(&mut self, bits: u64) {
        let ty = self.env.intern_ir(&C11Type::ULong);
        self.emit(InstructionV2::ConstInt { ty, bits });
    }

    fn emit_u64_op(&mut self, op: IntOp, span: &Range<usize>) {
        let ty = self.env.intern_ir(&C11Type::ULong);
        self.emit(InstructionV2::IntOpAt {
            ty,
            op,
            overflow: OverflowMode::UnsignedWrap,
            source: self.span(span),
        });
    }
}
