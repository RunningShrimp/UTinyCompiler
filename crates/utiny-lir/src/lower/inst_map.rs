use super::support::{TypedReg, invalid, unsupported_type};

use super::*;

impl Lowerer<'_> {
    /// The key and value `TypeId` of a map type.
    fn map_parts(&self, ty: TypeId) -> DiagnosticResult<(TypeId, TypeId)> {
        match self.kind(ty)? {
            TypeKind::Map { key, value } => Ok((*key, *value)),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected a map type, got {other:?}"),
            )),
        }
    }

    /// Lower the IR v2 map family onto the opaque LIR map handle.
    ///
    /// `MapGetAt` pushes the value and then an `ok` bool; LIR has one
    /// definition per instruction, so two instructions read the same unchanged
    /// map: `Get` produces the value and `Has` produces the bool.
    /// `MapEntriesAt` likewise emits `Keys` then `Values`.
    pub(super) fn lower_inst_map(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::MapMake { map_ty } => {
                self.map_parts(*map_ty)?;
                let dst = self.fresh();
                self.emit(LirInst::Map {
                    dst: Some(dst),
                    op: LirMapOp::Make,
                    args: Vec::new(),
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *map_ty,
                });
            }
            InstructionV2::MapGetAt { map_ty, .. } => {
                let (_, value_ty) = self.map_parts(*map_ty)?;
                let value = self.lir_ty(value_ty)?;
                let key = self.pop(stack, "map get key")?;
                let map = self.pop(stack, "map get source")?;
                let dst = self.fresh();
                self.emit(LirInst::Map {
                    dst: Some(dst),
                    op: LirMapOp::Get { value },
                    args: vec![map.reg, key.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: value_ty,
                });
                let ok = self.fresh();
                self.emit(LirInst::Map {
                    dst: Some(ok),
                    op: LirMapOp::Has,
                    args: vec![map.reg, key.reg],
                });
                stack.push(TypedReg {
                    reg: ok,
                    ty: self.table.bool_id(),
                });
            }
            InstructionV2::MapSetAt { map_ty, .. } => {
                self.map_parts(*map_ty)?;
                let value = self.pop(stack, "map set value")?;
                let key = self.pop(stack, "map set key")?;
                let map = self.pop(stack, "map set target")?;
                self.emit(LirInst::Map {
                    dst: None,
                    op: LirMapOp::Set,
                    args: vec![map.reg, key.reg, value.reg],
                });
            }
            InstructionV2::MapDeleteAt { map_ty, .. } => {
                self.map_parts(*map_ty)?;
                let key = self.pop(stack, "map delete key")?;
                let map = self.pop(stack, "map delete target")?;
                self.emit(LirInst::Map {
                    dst: None,
                    op: LirMapOp::Delete,
                    args: vec![map.reg, key.reg],
                });
            }
            InstructionV2::MapLen(map_ty) => {
                self.map_parts(*map_ty)?;
                let map = self.pop(stack, "map length")?;
                let dst = self.fresh();
                self.emit(LirInst::Map {
                    dst: Some(dst),
                    op: LirMapOp::Len,
                    args: vec![map.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i64_id(),
                });
            }
            InstructionV2::MapEntriesAt {
                map_ty,
                keys_slice_ty,
                vals_slice_ty,
                ..
            } => {
                self.map_parts(*map_ty)?;
                let map = self.pop(stack, "map entries source")?;
                let keys = self.fresh();
                self.emit(LirInst::Map {
                    dst: Some(keys),
                    op: LirMapOp::Keys,
                    args: vec![map.reg],
                });
                stack.push(TypedReg {
                    reg: keys,
                    ty: *keys_slice_ty,
                });
                let vals = self.fresh();
                self.emit(LirInst::Map {
                    dst: Some(vals),
                    op: LirMapOp::Values,
                    args: vec![map.reg],
                });
                stack.push(TypedReg {
                    reg: vals,
                    ty: *vals_slice_ty,
                });
            }
            _ => {
                return Err(unsupported_type(
                    "lower_inst_map called with a non-map instruction",
                ));
            }
        }
        Ok(())
    }
}
