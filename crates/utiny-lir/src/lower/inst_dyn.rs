use super::support::{TypedReg, invalid};

use super::*;
use utiny_ir::v2::inst::{DynBinaryOp, DynContainerOp, DynUnaryOp};

fn unary_op(op: DynUnaryOp) -> LirDynUnaryOp {
    match op {
        DynUnaryOp::Neg => LirDynUnaryOp::Neg,
        DynUnaryOp::Pos => LirDynUnaryOp::Pos,
        DynUnaryOp::BitNot => LirDynUnaryOp::BitNot,
        DynUnaryOp::Not => LirDynUnaryOp::Not,
        DynUnaryOp::Truthy => LirDynUnaryOp::Truthy,
        DynUnaryOp::TypeTag => LirDynUnaryOp::TypeTag,
        DynUnaryOp::Len => LirDynUnaryOp::Len,
        DynUnaryOp::ToStr => LirDynUnaryOp::ToStr,
        DynUnaryOp::Repr => LirDynUnaryOp::Repr,
        DynUnaryOp::Clone => LirDynUnaryOp::Clone,
    }
}

fn binary_op(op: DynBinaryOp) -> LirDynBinaryOp {
    match op {
        DynBinaryOp::Add => LirDynBinaryOp::Add,
        DynBinaryOp::Sub => LirDynBinaryOp::Sub,
        DynBinaryOp::Mul => LirDynBinaryOp::Mul,
        DynBinaryOp::TrueDiv => LirDynBinaryOp::TrueDiv,
        DynBinaryOp::FloorDiv => LirDynBinaryOp::FloorDiv,
        DynBinaryOp::Mod => LirDynBinaryOp::Mod,
        DynBinaryOp::Pow => LirDynBinaryOp::Pow,
        DynBinaryOp::BitAnd => LirDynBinaryOp::BitAnd,
        DynBinaryOp::BitOr => LirDynBinaryOp::BitOr,
        DynBinaryOp::BitXor => LirDynBinaryOp::BitXor,
        DynBinaryOp::Shl => LirDynBinaryOp::Shl,
        DynBinaryOp::Shr => LirDynBinaryOp::Shr,
        DynBinaryOp::Eq => LirDynBinaryOp::Eq,
        DynBinaryOp::Ne => LirDynBinaryOp::Ne,
        DynBinaryOp::Lt => LirDynBinaryOp::Lt,
        DynBinaryOp::Le => LirDynBinaryOp::Le,
        DynBinaryOp::Gt => LirDynBinaryOp::Gt,
        DynBinaryOp::Ge => LirDynBinaryOp::Ge,
        DynBinaryOp::Is => LirDynBinaryOp::Is,
        DynBinaryOp::Contains => LirDynBinaryOp::Contains,
        DynBinaryOp::GetItem => LirDynBinaryOp::GetItem,
    }
}

