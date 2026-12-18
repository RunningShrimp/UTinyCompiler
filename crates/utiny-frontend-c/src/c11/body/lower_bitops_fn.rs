//! GNU bit-count builtins — runtime body-channel lowering (K-11,
//! 2026-12-18): `__builtin_{clz,ctz,ffs,popcount,parity,clrsb}{,_l,_ll}` and
//! `__builtin_abs` with a NON-constant operand (constants fold in the
//! constant-expression parser; that path is untouched). The operand is
//! evaluated once, normalized to the unsigned 64-bit domain (masked to the
//! builtin width for the 32-bit forms) and computed with the branch-free
//! SWAR terms of `body/lower_bitops_swar_fn.rs` — shift/and/or/xor/sub/add/
//! mul only, no control flow, no synthesized helpers, no library calls.
//! The whole family returns `int` (clang's type for it). C UB:
//! `clz(0)`/`ctz(0)` deterministically yield W. Values pinned against
//! `clang -std=gnu11 -O0` (tests/c_builtin_bitops_runtime.rs).

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BitOpKind {
    Clz,
    Ctz,
    Ffs,
    Popcount,
    Parity,
    Clrsb,
    Abs,
}

/// `__builtin_<stem><suffix>` -> (kind, width); `_l`/`_ll` are 64 bits
/// (LP64 `long`), bare names 32 bits; the whole family returns `int`.
fn lookup_runtime_bitop(name: &str) -> Option<(BitOpKind, u32)> {
    let rest = name.strip_prefix("__builtin_")?;
    let bits = u32::from(rest.ends_with('l')) * 32 + 32;
    let stem = rest.trim_end_matches('l');
    let kind = match stem {
        "clz" => BitOpKind::Clz,
        "ctz" => BitOpKind::Ctz,
        "ffs" => BitOpKind::Ffs,
        "popcount" => BitOpKind::Popcount,
        "parity" => BitOpKind::Parity,
        "clrsb" => BitOpKind::Clrsb,
        "abs" => BitOpKind::Abs,
        _ => return None,
    };
    Some((kind, bits))
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers a runtime (non-constant operand) bit-count builtin call to an
    /// `int` result (clang's type for the whole family).
    pub(super) fn lower_bitops_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let (kind, bits) =
            lookup_runtime_bitop(name).expect("name gated by the lower_call dispatch");
        let Some(arg) = args.first() else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("{name} requires an operand"),
            ));
        };
        // K-11-F (2026-12-18): a literal operand folds through the shared
        // W5-F table instead of the SWAR sequence (same values; the static
        // initializer channel needs a constant). `None` (clz(0)/ctz(0) are
        // undefined in C) stays on the runtime SWAR path.
        if let Expr::IntLit(_, value, _) = arg {
            if let Some(folded) = crate::c11::parse_const_unary_fn::fold_literal_bitop(name, *value)
            {
                return self.lower_expr(&Expr::IntLit(C11Type::Int, folded, span.clone()));
            }
        }
        let arg_ty = self.lower_expr(arg)?;
        if !arg_ty.is_integer() {
            return Err(c11_error(
                self.file,
                arg.span(),
                "E-C11-CALL-TYPE",
                "type_check",
                "the operand of a bit-count builtin must be an integer",
            ));
        }
        let from_ir = self.env.intern_ir(&arg_ty);
        let u64_ty = C11Type::ULong;
        let u64_ir = self.env.intern_ir(&u64_ty);
        if from_ir != u64_ir {
            // Usual conversion to the builtin parameter type: int ->
            // unsigned int keeps the bit pattern through the sign-extending
            // 64-bit domain (the width mask restores it below).
            self.emit(InstructionV2::CastAt {
                from: from_ir,
                to: u64_ir,
                mode: CastMode::IntToInt,
                source: self.span(&arg.span()),
            });
        }
        if !matches!(kind, BitOpKind::Clrsb | BitOpKind::Abs) {
            self.emit_bit_mask_width(bits, span)?;
        }
        let x = self.alloc_slot(&u64_ty, arg.span())?;
        self.emit(InstructionV2::StoreLocal(x));
        match kind {
            BitOpKind::Clz => self.emit_bit_clz(x, bits, span)?,
            BitOpKind::Ctz => {
                let t = self.emit_bit_low_minus_one(x, bits, span)?;
                self.emit_bit_popcount(t, bits, span)?;
            }
            BitOpKind::Ffs => self.emit_bit_ffs(x, bits, span)?,
            BitOpKind::Popcount => self.emit_bit_popcount(x, bits, span)?,
            BitOpKind::Parity => {
                self.emit_bit_popcount(x, bits, span)?;
                self.emit_bit_const_u64(1);
                self.emit_bit_u64_op(IntOp::BitAnd, span);
            }
            BitOpKind::Clrsb => self.emit_bit_clrsb(x, bits, span)?,
            BitOpKind::Abs => self.emit_bit_abs(x, span)?,
        }
        let int_ir = self.env.intern_ir(&C11Type::Int);
        if int_ir != u64_ir {
            self.emit(InstructionV2::CastAt {
                from: u64_ir,
                to: int_ir,
                mode: CastMode::IntToInt,
                source: self.span(span),
            });
        }
        Ok(C11Type::Int)
    }
}
