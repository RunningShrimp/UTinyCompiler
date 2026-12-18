use std::collections::{BTreeSet, VecDeque};

use utiny_core::diagnostic::DiagnosticResult;

use crate::MAX_LOCAL_SLOTS;

use super::block::verify_block_with_imports;
use super::helpers::*;
use super::types_state::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn collect_locals(
    func: &FunctionIrV2,
    table: &TypeTable,
) -> DiagnosticResult<Vec<Option<TypeId>>> {
    if func.params.len() > MAX_LOCAL_SLOTS {
        return Err(invalid("E-IR-PARAMETERS", "parameter count exceeds limit"));
    }
    for &p in &func.params {
        require_non_unit_type(table, p)?;
    }
    let mut locals: Vec<Option<TypeId>> = func.params.iter().copied().map(Some).collect();
    for inst in func.blocks.iter().flat_map(|b| &b.instructions) {
        if let InstructionV2::Local(slot, ty) = *inst {
            if slot >= MAX_LOCAL_SLOTS {
                return Err(invalid("E-IR-LOCAL", "local slot index exceeds limit"));
            }
            require_non_unit_type(table, ty)?;
            if slot >= locals.len() {
                locals.resize(slot + 1, None);
            }
            if locals[slot].replace(ty).is_some() {
                return Err(invalid("E-IR-LOCAL", "local slot declared multiple times"));
            }
        }
    }
    Ok(locals)
}

pub(super) fn verify_itables(
    itables: &[ITableDef],
    table: &TypeTable,
    functions: &[FunctionIrV2],
) -> DiagnosticResult<()> {
    for it in itables {
        let iface_resolved = table.unwrap_named(it.interface_ty);
        let TypeKind::Interface { methods, .. } = require_type(table, iface_resolved)? else {
            return Err(invalid(
                "E-IR-ITABLE",
                "ITable interface_ty must refer to an Interface TypeId",
            ));
        };
        let concrete_kind = require_non_unit_type(table, it.concrete_ty)?;
        if matches!(concrete_kind, TypeKind::Interface { .. }) {
            return Err(invalid(
                "E-IR-ITABLE",
                "ITable concrete_ty cannot be an Interface",
            ));
        }
        if it.methods.len() != methods.len() {
            return Err(invalid(
                "E-IR-ITABLE",
                "ITable method count does not match interface method set",
            ));
        }
        for (sig, &fn_idx) in methods.iter().zip(&it.methods) {
            let func = functions.get(fn_idx).ok_or_else(|| {
                invalid("E-IR-ITABLE", "ITable method function index out of bounds")
            })?;
            if func.params.len() != sig.params.len() + 1
                || func.params[0] != it.concrete_ty
                || func.params[1..] != sig.params[..]
                || func.results != sig.results
            {
                return Err(invalid(
                    "E-IR-ITABLE",
                    "ITable method signature does not match interface method signature",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn verify_functions_with_imports(
    table: &TypeTable,
    functions: &[FunctionIrV2],
    itables: &[ITableDef],
    imports: Option<&[(Vec<TypeId>, Vec<TypeId>)]>,
) -> DiagnosticResult<()> {
    verify_itables(itables, table, functions)?;
    let mut names = BTreeSet::new();
    for func in functions {
        if !names.insert(func.name.as_str()) {
            return Err(invalid("E-IR-FUNCTIONS", "function names must be unique"));
        }
        for &ret_ty in &func.results {
            require_non_unit_type(table, ret_ty)?;
        }
        if func.entry >= func.blocks.len() {
            return Err(invalid(
                "E-IR-ENTRY-BLOCK",
                "entry does not refer to a block",
            ));
        }
        let locals = collect_locals(func, table)?;
        let mut effects = Vec::with_capacity(func.blocks.len());
        for (bidx, block) in func.blocks.iter().enumerate() {
            effects.push(
                verify_block_with_imports(block, func, &locals, table, functions, itables, imports)
                    .map_err(|mut diag| {
                        diag.note
                            .push(format!("in IR function `{}` block #{bidx}", func.name));
                        diag
                    })?,
            );
        }
        verify_initialization(func, &effects)?;
    }
    Ok(())
}

pub(super) fn verify_initialization(
    func: &FunctionIrV2,
    effects: &[LocalEffects],
) -> DiagnosticResult<()> {
    let mut incoming = vec![None; func.blocks.len()];
    let mut catch_reachable = vec![false; func.blocks.len()];
    let mut params = Slots::default();
    for slot in 0..func.params.len() {
        params.set(slot, true);
    }
    incoming[func.entry] = Some(params);
    let mut work = VecDeque::from([func.entry]);
    while let Some(block) = work.pop_front() {
        let inc_slots = incoming[block].expect("reachable block");
        let outgoing = effects[block].apply(inc_slots);
        // Propagate exact mid-block initialization state at each `TryPush` to its `catch_block`
        // so locals initialized only AFTER `TryPush` are NOT considered initialized in `catch_block`.
        let mut cur_slots = inc_slots;
        for inst in &func.blocks[block].instructions {
            match *inst {
                InstructionV2::Local(slot, _) => cur_slots.set(slot, false),
                InstructionV2::StoreLocal(slot) => cur_slots.set(slot, true),
                InstructionV2::TryPush { catch_block, .. } => {
                    if !catch_reachable[catch_block] {
                        catch_reachable[catch_block] = true;
                        work.push_back(catch_block);
                    }
                    match &mut incoming[catch_block] {
                        Some(prev) => {
                            if prev.intersect(cur_slots) {
                                work.push_back(catch_block);
                            }
                        }
                        slot @ None => {
                            *slot = Some(cur_slots);
                            work.push_back(catch_block);
                        }
                    }
                }
                _ => {}
            }
        }
        let recover_targets =
            func.blocks[block]
                .instructions
                .iter()
                .filter_map(|inst| match *inst {
                    InstructionV2::DeferPush {
                        recover_block: Some(rb),
                        ..
                    } => Some(rb),
                    _ => None,
                });
        for target in successors(&func.blocks[block].terminator)
            .into_iter()
            .chain(recover_targets)
        {
            if catch_reachable[block] && !catch_reachable[target] {
                catch_reachable[target] = true;
                work.push_back(target);
            }
            match &mut incoming[target] {
                Some(prev) => {
                    if prev.intersect(outgoing) {
                        work.push_back(target);
                    }
                }
                slot @ None => {
                    *slot = Some(outgoing);
                    work.push_back(target);
                }
            }
        }
    }
    for (bidx, (block, inc)) in func.blocks.iter().zip(incoming).enumerate() {
        let Some(mut init) = inc else { continue };
        for inst in &block.instructions {
            match *inst {
                InstructionV2::Local(slot, _) => init.set(slot, false),
                InstructionV2::StoreLocal(slot) => init.set(slot, true),
                InstructionV2::LoadLocal(slot) if !init.contains(slot) => {
                    return Err(invalid(
                        "E-IR-UNINITIALIZED",
                        "local must be initialized on every path before it is loaded",
                    ));
                }
                InstructionV2::CatchValue { .. } if !catch_reachable[bidx] => {
                    return Err(invalid(
                        "E-IR-EXCEPTION",
                        "CatchValue is only valid inside a block reachable from TryPush",
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}
