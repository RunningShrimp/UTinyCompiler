//! List, slice and iteration helpers for container operations.

use super::*;
use std::cmp::Ordering;

use super::errors::dyn_type_err;
use super::numeric::{dyn_as_i64, opt_i64};
use super::slices::{clamp_slice_bound, compute_slice_indices};
use crate::v2::bigint::DetBigInt;
use crate::v2::inst::DynContainerOp;
use crate::v2::vm::VmValue;
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};

impl DynArena {
    pub(super) fn eval_list_op(
        &mut self,
        op: DynContainerOp,
        args: Vec<DynVal>,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<VmValue>> {
        match op {
            DynContainerOp::ListPush => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListPush requires list", source));
                };
                self.charge(1, source)?;
                if let Some(list) = self.list_mut(id) {
                    list.push(args[1].clone());
                }
                Ok(None)
            }
            DynContainerOp::ListPop => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListPop requires list", source));
                };
                let val = self
                    .list_mut(id)
                    .and_then(Vec::pop)
                    .ok_or_else(|| dyn_type_err("pop from empty list", source))?;
                Ok(Some(VmValue::Dyn(val)))
            }
            DynContainerOp::ListExtend => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListExtend requires list", source));
                };
                let extra = self.to_vec_items(&args[1], source)?;
                self.charge(extra.len(), source)?;
                if let Some(list) = self.list_mut(id) {
                    list.extend(extra);
                }
                Ok(None)
            }
            DynContainerOp::ListInsert => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListInsert requires list", source));
                };
                let raw_idx = dyn_as_i64(&args[1], source)?;
                self.charge(1, source)?;
                if let Some(list) = self.list_mut(id) {
                    let len = list.len() as i64;
                    let clamped = if raw_idx < 0 {
                        (len + raw_idx).max(0) as usize
                    } else {
                        raw_idx.min(len) as usize
                    };
                    list.insert(clamped, args[2].clone());
                }
                Ok(None)
            }
            DynContainerOp::ListRemove => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListRemove requires list", source));
                };
                let target = args[1].clone();
                let pos = self
                    .list(id)
                    .and_then(|l| l.iter().position(|x| self.dyn_eq(x, &target, 0)))
                    .ok_or_else(|| dyn_type_err("list.remove(x): x not in list", source))?;
                if let Some(list) = self.list_mut(id) {
                    list.remove(pos);
                }
                Ok(None)
            }
            DynContainerOp::ListReverse => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListReverse requires list", source));
                };
                if let Some(list) = self.list_mut(id) {
                    list.reverse();
                }
                Ok(None)
            }
            DynContainerOp::ListSort => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("ListSort requires list", source));
                };
                let mut items = self.list(id).cloned().unwrap_or_default();
                let mut sort_err: Option<Box<Diagnostic>> = None;
                items.sort_by(|a, b| {
                    if sort_err.is_some() {
                        return Ordering::Equal;
                    }
                    match self.dyn_cmp(a, b, source, 0) {
                        Ok(Some(ord)) => ord,
                        Ok(None) => Ordering::Equal,
                        Err(e) => {
                            sort_err = Some(e);
                            Ordering::Equal
                        }
                    }
                });
                if let Some(e) = sort_err {
                    return Err(e);
                }
                if let Some(list) = self.list_mut(id) {
                    *list = items;
                }
                Ok(None)
            }
            _ => unreachable!("non-list operation in list family"),
        }
    }

    pub(super) fn eval_slice_op(
        &mut self,
        op: DynContainerOp,
        args: Vec<DynVal>,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<VmValue>> {
        match op {
            DynContainerOp::SliceGet => {
                let start = opt_i64(&args[1], source)?;
                let stop = opt_i64(&args[2], source)?;
                let step = opt_i64(&args[3], source)?.unwrap_or(1);
                if step == 0 {
                    return Err(dyn_type_err("slice step cannot be zero", source));
                }
                let res = match &args[0] {
                    DynVal::Str(bytes) => {
                        let chars: Vec<char> = String::from_utf8_lossy(bytes).chars().collect();
                        let idxs = compute_slice_indices(chars.len(), start, stop, step);
                        let s: String = idxs.into_iter().map(|i| chars[i]).collect();
                        DynVal::Str(s.into_bytes())
                    }
                    DynVal::Bytes(bytes) => {
                        let idxs = compute_slice_indices(bytes.len(), start, stop, step);
                        DynVal::Bytes(idxs.into_iter().map(|i| bytes[i]).collect())
                    }
                    DynVal::Tuple(items) => {
                        let idxs = compute_slice_indices(items.len(), start, stop, step);
                        DynVal::Tuple(idxs.into_iter().map(|i| items[i].clone()).collect())
                    }
                    DynVal::List(id) => {
                        let items = self.list(*id).cloned().unwrap_or_default();
                        let idxs = compute_slice_indices(items.len(), start, stop, step);
                        let out: Vec<DynVal> = idxs.into_iter().map(|i| items[i].clone()).collect();
                        let nid = self.new_list(out, source)?;
                        DynVal::List(nid)
                    }
                    _ => return Err(dyn_type_err("object is not sliceable", source)),
                };
                Ok(Some(VmValue::Dyn(res)))
            }
            DynContainerOp::SliceSet => {
                let DynVal::List(id) = args[0] else {
                    return Err(dyn_type_err("SliceSet requires mutable list", source));
                };
                let start = opt_i64(&args[1], source)?;
                let stop = opt_i64(&args[2], source)?;
                let step = opt_i64(&args[3], source)?.unwrap_or(1);
                if step == 0 {
                    return Err(dyn_type_err("slice step cannot be zero", source));
                }
                let replacement = self.to_vec_items(&args[4], source)?;
                let len = self.list(id).map_or(0, Vec::len);
                if step == 1 {
                    let s = clamp_slice_bound(start.unwrap_or(0), len);
                    let e = clamp_slice_bound(stop.unwrap_or(len as i64), len).max(s);
                    if let Some(list) = self.list_mut(id) {
                        list.splice(s..e, replacement);
                    }
                } else {
                    let idxs = compute_slice_indices(len, start, stop, step);
                    if idxs.len() != replacement.len() {
                        return Err(dyn_type_err(
                            "attempt to assign sequence of mismatched size to extended slice",
                            source,
                        ));
                    }
                    if let Some(list) = self.list_mut(id) {
                        for (pos, val) in idxs.into_iter().zip(replacement) {
                            list[pos] = val;
                        }
                    }
                }
                Ok(None)
            }
            _ => unreachable!("non-slice operation in slice family"),
        }
    }

    fn to_vec_items(&self, v: &DynVal, source: &SourceSpan) -> DiagnosticResult<Vec<DynVal>> {
        match v {
            DynVal::List(id) => Ok(self.list(*id).cloned().unwrap_or_default()),
            DynVal::Tuple(items) => Ok(items.clone()),
            DynVal::Set(id) => Ok(self
                .set(*id)
                .map(|e| e.iter().map(|(_, k)| k.clone()).collect())
                .unwrap_or_default()),
            DynVal::Dict(id) => Ok(self
                .dict(*id)
                .map(|e| e.iter().map(|(_, k, _)| k.clone()).collect())
                .unwrap_or_default()),
            DynVal::Str(bytes) => Ok(String::from_utf8_lossy(bytes)
                .chars()
                .map(|c| DynVal::Str(c.to_string().into_bytes()))
                .collect()),
            DynVal::Bytes(bytes) => Ok(bytes
                .iter()
                .map(|&b| DynVal::Int(DetBigInt::from_u64(u64::from(b))))
                .collect()),
            _ => Err(dyn_type_err("object is not iterable", source)),
        }
    }
}
