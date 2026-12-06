//! Set operations (add, discard, union, intersection, difference).

use super::*;

use super::errors::dyn_type_err;
use crate::v2::inst::{DynBinaryOp, DynContainerOp};
use crate::v2::vm::VmValue;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};

impl DynArena {
    pub(super) fn eval_set_op(
        &mut self,
        op: DynContainerOp,
        args: Vec<DynVal>,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<VmValue>> {
        match op {
            DynContainerOp::SetAdd => {
                let DynVal::Set(id) = args[0] else {
                    return Err(dyn_type_err("SetAdd requires set", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                self.charge(1, source)?;
                if let Some(entries) = self.set_mut(id) {
                    if !entries.iter().any(|(ehk, _)| *ehk == hk) {
                        entries.push((hk, args[1].clone()));
                    }
                }
                Ok(None)
            }
            DynContainerOp::SetDiscard => {
                let DynVal::Set(id) = args[0] else {
                    return Err(dyn_type_err("SetDiscard requires set", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                if let Some(entries) = self.set_mut(id) {
                    if let Some(p) = entries.iter().position(|(ehk, _)| *ehk == hk) {
                        entries.remove(p);
                    }
                }
                Ok(None)
            }
            DynContainerOp::SetUnion => self
                .eval_bitop(DynBinaryOp::BitOr, args[0].clone(), args[1].clone(), source)
                .map(|v| Some(VmValue::Dyn(v))),
            DynContainerOp::SetInter => self
                .eval_bitop(
                    DynBinaryOp::BitAnd,
                    args[0].clone(),
                    args[1].clone(),
                    source,
                )
                .map(|v| Some(VmValue::Dyn(v))),
            DynContainerOp::SetDiff => self
                .eval_sub(args[0].clone(), args[1].clone(), source)
                .map(|v| Some(VmValue::Dyn(v))),
            _ => unreachable!("non-set operation in set family"),
        }
    }
}
