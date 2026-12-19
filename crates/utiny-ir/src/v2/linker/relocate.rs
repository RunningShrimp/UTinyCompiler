use super::*;

use super::imports::ResolvedImportTarget;
use super::relocate_inst::relocate_inst;

pub(super) struct RelocatedProgram {
    pub(super) functions: Vec<FunctionIrV2>,
    pub(super) itables: Vec<ITableDef>,
}

pub(super) fn relocate_all(
    active_mods: &[&ModuleIrV2],
    type_remaps: &[Vec<TypeId>],
    fn_remaps: &[Vec<usize>],
    import_resolutions: &[Vec<ResolvedImportTarget>],
    extern_imports_len: usize,
    entry_symbol: &str,
    total_fns: usize,
) -> RelocatedProgram {
    let mut global_fns: Vec<Option<FunctionIrV2>> = vec![None; total_fns];
    let mut global_itables: Vec<ITableDef> = Vec::new();
    let mut global_inits: Vec<usize> = Vec::new();

    for (midx, m) in active_mods.iter().enumerate() {
        let tremap = &type_remaps[midx];
        let fremap = &fn_remaps[midx];
        let imp_res = &import_resolutions[midx];
        let itable_base = global_itables.len();
        for it in &m.itables {
            global_itables.push(ITableDef {
                interface_ty: tremap[it.interface_ty.0 as usize],
                concrete_ty: tremap[it.concrete_ty.0 as usize],
                methods: it.methods.iter().map(|&f| fremap[f]).collect(),
            });
        }
        for &init_lidx in &m.init_functions {
            global_inits.push(fremap[init_lidx]);
        }
        for (lidx, func) in m.functions.iter().enumerate() {
            let gidx = fremap[lidx];
            let gname = if gidx == 0 {
                entry_symbol.to_owned()
            } else {
                format!("__m{midx}_{}", func.name)
            };
            let relocated = relocate_function(
                func,
                gname,
                tremap,
                fremap,
                imp_res,
                itable_base,
                extern_imports_len,
            );
            global_fns[gidx] = Some(relocated);
        }
    }

    let mut functions: Vec<FunctionIrV2> = global_fns
        .into_iter()
        .map(|f| f.expect("all global function slots filled"))
        .collect();

    // Prepend deterministic init() calls to entry block if any module registered init_functions
    if !global_inits.is_empty() {
        let entry_blk = functions[0].entry;
        let mut prefix: Vec<InstructionV2> = global_inits
            .into_iter()
            .map(|f| InstructionV2::CallDirect { function: f })
            .collect();
        let existing = std::mem::take(&mut functions[0].blocks[entry_blk].instructions);
        prefix.extend(existing);
        functions[0].blocks[entry_blk].instructions = prefix;
    }

    RelocatedProgram {
        functions,
        itables: global_itables,
    }
}

fn relocate_function(
    func: &FunctionIrV2,
    new_name: String,
    tremap: &[TypeId],
    fremap: &[usize],
    imp_res: &[ResolvedImportTarget],
    itable_base: usize,
    extern_imports_len: usize,
) -> FunctionIrV2 {
    let rt = |t: TypeId| tremap[t.0 as usize];
    let mut next_slot = func.params.len();
    for b in &func.blocks {
        for inst in &b.instructions {
            if let InstructionV2::Local(slot, _) = *inst {
                next_slot = next_slot.max(slot + 1);
            }
        }
    }
    let blocks = func
        .blocks
        .iter()
        .map(|b| {
            let mut out_insts = Vec::with_capacity(b.instructions.len());
            for inst in &b.instructions {
                if let InstructionV2::CallExternVariadic { import_idx, tail } = *inst {
                    let target = &imp_res[import_idx];
                    if target.global_fn_idx > usize::MAX - extern_imports_len {
                        // Native-external sentinel: the call stays external
                        // with its whole-program import index (AC-NATIVE-07).
                        let ext_idx = usize::MAX - target.global_fn_idx;
                        out_insts.push(InstructionV2::CallExternVariadic {
                            import_idx: ext_idx,
                            tail,
                        });
                        continue;
                    }
                    if !target.needs_cast {
                        out_insts.push(InstructionV2::CallDirectVariadic {
                            function: target.global_fn_idx,
                            tail,
                        });
                        continue;
                    }
                    // A cast-bearing import keeps the generic relocation
                    // below: no cast is inserted for a variadic call (the
                    // tail operand types are not known here), so a fixed
                    // parameter type that differs from the export fails
                    // whole-program verify (E-IR-TYPE) instead of being
                    // adapted.
                }
                if let InstructionV2::CallExtern { import_idx } = *inst {
                    let target = &imp_res[import_idx];
                    // Native-external sentinel (usize::MAX - ext_idx): keep the
                    // CallExtern, remapped to the whole-program `extern_imports` index
                    // (resolved downstream by the native linker, AC-NATIVE-07).
                    if target.global_fn_idx > usize::MAX - extern_imports_len {
                        let ext_idx = usize::MAX - target.global_fn_idx;
                        out_insts.push(InstructionV2::CallExtern {
                            import_idx: ext_idx,
                        });
                        continue;
                    }
                    if !target.needs_cast {
                        out_insts.push(InstructionV2::CallDirect {
                            function: target.global_fn_idx,
                        });
                    } else {
                        let any_param_cast = target
                            .imp_params
                            .iter()
                            .zip(&target.exp_params)
                            .any(|(a, b)| a != b);
                        if any_param_cast {
                            let mut slots = Vec::with_capacity(target.imp_params.len());
                            for &imp_ty in target.imp_params.iter().rev() {
                                let s = next_slot;
                                next_slot += 1;
                                out_insts.push(InstructionV2::Local(s, imp_ty));
                                out_insts.push(InstructionV2::StoreLocal(s));
                                slots.push(s);
                            }
                            slots.reverse();
                            for ((slot, &imp_ty), &exp_ty) in slots
                                .into_iter()
                                .zip(&target.imp_params)
                                .zip(&target.exp_params)
                            {
                                out_insts.push(InstructionV2::LoadLocal(slot));
                                if imp_ty != exp_ty {
                                    out_insts.push(InstructionV2::CastAt {
                                        from: imp_ty,
                                        to: exp_ty,
                                        mode: super::super::inst::CastMode::PtrToPtr,
                                        source: target.source.clone(),
                                    });
                                }
                            }
                        }
                        out_insts.push(InstructionV2::CallDirect {
                            function: target.global_fn_idx,
                        });
                        if target.imp_results.len() == 1
                            && target.exp_results.len() == 1
                            && target.exp_results[0] != target.imp_results[0]
                        {
                            out_insts.push(InstructionV2::CastAt {
                                from: target.exp_results[0],
                                to: target.imp_results[0],
                                mode: super::super::inst::CastMode::PtrToPtr,
                                source: target.source.clone(),
                            });
                        }
                    }
                } else {
                    out_insts.push(relocate_inst(inst, rt, fremap, imp_res, itable_base));
                }
            }
            BlockIrV2 {
                instructions: out_insts,
                terminator: b.terminator.clone(),
            }
        })
        .collect();
    FunctionIrV2 {
        name: new_name,
        params: func.params.iter().copied().map(rt).collect(),
        results: func.results.iter().copied().map(rt).collect(),
        entry: func.entry,
        blocks,
    }
}
