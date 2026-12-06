//! Object attribute operations (class id, get/set/has/del attr, attrs dict).

use super::*;

use super::errors::dyn_type_err;
use crate::v2::inst::DynContainerOp;
use crate::v2::types::IntWidth;
use crate::v2::vm::VmValue;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};

impl DynArena {
    pub(super) fn eval_object_op(
        &mut self,
        op: DynContainerOp,
        args: Vec<DynVal>,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<VmValue>> {
        match op {
            DynContainerOp::ObjClassId => {
                let cid = match args[0] {
                    DynVal::Object { class_id, .. } => i64::from(class_id),
                    _ => -1,
                };
                Ok(Some(VmValue::Int {
                    width: IntWidth::I64,
                    signed: true,
                    bits: cid as u64,
                }))
            }
            DynContainerOp::ObjGetAttr => {
                let DynVal::Object { attrs, .. } = args[0] else {
                    return Err(dyn_type_err("ObjGetAttr requires object", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                let val = self
                    .dict(attrs)
                    .and_then(|e| e.iter().find(|(ehk, _, _)| *ehk == hk))
                    .map(|(_, _, v)| v.clone())
                    .ok_or_else(|| {
                        dyn_type_err(
                            &format!(
                                "AttributeError: missing attribute {}",
                                self.format_val(&args[1], true, 0)
                            ),
                            source,
                        )
                    })?;
                Ok(Some(VmValue::Dyn(val)))
            }
            DynContainerOp::ObjSetAttr => {
                let DynVal::Object { attrs, .. } = args[0] else {
                    return Err(dyn_type_err("ObjSetAttr requires object", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                self.charge(1, source)?;
                if let Some(entries) = self.dict_mut(attrs) {
                    if let Some(slot) = entries.iter_mut().find(|(ehk, _, _)| *ehk == hk) {
                        slot.2 = args[2].clone();
                    } else {
                        entries.push((hk, args[1].clone(), args[2].clone()));
                    }
                }
                Ok(None)
            }
            DynContainerOp::ObjHasAttr => {
                let DynVal::Object { attrs, .. } = args[0] else {
                    return Ok(Some(VmValue::Bool { value: false }));
                };
                let hk = to_hash_key(&args[1], source)?;
                let has = self
                    .dict(attrs)
                    .is_some_and(|e| e.iter().any(|(ehk, _, _)| *ehk == hk));
                Ok(Some(VmValue::Bool { value: has }))
            }
            DynContainerOp::ObjDelAttr => {
                let DynVal::Object { attrs, .. } = args[0] else {
                    return Err(dyn_type_err("ObjDelAttr requires object", source));
                };
                let hk = to_hash_key(&args[1], source)?;
                if let Some(entries) = self.dict_mut(attrs) {
                    let pos = entries
                        .iter()
                        .position(|(ehk, _, _)| *ehk == hk)
                        .ok_or_else(|| dyn_type_err("AttributeError on delattr", source))?;
                    entries.remove(pos);
                }
                Ok(None)
            }
            DynContainerOp::ObjAttrsDict => {
                let DynVal::Object { attrs, .. } = args[0] else {
                    return Err(dyn_type_err("ObjAttrsDict requires object", source));
                };
                Ok(Some(VmValue::Dyn(DynVal::Dict(attrs))))
            }
            _ => unreachable!("non-object operation in object family"),
        }
    }
}
