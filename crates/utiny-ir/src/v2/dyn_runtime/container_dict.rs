//! Dictionary operations (keys, values, items, default, pop, update).

use super::*;

use super::errors::dyn_type_err;
use crate::v2::inst::DynContainerOp;
use crate::v2::vm::VmValue;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};

impl DynArena {
    pub(super) fn eval_dict_op(
        &mut self,
        op: DynContainerOp,
        args: Vec<DynVal>,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<VmValue>> {
        match op {
            DynContainerOp::DictKeys => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictKeys requires dict", source));
                };
                let keys: Vec<DynVal> = self
                    .dict(id)
                    .map(|e| e.iter().map(|(_, k, _)| k.clone()).collect())
                    .unwrap_or_default();
                let lid = self.new_list(keys, source)?;
                Ok(Some(VmValue::Dyn(DynVal::List(lid))))
            }
            DynContainerOp::DictValues => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictValues requires dict", source));
                };
                let vals: Vec<DynVal> = self
                    .dict(id)
                    .map(|e| e.iter().map(|(_, _, v)| v.clone()).collect())
                    .unwrap_or_default();
                let lid = self.new_list(vals, source)?;
                Ok(Some(VmValue::Dyn(DynVal::List(lid))))
            }
            DynContainerOp::DictItems => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictItems requires dict", source));
                };
                let items: Vec<DynVal> = self
                    .dict(id)
                    .map(|e| {
                        e.iter()
                            .map(|(_, k, v)| DynVal::Tuple(vec![k.clone(), v.clone()]))
                            .collect()
                    })
                    .unwrap_or_default();
                let lid = self.new_list(items, source)?;
                Ok(Some(VmValue::Dyn(DynVal::List(lid))))
            }
            DynContainerOp::DictGetDefault => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictGetDefault requires dict", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                let found = self
                    .dict(id)
                    .and_then(|e| e.iter().find(|(ehk, _, _)| *ehk == hk))
                    .map(|(_, _, v)| v.clone())
                    .unwrap_or_else(|| args[2].clone());
                Ok(Some(VmValue::Dyn(found)))
            }
            DynContainerOp::DictPop => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictPop requires dict", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                let removed = self.dict_mut(id).and_then(|e| {
                    e.iter()
                        .position(|(ehk, _, _)| *ehk == hk)
                        .map(|p| e.remove(p).2)
                });
                Ok(Some(VmValue::Dyn(
                    removed.unwrap_or_else(|| args[2].clone()),
                )))
            }
            DynContainerOp::DictUpdate => {
                let DynVal::Dict(id) = args[0] else {
                    return Err(dyn_type_err("DictUpdate requires dict", source));
                };
                let DynVal::Dict(other_id) = args[1] else {
                    return Err(dyn_type_err("DictUpdate source must be dict", source));
                };
                let other_entries = self.dict(other_id).cloned().unwrap_or_default();
                self.charge(other_entries.len(), source)?;
                if let Some(dst) = self.dict_mut(id) {
                    for (hk, k, v) in other_entries {
                        if let Some(slot) = dst.iter_mut().find(|(ehk, _, _)| *ehk == hk) {
                            slot.2 = v;
                        } else {
                            dst.push((hk, k, v));
                        }
                    }
                }
                Ok(None)
            }
            _ => unreachable!("non-dict operation in dict family"),
        }
    }
}
