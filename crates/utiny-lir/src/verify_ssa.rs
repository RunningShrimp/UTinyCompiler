use super::*;

/// Verifies the SSA invariants of a [`LirFunction`]:
///
/// - `E-LIR-SSA-REDEF`: every `Reg` has exactly one definition (params + insts);
/// - `E-LIR-SSA-UNDEF`: every used `Reg` is defined and dominated by its def
///   (same block before use, or defined in a block that dominates the use);
/// - `E-LIR-SSA-PHI-PRED`: every phi incoming block is a terminator predecessor;
/// - `E-LIR-TYPE`: instruction declared types match their operand types.
pub fn verify_lir_ssa(f: &LirFunction) -> DiagnosticResult<()> {
    // 0. Entry block must exist and every terminator target must be a real block.
    if f.entry_block().is_none() {
        return Err(err("E-LIR-ENTRY", "entry block id not present in function"));
    }
    for b in &f.blocks {
        for t in terminator_targets(&b.terminator) {
            if f.block(t).is_none() {
                return Err(err(
                    "E-LIR-ENTRY",
                    format!("terminator targets missing block {t}"),
                ));
            }
        }
    }

    // 1. Single-definition: params then per-block instructions.
    let mut def_block: std::collections::BTreeMap<Reg, usize> = std::collections::BTreeMap::new();
    let mut def_ty: std::collections::BTreeMap<Reg, LirType> = std::collections::BTreeMap::new();
    // Params define Reg(0..n) in the entry block.
    for (i, &pty) in f.params.iter().enumerate() {
        let reg = Reg(i as u32);
        def_block.insert(reg, f.entry);
        def_ty.insert(reg, pty);
    }
    for b in &f.blocks {
        for inst in &b.insts {
            if let Some(d) = inst.def() {
                if def_block.contains_key(&d) {
                    return Err(err("E-LIR-SSA-REDEF", format!("%{} defined twice", d.0)));
                }
                def_block.insert(d, b.id);
                if let Some(t) = inst.result_ty() {
                    def_ty.insert(d, t);
                }
            }
        }
    }

    // 2. Dominance: compute predecessor edges and a simple dominator tree via
    //    iterative dataflow (entry dominates all reachable blocks).
    let mut preds: std::collections::BTreeMap<usize, Vec<usize>> =
        std::collections::BTreeMap::new();
    for b in &f.blocks {
        for t in terminator_targets(&b.terminator) {
            preds.entry(t).or_default().push(b.id);
        }
    }
    let doms = compute_dominators(f, &preds);

    // 3a. Phi incoming blocks must be actual predecessors; this runs BEFORE the
    // use-availability pass so a bad phi reports PHI-PRED, not a use-before-def.
    for b in &f.blocks {
        for inst in &b.insts {
            if let LirInst::Phi { incomings, .. } = inst {
                let block_preds: std::collections::BTreeSet<usize> = preds
                    .get(&b.id)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                for (pb, _) in incomings {
                    if !block_preds.contains(pb) {
                        return Err(err(
                            "E-LIR-SSA-PHI-PRED",
                            format!(
                                "phi incoming block {pb} is not a predecessor of block {}",
                                b.id
                            ),
                        ));
                    }
                }
            }
        }
    }

    // 3b. Use-after-def: every used reg is defined and (block-level) dominated.
    for b in &f.blocks {
        // Same-block sequential check: track defs seen so far in this block.
        let mut seen: std::collections::BTreeMap<Reg, bool> = std::collections::BTreeMap::new();
        if b.id == f.entry {
            for (i, _) in f.params.iter().enumerate() {
                seen.insert(Reg(i as u32), true);
            }
        }
        for inst in &b.insts {
            // Phi incoming registers are read at the END of the corresponding
            // PREDECESSOR block, not at the phi site — so the incoming reg's def
            // block must dominate that predecessor (or be the predecessor itself),
            // not dominate the phi's block.
            if let LirInst::Phi { incomings, .. } = inst {
                for (pb, u) in incomings {
                    let Some(&def_b) = def_block.get(u) else {
                        return Err(err(
                            "E-LIR-SSA-UNDEF",
                            format!("register %{} used before definition", u.0),
                        ));
                    };
                    let ok = def_b == *pb || doms.get(pb).is_some_and(|d| d.contains(&def_b));
                    if !ok {
                        return Err(err(
                            "E-LIR-SSA-UNDEF",
                            format!(
                                "phi incoming register %{} is not available at predecessor block {pb}",
                                u.0
                            ),
                        ));
                    }
                }
                if let Some(d) = inst.def() {
                    seen.insert(d, true);
                }
                continue;
            }
            for u in inst.uses() {
                let Some(&def_b) = def_block.get(&u) else {
                    return Err(err(
                        "E-LIR-SSA-UNDEF",
                        format!("register %{} used before definition", u.0),
                    ));
                };
                let dominated = if def_b == b.id {
                    // same block: must be defined earlier in the sequence
                    seen.get(&u).copied().unwrap_or(false)
                } else {
                    // different block: def block must dominate this block
                    doms.get(&b.id).is_some_and(|d| d.contains(&def_b))
                };
                if !dominated {
                    return Err(err(
                        "E-LIR-SSA-UNDEF",
                        format!("register %{} used before definition (no dominance)", u.0),
                    ));
                }
            }
            // Record this instruction's definition for subsequent same-block uses.
            if let Some(d) = inst.def() {
                seen.insert(d, true);
            }
        }
    }

    // 4. Type consistency: binop/unop operand types match the declared type.
    for b in &f.blocks {
        for inst in &b.insts {
            match inst {
                LirInst::BinOp { ty, lhs, rhs, .. } => {
                    for op in [lhs, rhs] {
                        if let Some(&ot) = def_ty.get(op) {
                            if ot != *ty && !ptr_int_compatible(ot, *ty) {
                                return Err(err(
                                    "E-LIR-TYPE",
                                    format!(
                                        "binop operand %{} type {ot:?} != declared {ty:?}",
                                        op.0
                                    ),
                                ));
                            }
                        }
                    }
                }
                LirInst::UnOp { ty, src, .. } => {
                    if let Some(&ot) = def_ty.get(src) {
                        if ot != *ty && !ptr_int_compatible(ot, *ty) {
                            return Err(err(
                                "E-LIR-TYPE",
                                format!("unop operand %{} type {ot:?} != declared {ty:?}", src.0),
                            ));
                        }
                    }
                }
                LirInst::Phi { ty, incomings, .. } => {
                    for (_, r) in incomings {
                        if let Some(&ot) = def_ty.get(r) {
                            if ot != *ty && !ptr_int_compatible(ot, *ty) {
                                return Err(err(
                                    "E-LIR-TYPE",
                                    format!("phi operand %{} type {ot:?} != declared {ty:?}", r.0),
                                ));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // 4b. Remaining instruction shapes and terminators: operand/result types
    // must line up and returns must match the declared signature.
    let is_int = |t: LirType| {
        matches!(
            t,
            LirType::I8
                | LirType::I16
                | LirType::I32
                | LirType::I64
                | LirType::U8
                | LirType::U16
                | LirType::U32
                | LirType::U64
        )
    };
    let want = |r: &Reg, expected: LirType, what: &str| -> DiagnosticResult<()> {
        match def_ty.get(r) {
            Some(&t) if t == expected || ptr_int_compatible(t, expected) => Ok(()),
            Some(&t) => Err(err(
                "E-LIR-TYPE",
                format!(
                    "{what} operand %{} has type {t:?}, expected {expected:?}",
                    r.0
                ),
            )),
            None => Ok(()),
        }
    };
    let want_int = |r: &Reg, what: &str| -> DiagnosticResult<()> {
        match def_ty.get(r) {
            Some(&t) if is_int(t) => Ok(()),
            Some(&t) => Err(err(
                "E-LIR-TYPE",
                format!("{what} operand %{} must be an integer, got {t:?}", r.0),
            )),
            None => Ok(()),
        }
    };
    for b in &f.blocks {
        for inst in &b.insts {
            match inst {
                LirInst::Cmp { ty, lhs, rhs, .. } => {
                    want(lhs, *ty, "cmp")?;
                    want(rhs, *ty, "cmp")?;
                }
                LirInst::Alloca { count, .. } => want_int(count, "alloca count")?,
                LirInst::Cast { from, src, .. } => want(src, *from, "cast")?,
                LirInst::Gep { base, index, .. } => {
                    want(base, LirType::Ptr, "gep base")?;
                    want_int(index, "gep index")?;
                }
                LirInst::PtrDiff { ty, lhs, rhs, .. } => {
                    want(lhs, LirType::Ptr, "ptrdiff")?;
                    want(rhs, LirType::Ptr, "ptrdiff")?;
                    if !is_int(*ty) {
                        return Err(err(
                            "E-LIR-TYPE",
                            format!("ptrdiff result must be an integer, got {ty:?}"),
                        ));
                    }
                }
                LirInst::Load { addr, .. } => want(addr, LirType::Ptr, "load address")?,
                LirInst::Store { ty, addr, src } => {
                    want(addr, LirType::Ptr, "store address")?;
                    want(src, *ty, "store value")?;
                }
                _ => {
                    check_dyn_operands(inst, &def_ty)?;
                    check_slice_operands(inst, &def_ty)?;
                    check_map_operands(inst, &def_ty)?;
                    check_call_operands(inst, &def_ty)?;
                    check_string_operands(inst, &def_ty)?;
                    check_interface_operands(inst, &def_ty)?;
                    check_chan_operands(inst, &def_ty)?;
                    check_spawn_operands(inst, &def_ty)?;
                    check_select_operands(inst, &def_ty)?;
                    check_exception_operands(inst, &def_ty)?;
                }
            }
        }
        match &b.terminator {
            LirTerminator::Branch { cond, .. } => want(cond, LirType::Bool, "branch condition")?,
            LirTerminator::Return(regs) => {
                if regs.len() != f.results.len() {
                    return Err(err(
                        "E-LIR-TYPE",
                        format!(
                            "return has {} values but the function declares {} results",
                            regs.len(),
                            f.results.len()
                        ),
                    ));
                }
                for (i, r) in regs.iter().enumerate() {
                    want(r, f.results[i], "return value")?;
                }
            }
            _ => {}
        }
    }

    Ok(())
}
