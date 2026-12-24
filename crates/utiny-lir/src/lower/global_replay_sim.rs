//! r18-c95: body-level instruction simulator for the narrow WholeProgram
//! entry replay. Tracks integer constants, safe-cell pointers, bounded element
//! pointers and pointer-array metadata so every index/offset is a known,
//! non-negative constant within the recorded literal/array length.

use std::collections::{BTreeMap, BTreeSet};

use super::global_replay_read_fn::EntryReject;
use super::global_replay_read_types::{
    CellLoadKind, ElemKind, Val, array_elem_kind, cast_const, cell_load_kind, const_index,
    fold_int_op, int_const, target_scalar,
};
use super::global_replay_shape::{SafeKind, SafeShape};
use super::*;

pub(super) struct Sim<'a> {
    mutable: &'a BTreeSet<String>,
    cell_ids: BTreeMap<&'a str, usize>,
    cells: Vec<&'a SafeShape>,
    inits: &'a [usize],
    table: &'a TypeTable,
}

impl<'a> Sim<'a> {
    pub(super) fn new(
        mutable: &'a BTreeSet<String>,
        safe: &'a BTreeMap<String, SafeShape>,
        inits: &'a [usize],
        table: &'a TypeTable,
    ) -> Self {
        let mut cell_ids = BTreeMap::new();
        let mut cells = Vec::new();
        for (name, shape) in safe {
            cell_ids.insert(name.as_str(), cells.len());
            cells.push(shape);
        }
        Sim {
            mutable,
            cell_ids,
            cells,
            inits,
            table,
        }
    }

