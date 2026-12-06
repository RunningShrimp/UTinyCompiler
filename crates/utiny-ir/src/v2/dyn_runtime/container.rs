//! Container operation dispatch and construction helpers.

use super::*;

use crate::v2::inst::DynContainerOp;
use crate::v2::vm::VmValue;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};

impl DynArena {
    pub fn eval_container_non_call(
        &mut self,
        op: DynContainerOp,
        args: Vec<DynVal>,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<VmValue>> {
        match op {
            DynContainerOp::MakeTuple
            | DynContainerOp::MakeList
            | DynContainerOp::MakeSet
            | DynContainerOp::MakeDict
            | DynContainerOp::MakeObject { .. } => self.eval_make_op(op, args, source),
            DynContainerOp::ListPush
            | DynContainerOp::ListPop
            | DynContainerOp::ListExtend
            | DynContainerOp::ListInsert
            | DynContainerOp::ListRemove
            | DynContainerOp::ListReverse
            | DynContainerOp::ListSort => self.eval_list_op(op, args, source),
            DynContainerOp::SliceGet | DynContainerOp::SliceSet => {
                self.eval_slice_op(op, args, source)
            }
            DynContainerOp::SetItem | DynContainerOp::DelItem => {
                self.eval_item_op(op, args, source)
            }
            DynContainerOp::DictKeys
            | DynContainerOp::DictValues
            | DynContainerOp::DictItems
            | DynContainerOp::DictGetDefault
            | DynContainerOp::DictPop
            | DynContainerOp::DictUpdate => self.eval_dict_op(op, args, source),
            DynContainerOp::SetAdd
            | DynContainerOp::SetDiscard
            | DynContainerOp::SetUnion
            | DynContainerOp::SetInter
            | DynContainerOp::SetDiff => self.eval_set_op(op, args, source),
            DynContainerOp::ObjClassId
            | DynContainerOp::ObjGetAttr
            | DynContainerOp::ObjSetAttr
            | DynContainerOp::ObjHasAttr
            | DynContainerOp::ObjDelAttr
            | DynContainerOp::ObjAttrsDict => self.eval_object_op(op, args, source),
            DynContainerOp::CallDyn => unreachable!("CallDyn handled directly in VM loop"),
        }
    }

    pub(super) fn eval_make_op(
        &mut self,
        op: DynContainerOp,
        args: Vec<DynVal>,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<VmValue>> {
        match op {
            DynContainerOp::MakeTuple => Ok(Some(VmValue::Dyn(DynVal::Tuple(args)))),
            DynContainerOp::MakeList => {
                let id = self.new_list(args, source)?;
                Ok(Some(VmValue::Dyn(DynVal::List(id))))
            }
            DynContainerOp::MakeSet => {
                let id = self.new_set(args, source)?;
                Ok(Some(VmValue::Dyn(DynVal::Set(id))))
            }
            DynContainerOp::MakeDict => {
                let mut pairs = Vec::with_capacity(args.len() / 2);
                let mut it = args.into_iter();
                while let (Some(k), Some(v)) = (it.next(), it.next()) {
                    pairs.push((k, v));
                }
                let id = self.new_dict(pairs, source)?;
                Ok(Some(VmValue::Dyn(DynVal::Dict(id))))
            }
            DynContainerOp::MakeObject { class_id } => {
                let obj = self.new_object(class_id, source)?;
                Ok(Some(VmValue::Dyn(obj)))
            }
            _ => unreachable!("non-constructor operation in make family"),
        }
    }
}