fn container_op(op: DynContainerOp) -> LirDynContainerOp {
    match op {
        DynContainerOp::MakeTuple => LirDynContainerOp::MakeTuple,
        DynContainerOp::MakeList => LirDynContainerOp::MakeList,
        DynContainerOp::MakeSet => LirDynContainerOp::MakeSet,
        DynContainerOp::MakeDict => LirDynContainerOp::MakeDict,
        DynContainerOp::MakeObject { class_id } => LirDynContainerOp::MakeObject { class_id },
        DynContainerOp::ListPush => LirDynContainerOp::ListPush,
        DynContainerOp::ListPop => LirDynContainerOp::ListPop,
        DynContainerOp::ListExtend => LirDynContainerOp::ListExtend,
        DynContainerOp::ListInsert => LirDynContainerOp::ListInsert,
        DynContainerOp::ListRemove => LirDynContainerOp::ListRemove,
        DynContainerOp::ListReverse => LirDynContainerOp::ListReverse,
        DynContainerOp::ListSort => LirDynContainerOp::ListSort,
        DynContainerOp::SliceGet => LirDynContainerOp::SliceGet,
        DynContainerOp::SliceSet => LirDynContainerOp::SliceSet,
        DynContainerOp::SetItem => LirDynContainerOp::SetItem,
        DynContainerOp::DelItem => LirDynContainerOp::DelItem,
        DynContainerOp::DictKeys => LirDynContainerOp::DictKeys,
        DynContainerOp::DictValues => LirDynContainerOp::DictValues,
        DynContainerOp::DictItems => LirDynContainerOp::DictItems,
        DynContainerOp::DictGetDefault => LirDynContainerOp::DictGetDefault,
        DynContainerOp::DictPop => LirDynContainerOp::DictPop,
        DynContainerOp::DictUpdate => LirDynContainerOp::DictUpdate,
        DynContainerOp::SetAdd => LirDynContainerOp::SetAdd,
        DynContainerOp::SetDiscard => LirDynContainerOp::SetDiscard,
        DynContainerOp::SetUnion => LirDynContainerOp::SetUnion,
        DynContainerOp::SetInter => LirDynContainerOp::SetInter,
        DynContainerOp::SetDiff => LirDynContainerOp::SetDiff,
        DynContainerOp::ObjClassId => LirDynContainerOp::ObjClassId,
        DynContainerOp::ObjGetAttr => LirDynContainerOp::ObjGetAttr,
        DynContainerOp::ObjSetAttr => LirDynContainerOp::ObjSetAttr,
        DynContainerOp::ObjHasAttr => LirDynContainerOp::ObjHasAttr,
        DynContainerOp::ObjDelAttr => LirDynContainerOp::ObjDelAttr,
        DynContainerOp::ObjAttrsDict => LirDynContainerOp::ObjAttrsDict,
        DynContainerOp::CallDyn => LirDynContainerOp::CallDyn,
    }
}

