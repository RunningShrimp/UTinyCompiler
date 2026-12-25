use super::support::unsupported_type;

use super::*;
use utiny_ir::v2::types::BitFieldSpec;

impl Lowerer<'_> {
    fn bitfield_unit_lty(&self, bf: BitFieldSpec) -> DiagnosticResult<LirType> {
        match bf.storage_unit_bytes {
            1 => Ok(LirType::U8),
            2 => Ok(LirType::U16),
            4 => Ok(LirType::U32),
            8 => Ok(LirType::U64),
            n => Err(unsupported_type(format!(
                "bitfield storage unit of {n} bytes is not lowerable to LIR"
            ))),
        }
    }

    fn bitop(&mut self, op: BinOpKind, ty: LirType, lhs: Reg, rhs: Reg) -> Reg {
        let dst = self.fresh();
        self.emit(LirInst::BinOp {
            dst,
            op,
            ty,
            lhs,
            rhs,
            checked: false,
        });
        dst
    }

    /// Reinterprets or resizes an integer bit pattern between two scalar types.
    fn bitcast_int(&mut self, src: Reg, from: LirType, to: LirType) -> Reg {
        if from == to {
            return src;
        }
        let fb = bits_of_lir(from);
        let tb = bits_of_lir(to);
        let kind = if tb < fb {
            CastKind::Trunc
        } else if tb > fb {
            CastKind::Zext
        } else {
            CastKind::Bitcast
        };
        let dst = self.fresh();
        self.emit(LirInst::Cast {
            dst,
            kind,
            from,
            to,
            src,
        });
        dst
    }

    fn bitfield_parts(
        &self,
        bf: BitFieldSpec,
        fty: TypeId,
    ) -> DiagnosticResult<(LirType, u32, bool, LirType)> {
        let unit_lty = self.bitfield_unit_lty(bf)?;
        let unit_bits = bits_of_lir(unit_lty);
        if bf.bit_offset + bf.bit_width > unit_bits {
            return Err(unsupported_type(format!(
                "bitfield range {}..{} exceeds its {unit_bits}-bit storage unit",
                bf.bit_offset,
                bf.bit_offset + bf.bit_width
            )));
        }
        match self.kind(fty)? {
            TypeKind::Bool => Ok((unit_lty, 1, false, LirType::Bool)),
            TypeKind::Int { width, signed } => {
                let field_bits = u32::from(width.bits());
                if bf.bit_width > field_bits {
                    return Err(unsupported_type(format!(
                        "bitfield width {} exceeds its declared {field_bits}-bit type",
                        bf.bit_width
                    )));
                }
                let field_lty = self.lir_ty(fty)?;
                Ok((unit_lty, field_bits, *signed, field_lty))
            }
            other => Err(unsupported_type(format!(
                "bitfield of type {other:?} is not lowerable to LIR"
            ))),
        }
    }

    pub(super) fn load_bitfield(
        &mut self,
        base: Reg,
        bf: BitFieldSpec,
        fty: TypeId,
    ) -> DiagnosticResult<Reg> {
        let (unit_lty, field_bits, _field_signed, field_lty) = self.bitfield_parts(bf, fty)?;
        if bf.bit_width == 0 {
            return Ok(self.const_zero(field_lty));
        }
        let unit_bits = bits_of_lir(unit_lty);
        let unit_mask = width_mask(unit_bits);
        let field_mask = width_mask(bf.bit_width);
        let addr = self.gep_const(base, bf.storage_unit_offset);
        let mut val = self.fresh();
        self.emit(LirInst::Load {
            dst: val,
            ty: unit_lty,
            addr,
        });
        if bf.bit_offset != 0 {
            let shift = self.const_int(unit_lty, u64::from(bf.bit_offset));
            val = self.bitop(BinOpKind::Shr, unit_lty, val, shift);
        }
        if field_mask != unit_mask {
            let mask = self.const_int(unit_lty, field_mask);
            val = self.bitop(BinOpKind::And, unit_lty, val, mask);
        }
        if field_lty == LirType::Bool {
            let one = self.const_int(unit_lty, 1);
            let low = self.bitop(BinOpKind::And, unit_lty, val, one);
            let zero = self.const_int(unit_lty, 0);
            let dst = self.fresh();
            self.emit(LirInst::Cmp {
                dst,
                op: CmpOpKind::Ne,
                ty: unit_lty,
                lhs: low,
                rhs: zero,
            });
            return Ok(dst);
        }
        let mut val = self.bitcast_int(val, unit_lty, field_lty);
        if bf.signed && bf.bit_width < field_bits {
            let shift = self.const_int(field_lty, u64::from(field_bits - bf.bit_width));
            val = self.bitop(BinOpKind::Shl, field_lty, val, shift);
            val = self.bitop(BinOpKind::Shr, field_lty, val, shift);
        }
        Ok(val)
    }

    pub(super) fn store_bitfield(
        &mut self,
        base: Reg,
        src: Reg,
        bf: BitFieldSpec,
        fty: TypeId,
    ) -> DiagnosticResult<()> {
        let (unit_lty, _field_bits, _field_signed, field_lty) = self.bitfield_parts(bf, fty)?;
        if bf.bit_width == 0 {
            return Ok(());
        }
        let unit_bits = bits_of_lir(unit_lty);
        let unit_mask = width_mask(unit_bits);
        let field_mask = width_mask(bf.bit_width);
        let addr = self.gep_const(base, bf.storage_unit_offset);
        let old = self.fresh();
        self.emit(LirInst::Load {
            dst: old,
            ty: unit_lty,
            addr,
        });
        let raw = if field_lty == LirType::Bool {
            let dst = self.fresh();
            self.emit(LirInst::Cast {
                dst,
                kind: CastKind::Zext,
                from: LirType::Bool,
                to: unit_lty,
                src,
            });
            dst
        } else {
            self.bitcast_int(src, field_lty, unit_lty)
        };
        let mask = self.const_int(unit_lty, field_mask);
        let mut bits = self.bitop(BinOpKind::And, unit_lty, raw, mask);
        if bf.bit_offset != 0 {
            let shift = self.const_int(unit_lty, u64::from(bf.bit_offset));
            bits = self.bitop(BinOpKind::Shl, unit_lty, bits, shift);
        }
        let clear_mask = !(field_mask << bf.bit_offset) & unit_mask;
        let clear = self.const_int(unit_lty, clear_mask);
        let cleared = self.bitop(BinOpKind::And, unit_lty, old, clear);
        let merged = self.bitop(BinOpKind::Or, unit_lty, cleared, bits);
        self.emit(LirInst::Store {
            ty: unit_lty,
            addr,
            src: merged,
        });
        Ok(())
    }
}

fn bits_of_lir(ty: LirType) -> u32 {
    match ty {
        LirType::Bool => 1,
        LirType::I8 | LirType::U8 => 8,
        LirType::I16 | LirType::U16 => 16,
        LirType::I32 | LirType::U32 | LirType::F32 => 32,
        LirType::I64 | LirType::U64 | LirType::F64 | LirType::Ptr => 64,
        LirType::Dyn | LirType::Slice => 64,
    }
}

fn width_mask(bits: u32) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1_u64 << bits) - 1
    }
}
