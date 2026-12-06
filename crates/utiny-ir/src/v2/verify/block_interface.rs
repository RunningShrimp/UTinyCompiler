use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_interfaces(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    functions: &[FunctionIrV2],
    itables: &[ITableDef],
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::MakeClosure {
            func_ty,
            function,
            env_ptr_ty,
        } => {
            let TypeKind::Func {
                params,
                results,
                is_closure,
            } = require_type(table, table.unwrap_named(*func_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "MakeClosure requires a Func TypeId"));
            };
            if !*is_closure {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MakeClosure requires a closure-capable Func TypeId",
                ));
            }
            let callee = functions
                .get(*function)
                .ok_or_else(|| invalid("E-IR-CALL", "MakeClosure target function missing"))?;
            if let Some(ept) = *env_ptr_ty {
                if !matches!(require_type(table, ept)?, TypeKind::Pointer { .. }) {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "MakeClosure env_ptr_ty must be a Pointer TypeId",
                    ));
                }
                if callee.params.len() != params.len() + 1
                    || callee.params[0] != ept
                    || callee.params[1..] != params[..]
                    || callee.results != *results
                {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "MakeClosure target signature does not match (env_ptr, params...) -> results",
                    ));
                }
                pop_expect(stack, ept)?;
            } else if callee.params != *params || callee.results != *results {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MakeClosure target signature does not match func_ty",
                ));
            }
            stack.push(*func_ty);
        }
        InstructionV2::MakeInterface {
            iface_ty,
            concrete_ty,
            itable_idx,
        } => {
            let iface_resolved = table.unwrap_named(*iface_ty);
            let TypeKind::Interface { methods, .. } = require_type(table, iface_resolved)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MakeInterface requires an Interface TypeId",
                ));
            };
            let ckind = require_non_unit_type(table, *concrete_ty)?;
            if matches!(ckind, TypeKind::Interface { .. }) {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MakeInterface concrete_ty cannot be an Interface; use WidenInterface",
                ));
            }
            if methods.is_empty() {
                if itable_idx.is_some() {
                    return Err(invalid(
                        "E-IR-ITABLE",
                        "empty interface MakeInterface must not specify itable_idx",
                    ));
                }
            } else {
                let Some(idx) = *itable_idx else {
                    return Err(invalid(
                        "E-IR-ITABLE",
                        "non-empty interface MakeInterface requires itable_idx",
                    ));
                };
                let it = itables
                    .get(idx)
                    .ok_or_else(|| invalid("E-IR-ITABLE", "itable_idx out of bounds"))?;
                if table.unwrap_named(it.interface_ty) != iface_resolved
                    || it.concrete_ty != *concrete_ty
                {
                    return Err(invalid(
                        "E-IR-ITABLE",
                        "MakeInterface itable_idx does not match (iface_ty, concrete_ty)",
                    ));
                }
            }
            pop_expect(stack, *concrete_ty)?;
            stack.push(*iface_ty);
        }
        InstructionV2::WidenInterface {
            src_iface_ty,
            dst_iface_ty,
        } => {
            let TypeKind::Interface {
                methods: src_methods,
                ..
            } = require_type(table, table.unwrap_named(*src_iface_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "WidenInterface src_iface_ty must be Interface",
                ));
            };
            let TypeKind::Interface {
                methods: dst_methods,
                ..
            } = require_type(table, table.unwrap_named(*dst_iface_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "WidenInterface dst_iface_ty must be Interface",
                ));
            };
            for dm in dst_methods {
                if !src_methods.iter().any(|sm| sm == dm) {
                    return Err(invalid(
                        "E-IR-ITABLE",
                        "WidenInterface destination methods must be a subset of source methods",
                    ));
                }
            }
            pop_expect(stack, *src_iface_ty)?;
            stack.push(*dst_iface_ty);
        }
        InstructionV2::CallInterfaceAt {
            iface_ty,
            method_idx,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Interface { methods, .. } =
                require_type(table, table.unwrap_named(*iface_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "CallInterfaceAt requires an Interface TypeId",
                ));
            };
            let sig = methods
                .get(*method_idx)
                .ok_or_else(|| invalid("E-IR-ITABLE", "interface method_idx out of bounds"))?;
            for &p in sig.params.iter().rev() {
                pop_expect(stack, p)?;
            }
            pop_expect(stack, *iface_ty)?;
            for &r in &sig.results {
                stack.push(r);
            }
        }
        InstructionV2::TypeAssertAt {
            src_iface_ty,
            target_ty,
            checked,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Interface { .. } =
                require_type(table, table.unwrap_named(*src_iface_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "TypeAssertAt src_iface_ty must be Interface",
                ));
            };
            require_non_unit_type(table, *target_ty)?;
            pop_expect(stack, *src_iface_ty)?;
            stack.push(*target_ty);
            if *checked {
                stack.push(table.bool_id());
            }
        }
        InstructionV2::InterfaceTypeId(iface_ty) => {
            let TypeKind::Interface { .. } = require_type(table, table.unwrap_named(*iface_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "InterfaceTypeId requires an Interface TypeId",
                ));
            };
            pop_expect(stack, *iface_ty)?;
            stack.push(table.i64_id());
        }
        _ => return Ok(false),
    }
    Ok(true)
}