impl Lowerer<'_> {
    /// Pops `n` operands and restores their push order.
    fn pop_args(
        &self,
        stack: &mut Vec<TypedReg>,
        n: usize,
        what: &str,
    ) -> DiagnosticResult<Vec<Reg>> {
        let mut args = Vec::with_capacity(n);
        for _ in 0..n {
            args.push(self.pop(stack, what)?.reg);
        }
        args.reverse();
        Ok(args)
    }

    fn lir_type_id(&self, ty: LirType) -> DiagnosticResult<TypeId> {
        match ty {
            LirType::Bool => Ok(self.table.bool_id()),
            LirType::I32 => Ok(self.table.i32_id()),
            LirType::I64 => Ok(self.table.i64_id()),
            LirType::Dyn => self.dyn_value_id(),
            other => Err(invalid(
                "E-IR-DYN",
                format!("dynamic operator produces unsupported LIR type {other:?}"),
            )),
        }
    }

    pub(super) fn lower_inst_dyn(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::DynBox { .. } => {
                let src = self.pop(stack, "DynBox")?;
                let dst = self.fresh();
                self.emit(LirInst::DynBox { dst, src: src.reg });
                let ty = self.dyn_value_id()?;
                stack.push(TypedReg { reg: dst, ty });
            }
            InstructionV2::DynUnboxAt { to_ty, .. } => {
                let src = self.pop(stack, "DynUnboxAt")?;
                let lty = self.lir_ty(*to_ty)?;
                let dst = self.fresh();
                self.emit(LirInst::DynUnbox {
                    dst,
                    to: lty,
                    src: src.reg,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *to_ty,
                });
            }
            InstructionV2::DynUnaryAt { op, .. } => {
                let src = self.pop(stack, "DynUnaryAt")?;
                let dst = self.fresh();
                let op = unary_op(*op);
                self.emit(LirInst::DynUnary {
                    dst,
                    op,
                    src: src.reg,
                });
                let ty = match op {
                    LirDynUnaryOp::Truthy => self.table.bool_id(),
                    LirDynUnaryOp::TypeTag => self.table.i32_id(),
                    LirDynUnaryOp::Len => self.table.i64_id(),
                    LirDynUnaryOp::ToStr | LirDynUnaryOp::Repr => self.table.string_id(),
                    _ => self.dyn_value_id()?,
                };
                stack.push(TypedReg { reg: dst, ty });
            }
            InstructionV2::DynBinaryAt { op, .. } => {
                let rhs = self.pop(stack, "DynBinaryAt")?;
                let lhs = self.pop(stack, "DynBinaryAt")?;
                let dst = self.fresh();
                self.emit(LirInst::DynBinary {
                    dst,
                    op: binary_op(*op),
                    lhs: lhs.reg,
                    rhs: rhs.reg,
                });
                let ty = if binary_op(*op).result_ty() == LirType::Bool {
                    self.table.bool_id()
                } else {
                    self.dyn_value_id()?
                };
                stack.push(TypedReg { reg: dst, ty });
            }
            InstructionV2::DynContainerAt { op, arity, .. } => {
                let lir_op = container_op(*op);
                let n = self.container_operand_count(lir_op, *arity)?;
                let args = self.pop_args(stack, n, "DynContainerAt")?;
                let dst = match lir_op.result_ty() {
                    Some(ty) => {
                        let dst = self.fresh();
                        stack.push(TypedReg {
                            reg: dst,
                            ty: self.lir_type_id(ty)?,
                        });
                        Some(dst)
                    }
                    None => None,
                };
                self.emit(LirInst::DynContainer {
                    dst,
                    op: lir_op,
                    args,
                });
            }
            _ => unreachable!("lower_inst_dyn handles only dynamic instructions"),
        }
        Ok(())
    }

    fn container_operand_count(
        &self,
        op: LirDynContainerOp,
        arity: usize,
    ) -> DiagnosticResult<usize> {
        let count = match op {
            LirDynContainerOp::MakeTuple
            | LirDynContainerOp::MakeList
            | LirDynContainerOp::MakeSet => arity,
            LirDynContainerOp::MakeDict => arity
                .checked_mul(2)
                .ok_or_else(|| invalid("E-IR-DYN", "MakeDict arity overflow"))?,
            LirDynContainerOp::MakeObject { .. } => {
                if arity != 0 {
                    return Err(invalid("E-IR-DYN", "MakeObject requires arity 0"));
                }
                0
            }
            LirDynContainerOp::ListPush
            | LirDynContainerOp::ListExtend
            | LirDynContainerOp::ListRemove
            | LirDynContainerOp::DelItem
            | LirDynContainerOp::DictUpdate
            | LirDynContainerOp::SetAdd
            | LirDynContainerOp::SetDiscard
            | LirDynContainerOp::ObjDelAttr
            | LirDynContainerOp::SetUnion
            | LirDynContainerOp::SetInter
            | LirDynContainerOp::SetDiff
            | LirDynContainerOp::ObjGetAttr
            | LirDynContainerOp::ObjHasAttr => 2,
            LirDynContainerOp::ListPop
            | LirDynContainerOp::DictKeys
            | LirDynContainerOp::DictValues
            | LirDynContainerOp::DictItems
            | LirDynContainerOp::ObjAttrsDict
            | LirDynContainerOp::ListReverse
            | LirDynContainerOp::ListSort
            | LirDynContainerOp::ObjClassId => 1,
            LirDynContainerOp::ListInsert
            | LirDynContainerOp::SetItem
            | LirDynContainerOp::ObjSetAttr
            | LirDynContainerOp::DictGetDefault
            | LirDynContainerOp::DictPop => 3,
            LirDynContainerOp::SliceGet => 4,
            LirDynContainerOp::SliceSet => 5,
            LirDynContainerOp::CallDyn => arity
                .checked_add(1)
                .ok_or_else(|| invalid("E-IR-DYN", "CallDyn arity overflow"))?,
        };
        Ok(count)
    }
}
