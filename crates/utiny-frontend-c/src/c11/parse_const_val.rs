//! Typed integer constant values for C11 constant-expression evaluation.
//!
//! The fold used to run on untyped `i128`s: `~0U` folded to `-1` and every
//! comparison was signed, so the kernel's
//! `static_assert((u64)MMF_INIT_LEGACY_MASK <= (u64)UINT_MAX)`
//! (`include/linux/mm_types.h:2004`, K-14, 160 TUs) misfired even though
//! gcc/clang accept it. This module carries just enough of C11 6.3.1.3 and
//! 6.3.1.8 for integer constant expressions: each value knows its type width
//! and signedness, binary operators apply the usual arithmetic conversions,
//! and results wrap to their declared width (unsigned wrap modulo 2^width,
//! signed wrap inside the two's-complement range). Logical (`!`, `&&`,
//! `||`) and relational/equality results are `int`-typed per C11
//! 6.5.3.3/6.5.8/6.5.9.

use std::cmp::Ordering;

/// One constant value plus the C type it is viewed through.
#[derive(Clone, Copy, Debug)]
pub(super) struct ConstVal {
    /// Mathematical value; never negative while `unsigned` is true.
    pub(super) bits: i128,
    /// Declared type width in bits (post integer promotions: `int` is 32).
    pub(super) width: u32,
    pub(super) unsigned: bool,
}

impl ConstVal {
    pub(super) fn new(bits: i128, width: u32, unsigned: bool) -> Self {
        Self {
            bits,
            width,
            unsigned,
        }
    }

    /// `int`-typed value produced by `!`, `&&`, `||` and comparisons.
    pub(super) fn logical(v: bool) -> Self {
        Self {
            bits: i128::from(v),
            width: 32,
            unsigned: false,
        }
    }

    /// C11 6.3.1.8 usual arithmetic conversions restricted to integer
    /// constants: the wider width wins and unsignedness is sticky.
    fn common(a: Self, b: Self) -> (Self, Self) {
        let width = a.width.max(b.width);
        let unsigned = a.unsigned || b.unsigned;
        (
            Self {
                bits: a.bits,
                width,
                unsigned,
            },
            Self {
                bits: b.bits,
                width,
                unsigned,
            },
        )
    }

    /// The operand's bit pattern viewed through the common type: a negative
    /// signed value converted to unsigned wraps modulo 2^width (C11 6.3.1.3).
    fn bits_in_common(self) -> i128 {
        if self.unsigned || self.bits >= 0 {
            self.bits
        } else {
            self.bits.rem_euclid(1i128 << self.width)
        }
    }

    /// Wrap a mathematical result back into the declared type.
    fn wrap_into(bits: i128, width: u32, unsigned: bool) -> Self {
        let m = 1i128 << width;
        let bits = if unsigned {
            bits.rem_euclid(m)
        } else {
            let half = 1i128 << (width - 1);
            let v = bits.rem_euclid(m);
            if v >= half { v - m } else { v }
        };
        Self {
            bits,
            width,
            unsigned,
        }
    }

    fn binop<F: FnOnce(i128, i128) -> i128>(a: Self, b: Self, f: F) -> Self {
        let (a, b) = Self::common(a, b);
        Self::wrap_into(
            f(a.bits_in_common(), b.bits_in_common()),
            a.width,
            a.unsigned,
        )
    }

    pub(super) fn add(a: Self, b: Self) -> Self {
        Self::binop(a, b, |x, y| x.wrapping_add(y))
    }

    pub(super) fn sub(a: Self, b: Self) -> Self {
        Self::binop(a, b, |x, y| x.wrapping_sub(y))
    }

    pub(super) fn mul(a: Self, b: Self) -> Self {
        Self::binop(a, b, |x, y| x.wrapping_mul(y))
    }

    /// `None` on division by zero (the callers report `E-TYPE-ARRAY-LENGTH`).
    pub(super) fn div(a: Self, b: Self) -> Option<Self> {
        let (a, b) = Self::common(a, b);
        let y = b.bits_in_common();
        (y != 0).then(|| Self::wrap_into(a.bits_in_common().wrapping_div(y), a.width, a.unsigned))
    }

    /// `None` on modulo by zero (as with `div`).
    pub(super) fn rem(a: Self, b: Self) -> Option<Self> {
        let (a, b) = Self::common(a, b);
        let y = b.bits_in_common();
        (y != 0).then(|| Self::wrap_into(a.bits_in_common().wrapping_rem(y), a.width, a.unsigned))
    }

    pub(super) fn bitand(a: Self, b: Self) -> Self {
        Self::binop(a, b, |x, y| x & y)
    }

    pub(super) fn bitor(a: Self, b: Self) -> Self {
        Self::binop(a, b, |x, y| x | y)
    }

    pub(super) fn bitxor(a: Self, b: Self) -> Self {
        Self::binop(a, b, |x, y| x ^ y)
    }

    /// `~x` inside the operand's own type (C11 6.5.3.3): `~0U` folds to
    /// 4294967295, `~0` to -1.
    pub(super) fn bitnot(a: Self) -> Self {
        Self::wrap_into(!a.bits, a.width, a.unsigned)
    }

    /// Unary minus in the operand's own type (unsigned wraps).
    pub(super) fn neg(a: Self) -> Self {
        Self::wrap_into(-a.bits, a.width, a.unsigned)
    }

    /// The shift result takes the promoted LEFT operand's type (C11 6.5.7).
    /// Counts are clamped to the i128 domain; counts outside the type are
    /// undefined behavior in C and are wrapped conservatively, not trapped.
    pub(super) fn shl(a: Self, b: Self) -> Self {
        let n = b.bits.clamp(0, 127) as u32;
        Self::wrap_into(a.bits.wrapping_shl(n), a.width, a.unsigned)
    }

    pub(super) fn shr(a: Self, b: Self) -> Self {
        let n = b.bits.clamp(0, 127) as u32;
        // i128 >> is arithmetic; for non-negative bit patterns (unsigned or
        // positive signed values) it equals the logical shift.
        Self::wrap_into(a.bits >> n, a.width, a.unsigned)
    }

    /// Compare under the usual arithmetic conversions: when the common type
    /// is unsigned, a negative signed operand is converted first, so
    /// `(u64)7 <= (u64)(~0U)` holds and `(u64)8 > (u64)(~0U)` does not.
    pub(super) fn cmp(a: Self, b: Self) -> Ordering {
        let (a, b) = Self::common(a, b);
        if a.unsigned {
            a.bits_in_common().cmp(&b.bits_in_common())
        } else {
            a.bits.cmp(&b.bits)
        }
    }

    /// Reinterpret through a cast target type (C11 6.3.1.3): re-wrap the
    /// value to the target width/signedness, e.g. `(u64)-1` is ULLONG_MAX.
    pub(super) fn cast(self, width: u32, unsigned: bool) -> Self {
        Self::wrap_into(self.bits, width, unsigned)
    }
}
