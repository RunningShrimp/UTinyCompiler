use super::support::{TypedReg, invalid};

use super::*;

impl Lowerer<'_> {
    /// Lowers the IR v2 tagged-enum family onto stack memory: a u32 tag at
    /// offset 0 and the variant payload fields packed after it. No new LIR
    /// instruction is needed; the tag is a Load, the guard a Cmp plus
    /// `guard`, and payload extraction a Load/memcpy at a constant offset.
    pub(super) fn lower_inst_enum(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::MakeTaggedEnum { ty, variant_idx } => {
                let (tag, payload) = self.tagged_variant(*ty, *variant_idx)?;
                let mut vals = Vec::with_capacity(payload.len());
                for _ in 0..payload.len() {
                    vals.push(self.pop(stack, "MakeTaggedEnum")?);
                }
                vals.reverse();
                let base = self.alloca_value(*ty)?;
                let tag_reg = self.const_int(LirType::U32, u64::from(tag));
                let tag_addr = self.gep_const(base, 0);
                self.emit(LirInst::Store {
                    ty: LirType::U32,
                    addr: tag_addr,
                    src: tag_reg,
                });
                let mut off = 4;
                for (pty, v) in payload.iter().zip(vals.iter()) {
                    let addr = self.gep_const(base, off);
                    self.store_value(*pty, addr, v.reg)?;
                    off += self.size_of(*pty)?;
                }
                stack.push(TypedReg { reg: base, ty: *ty });
            }
            InstructionV2::TaggedEnumTag { ty } => {
                self.tagged_variants(*ty)?;
                let base = self.pop(stack, "TaggedEnumTag")?;
                let addr = self.gep_const(base.reg, 0);
                let tag = self.load_value(self.table.u32_id(), addr)?;
                stack.push(TypedReg {
                    reg: tag,
                    ty: self.table.u32_id(),
                });
            }
            InstructionV2::TaggedEnumPayloadAt {
                ty,
                variant_idx,
                field_idx,
                ..
            } => {
                let (tag, payload) = self.tagged_variant(*ty, *variant_idx)?;
                let field_ty = *payload.get(*field_idx).ok_or_else(|| {
                    invalid(
                        "E-IR-FIELD",
                        format!("tagged enum payload field {field_idx} is out of bounds"),
                    )
                })?;
                let base = self.pop(stack, "TaggedEnumPayloadAt")?;
                let addr = self.gep_const(base.reg, 0);
                let actual = self.load_value(self.table.u32_id(), addr)?;
                let expected = self.const_int(LirType::U32, u64::from(tag));
                let cond = self.fresh();
                self.emit(LirInst::Cmp {
                    dst: cond,
                    op: CmpOpKind::Eq,
                    ty: LirType::U32,
                    lhs: actual,
                    rhs: expected,
                });
                self.guard(cond, "E-VM-ENUM-TAG");
                let mut off = 4;
                for pty in payload.iter().take(*field_idx) {
                    off += self.size_of(*pty)?;
                }
                let value_addr = self.gep_const(base.reg, off);
                let value = self.load_value(field_ty, value_addr)?;
                stack.push(TypedReg {
                    reg: value,
                    ty: field_ty,
                });
            }
            _ => unreachable!("lower_inst_enum handles only tagged enum instructions"),
        }
        Ok(())
    }

    fn tagged_variants(&self, ty: TypeId) -> DiagnosticResult<Vec<(u32, Vec<TypeId>)>> {
        match self.kind(ty)? {
            TypeKind::TaggedEnum { variants, .. } => Ok(variants
                .iter()
                .map(|v| (v.tag, v.payload.clone()))
                .collect()),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected a tagged enum type, got {other:?}"),
            )),
        }
    }

    fn tagged_variant(
        &self,
        ty: TypeId,
        variant_idx: usize,
    ) -> DiagnosticResult<(u32, Vec<TypeId>)> {
        self.tagged_variants(ty)?
            .into_iter()
            .nth(variant_idx)
            .ok_or_else(|| {
                invalid(
                    "E-IR-FIELD",
                    format!("tagged enum variant {variant_idx} is out of bounds"),
                )
            })
    }
}