    pub(super) fn inst(
        &self,
        inst: &InstructionV2,
        stack: &mut Vec<Val>,
        slots: &mut BTreeMap<usize, Val>,
        after_global: bool,
    ) -> Result<(), EntryReject> {
        match inst {
            InstructionV2::Local(..) => Ok(()),
            InstructionV2::LoadLocal(slot) => {
                stack.push(slots.get(slot).copied().unwrap_or(Val::Clean));
                Ok(())
            }
            InstructionV2::StoreLocal(slot) => {
                let value = pop(stack)?;
                match value {
                    Val::Clean | Val::Const(_) => {
                        slots.remove(slot);
                        Ok(())
                    }
                    Val::CellPtr(id) if after_global => {
                        slots.insert(*slot, Val::CellPtr(id));
                        Ok(())
                    }
                    _ => Err(EntryReject::Shape),
                }
            }
            InstructionV2::GlobalCell { name, .. } => {
                if !self.mutable.contains(name) {
                    stack.push(Val::Clean);
                } else if let Some(&id) = self.cell_ids.get(name.as_str()) {
                    stack.push(Val::CellPtr(id));
                } else {
                    return Err(EntryReject::Cell(name.clone()));
                }
                Ok(())
            }
            InstructionV2::ConstInt { ty, bits } => {
                stack.push(int_const(self.table, *ty, *bits).map_or(Val::Clean, Val::Const));
                Ok(())
            }
            InstructionV2::ConstFloat { .. }
            | InstructionV2::ConstBool(..)
            | InstructionV2::ConstNull(..)
            | InstructionV2::ConstUnit => {
                stack.push(Val::Clean);
                Ok(())
            }
            InstructionV2::LoadPtrAt { ptr_ty, .. } => {
                let ptr = pop(stack)?;
                let out = match ptr {
                    Val::Clean => Val::Clean,
                    Val::CellPtr(id) => {
                        let kind = cell_load_kind(self.table, *ptr_ty).ok_or(EntryReject::Shape)?;
                        let shape = self.cells.get(id).copied().ok_or(EntryReject::Shape)?;
                        match kind {
                            CellLoadKind::Pointer => {
                                if shape.kind != SafeKind::Pointer || shape.literal_len == 0 {
                                    return Err(EntryReject::Shape);
                                }
                                Val::ElemPtr(shape.literal_len)
                            }
                            CellLoadKind::PtrArray => {
                                if shape.kind != SafeKind::PointerArray {
                                    return Err(EntryReject::Shape);
                                }
                                Val::PtrArray(id)
                            }
                            CellLoadKind::ScalarArray => {
                                if shape.kind != SafeKind::ScalarArray {
                                    return Err(EntryReject::Shape);
                                }
                                Val::ScalarArray(id)
                            }
                        }
                    }
                    Val::ElemPtr(bound) | Val::ElemPtrArith(bound)
                        if target_scalar(self.table, *ptr_ty) =>
                    {
                        if bound == 0 {
                            return Err(EntryReject::Shape);
                        }
                        Val::Clean
                    }
                    _ => return Err(EntryReject::Shape),
                };
                stack.push(out);
                Ok(())
            }
            InstructionV2::PtrAddAt { .. } => {
                let offset = pop(stack)?;
                let base = pop(stack)?;
                let idx = const_index(offset).ok_or(EntryReject::Shape)?;
                let out = match base {
                    Val::Clean => Val::Clean,
                    Val::ElemPtr(bound) | Val::ElemPtrArith(bound) => {
                        if idx >= bound {
                            return Err(EntryReject::Shape);
                        }
                        Val::ElemPtrArith(bound - idx)
                    }
                    _ => return Err(EntryReject::Shape),
                };
                stack.push(out);
                Ok(())
            }
            InstructionV2::IndexArrayAt { ty, .. } => {
                let index = pop(stack)?;
                let array = pop(stack)?;
                let idx = const_index(index).ok_or(EntryReject::Shape)?;
                let elem = array_elem_kind(self.table, *ty);
                let out = match (array, elem) {
                    (Val::Clean, _) => Val::Clean,
                    (Val::PtrArray(id) | Val::CellPtr(id), Some(ElemKind::Pointer)) => {
                        self.elem_ptr_at(id, idx)?
                    }
                    (Val::ScalarArray(id) | Val::CellPtr(id), Some(ElemKind::Scalar)) => {
                        self.scalar_index(id, idx)?
                    }
                    (Val::ElemPtr(bound) | Val::ElemPtrArith(bound), Some(ElemKind::Scalar)) => {
                        if idx >= bound {
                            return Err(EntryReject::Shape);
                        }
                        Val::Clean
                    }
                    _ => return Err(EntryReject::Shape),
                };
                stack.push(out);
                Ok(())
            }
            InstructionV2::CastAt { to, .. } => {
                let value = pop(stack)?;
                let out = match value {
                    Val::Clean => Val::Clean,
                    Val::Const(v) => cast_const(self.table, *to, v).map_or(Val::Clean, Val::Const),
                    _ => return Err(EntryReject::Shape),
                };
                stack.push(out);
                Ok(())
            }
            InstructionV2::CompareAt { .. } => {
                let rhs = pop(stack)?;
                let lhs = pop(stack)?;
                if !lhs.is_scalar() || !rhs.is_scalar() {
                    return Err(EntryReject::Shape);
                }
                stack.push(Val::Clean);
                Ok(())
            }
            InstructionV2::IntOpAt { op, .. } => {
                let arity = if matches!(op, IntOp::Neg | IntOp::BitNot) {
                    1
                } else {
                    2
                };
                let mut values = Vec::with_capacity(arity);
                for _ in 0..arity {
                    let value = pop(stack)?;
                    if !value.is_scalar() {
                        return Err(EntryReject::Shape);
                    }
                    values.push(value);
                }
                values.reverse();
                let out = if values.iter().all(|v| matches!(v, Val::Const(_))) {
                    let nums: Vec<i128> = values
                        .iter()
                        .map(|v| match v {
                            Val::Const(n) => *n,
                            _ => 0,
                        })
                        .collect();
                    fold_int_op(*op, &nums).map_or(Val::Clean, Val::Const)
                } else {
                    Val::Clean
                };
                stack.push(out);
                Ok(())
            }
            InstructionV2::FloatOpAt { op, .. } => {
                let arity = if matches!(op, FloatOp::Neg) { 1 } else { 2 };
                for _ in 0..arity {
                    if !pop(stack)?.is_scalar() {
                        return Err(EntryReject::Shape);
                    }
                }
                stack.push(Val::Clean);
                Ok(())
            }
            InstructionV2::Drop => {
                if !pop(stack)?.is_scalar() {
                    return Err(EntryReject::Shape);
                }
                Ok(())
            }
            InstructionV2::CallDirect { function } => {
                if !self.inits.contains(function) || stack.iter().any(|v| *v != Val::Clean) {
                    return Err(EntryReject::Shape);
                }
                Ok(())
            }
            _ => Err(EntryReject::Shape),
        }
    }

    fn elem_ptr_at(&self, id: usize, idx: u64) -> Result<Val, EntryReject> {
        let shape = self.cells.get(id).copied().ok_or(EntryReject::Shape)?;
        if shape.kind != SafeKind::PointerArray || idx >= shape.array_len {
            return Err(EntryReject::Shape);
        }
        let bound = *shape
            .elem_lens
            .get(idx as usize)
            .ok_or(EntryReject::Shape)?;
        if bound == 0 {
            return Err(EntryReject::Shape);
        }
        Ok(Val::ElemPtr(bound))
    }

    fn scalar_index(&self, id: usize, idx: u64) -> Result<Val, EntryReject> {
        let shape = self.cells.get(id).copied().ok_or(EntryReject::Shape)?;
        if shape.kind != SafeKind::ScalarArray || idx >= shape.array_len {
            return Err(EntryReject::Shape);
        }
        Ok(Val::Clean)
    }
}

fn pop(stack: &mut Vec<Val>) -> Result<Val, EntryReject> {
    stack.pop().ok_or(EntryReject::Shape)
}
