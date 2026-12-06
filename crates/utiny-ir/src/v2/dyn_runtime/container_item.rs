//! Item assignment and deletion on lists and dictionaries.

use super::*;

use super::errors::dyn_type_err;
use super::numeric::dyn_as_i64;
use super::slices::resolve_seq_index;
use crate::v2::inst::DynContainerOp;
use crate::v2::vm::VmValue;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};

impl DynArena {
    pub(super) fn eval_item_op(
        &mut self,
        op: DynContainerOp,
        args: Vec<DynVal>,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<VmValue>> {
        match op {
            DynContainerOp::SetItem => {
                match &args[0] {
                    DynVal::List(id) => {
                        let idx = dyn_as_i64(&args[1], source)?;
                        let len = self.list(*id).map_or(0, Vec::len);
                        let pos = resolve_seq_index(idx, len, source)?;
                        if let Some(list) = self.list_mut(*id) {
                            list[pos] = args[2].clone();
                        }
                    }
                    DynVal::Dict(id) => {
                        let hk = to_hash_key(&args[1], source)?;
                        self.charge(1, source)?;
                        if let Some(entries) = self.dict_mut(*id) {
                            if let Some(slot) = entries.iter_mut().find(|(ehk, _, _)| *ehk == hk) {
                                slot.2 = args[2].clone();
                            } else {
                                entries.push((hk, args[1].clone(), args[2].clone()));
                            }
                        }
                    }
                    _ => {
                        return Err(dyn_type_err(
                            "object does not support item assignment",
                            source,
                        ));
                    }
                }
                Ok(None)
            }
            DynContainerOp::DelItem => {
                match &args[0] {
                    DynVal::List(id) => {
                        let idx = dyn_as_i64(&args[1], source)?;
                        let len = self.list(*id).map_or(0, Vec::len);
                        let pos = resolve_seq_index(idx, len, source)?;
                        if let Some(list) = self.list_mut(*id) {
                            list.remove(pos);
                        }
                    }
                    DynVal::Dict(id) => {
                        let hk = to_hash_key(&args[1], source)?;
                        if let Some(entries) = self.dict_mut(*id) {
                            let pos = entries
                                .iter()
                                .position(|(ehk, _, _)| *ehk == hk)
                                .ok_or_else(|| dyn_type_err("KeyError on del", source))?;
                            entries.remove(pos);
                        }
                    }
                    _ => {
                        return Err(dyn_type_err(
                            "object does not support item deletion",
                            source,
                        ));
                    }
                }
                Ok(None)
            }
            _ => unreachable!("non-item operation in item family"),
        }
    }
}
