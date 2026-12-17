use super::*;

// ============================================================================
// Lowering entry point
// ============================================================================

pub fn lower_program(
    builtins_ast: &PyModule,
    stdlib: &[LowerModule<'_>],
    user: &[LowerModule<'_>],
    entry: &str,
    target: &str,
    snapshot_id: &str,
) -> ProgramIrV2 {
    // 1. Assemble the full module list: builtins, stdlib (init order), user (topo, entry last).
    let mut modules: Vec<LowerModule<'_>> = Vec::new();
    modules.push(LowerModule {
        id: BUILTINS_MODULE.to_owned(),
        file: "<builtins>".to_owned(),
        is_pkg: false,
        ast: builtins_ast,
    });
    modules.extend(stdlib.iter().map(|m| LowerModule {
        id: m.id.clone(),
        file: m.file.clone(),
        is_pkg: m.is_pkg,
        ast: m.ast,
    }));
    modules.extend(user.iter().map(|m| LowerModule {
        id: m.id.clone(),
        file: m.file.clone(),
        is_pkg: m.is_pkg,
        ast: m.ast,
    }));

    let mut table = TypeTable::new_v2();
    let types = PyIrTypes::new(&mut table);
    let packet_ty = types.exc_packet_ty;
    let mut functions: Vec<FunctionIrV2> = Vec::new();
    // Reserve slot 0 for `main`.
    functions.push(FunctionIrV2 {
        name: "main".to_owned(),
        params: Vec::new(),
        results: Vec::new(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
    });
    let intrinsics = emit_all_intrinsics(&types, &mut functions);

    // 2. Discover function & class sites across all modules (deterministic order).
    let mut sites: Vec<FnSite<'_>> = Vec::new();
    let mut class_sites: BTreeMap<(usize, usize), ClassSite> = BTreeMap::new();
    let mut next_cid = CID_FIRST_USER_CLASS;
    for (midx, m) in modules.iter().enumerate() {
        let prefix = format!("{}:", m.id);
        discover_sites_in_stmts(&m.ast.body, midx, None, &prefix, None, &mut sites);
        let mut class_counter = 0usize;
        discover_class_sites(
            &m.ast.body,
            midx,
            &mut class_counter,
            &mut next_cid,
            &mut class_sites,
        );
    }

    // 2b. Make all IR function names unique (e.g. a property getter and its setter
    // share the Python method name within one class scope).
    {
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for site in &mut sites {
            let count = seen.entry(site.ir_name.clone()).or_insert(0);
            if *count > 0 {
                site.ir_name = format!("{}#{}", site.ir_name, *count);
            }
            *count += 1;
        }
    }

    // 3. Scope analysis: per-site locals + free variables with child-to-parent propagation.
    let mut facts_per_site = Vec::with_capacity(sites.len());
    for site in &sites {
        facts_per_site.push(analyze_site_facts(site));
    }
    // Propagate free variables upward: a name free in a child and bound in the parent
    // is captured by the child; a name free in a child but NOT bound in the parent
    // becomes free in the parent as well (so it can be captured further up).
    let mut free_sets: Vec<BTreeSet<String>> = vec![BTreeSet::new(); sites.len()];
    for idx in (0..sites.len()).rev() {
        let (locals, globals, own_free) = &facts_per_site[idx];
        let mut free: BTreeSet<String> = own_free.clone();
        for cidx in 0..sites.len() {
            if sites[cidx].parent == Some(idx) {
                for name in &free_sets[cidx] {
                    if !locals.contains(name) && !globals.contains(name) {
                        free.insert(name.clone());
                    }
                }
            }
        }
        free_sets[idx] = free;
    }
    // Resolve captures against ancestor cells and build final scopes (parents first).
    let mut final_captured: Vec<Vec<String>> = vec![Vec::new(); sites.len()];
    for idx in 0..sites.len() {
        let scope = finalize_site_scope(&sites, idx, &facts_per_site, &free_sets, &final_captured);
        final_captured[idx] = scope.captured.clone();
        sites[idx].scope = scope;
    }

    // 4. Emit user-class allocators (deterministic cid order).
    let mut ordered_class_sites: Vec<(&(usize, usize), &ClassSite)> = class_sites.iter().collect();
    ordered_class_sites.sort_by_key(|(_, cs)| cs.cid);
    let mut alloc_indices: BTreeMap<u32, usize> = BTreeMap::new();
    for (_, cs) in ordered_class_sites {
        let idx = emit_class_allocator(&types, &mut functions, cs.cid);
        alloc_indices.insert(cs.cid, idx);
    }
    for cs in class_sites.values_mut() {
        cs.alloc_index = alloc_indices[&cs.cid];
    }

    // 5. Assign IR function indices to sites (factories), generator steps, and module inits.
    let mut next_fn = functions.len();
    for site in sites.iter_mut() {
        site.fn_index = next_fn;
        next_fn += 1;
        if site.is_generator {
            site.step_index = next_fn;
            next_fn += 1;
        }
    }
    let modinit_base = next_fn;

    // Pre-size the function vector so per-site indexed stores land in place.
    let placeholder_fn = FunctionIrV2 {
        name: "__py_pending".to_owned(),
        params: Vec::new(),
        results: Vec::new(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    functions.resize(modinit_base + modules.len(), placeholder_fn);

    // 6. Build the shared read-only program view (interning env struct types).
    let ptr_ptr_dyn = table.intern(TypeKind::Pointer {
        target: types.ptr_dyn_ty,
        qualifiers: Default::default(),
        allow_arithmetic: false,
    });
    let mut def_site = BTreeMap::new();
    let mut anon_site = BTreeMap::new();
    let mut site_env = Vec::with_capacity(sites.len());
    let mut site_env_ptr_ty = Vec::with_capacity(sites.len());
    let mut site_captured = Vec::with_capacity(sites.len());
    let mut site_param_flags = Vec::with_capacity(sites.len());
    let mut site_cells = Vec::with_capacity(sites.len());
    let mut site_params = Vec::with_capacity(sites.len());
    for (idx, site) in sites.iter().enumerate() {
        let parent_key = site.parent.map(|p| p as i64).unwrap_or(-1);
        match &site.body {
            FnBody::Def(fd) => {
                def_site.insert(
                    (
                        parent_key,
                        site.module_idx,
                        fd.name.clone(),
                        fd.name_span.start,
                    ),
                    idx,
                );
            }
            FnBody::Lambda(..) => {
                anon_site.insert((parent_key, site.module_idx, site.span.start, 0_u8), idx);
            }
            FnBody::GenExp(..) => {
                anon_site.insert((parent_key, site.module_idx, site.span.start, 1_u8), idx);
            }
        }
        site_env.push((
            site.fn_index,
            site.step_index,
            site.scope.n_cells,
            site.is_generator,
        ));
        site_env_ptr_ty.push(PyIrTypes::env_ptr_ty(&mut table, site.scope.n_cells));
        site_captured.push(site.scope.captured.clone());
        site_param_flags.push((
            site.scope.params.has_defaults,
            site.scope.params.has_kw_defaults,
        ));
        site_cells.push(site.scope.cell_index.clone());
        site_params.push(site.scope.params.clone());
    }
    let class_alloc: BTreeMap<(usize, usize), (u32, usize)> = class_sites
        .iter()
        .map(|(k, cs)| (*k, (cs.cid, cs.alloc_index)))
        .collect();
    let module_ids: Vec<String> = modules.iter().map(|m| m.id.clone()).collect();
    let module_is_pkg: Vec<bool> = modules.iter().map(|m| m.is_pkg).collect();
    let env3_ptr_ty = PyIrTypes::env_ptr_ty(&mut table, 3);
    let prog = ProgView {
        types,
        ptr_ptr_dyn,
        packet_ty,
        env3_ptr_ty,
        intrinsics,
        def_site,
        anon_site,
        site_env,
        site_env_ptr_ty,
        site_captured,
        site_param_flags,
        site_cells,
        site_params,
        class_alloc,
        module_ids,
        module_is_pkg,
    };

    // 7. Emit all function bodies.
    for (idx, site) in sites.iter().enumerate() {
        emit_site(&prog, &mut functions, &modules, idx, site);
    }

    // 8. Emit module init functions.
    let mut modinit_indices: BTreeMap<String, usize> = BTreeMap::new();
    for (i, m) in modules.iter().enumerate() {
        let fn_idx = modinit_base + i;
        let ir_name = modinit_name(&m.id);
        emit_modinit(&prog, &mut functions, &modules, i, fn_idx, &ir_name);
        modinit_indices.insert(m.id.clone(), fn_idx);
    }

    // 9. Emit the `main` bootstrap.
    let entry_idx = modules
        .iter()
        .position(|m| m.id == entry)
        .unwrap_or(modules.len() - 1);
    let main_fn = emit_main(&prog, &modules, &modinit_indices, entry_idx);
    functions[0] = main_fn;

    // 10. Drop runtime functions unreachable from `main` (TEST-PY3-DCE): the
    // embedded `py_core_rt.py` + intrinsic family is far larger than any single
    // program needs, and every call edge is a `CallDirect`/`MakeClosure`
    // function index, so a plain closure renumber is exact.
    let type_table_digest = table.digest();
    let aggregate_layout_digest = table.aggregate_layout_digest();
    let mut program = ProgramIrV2 {
        target: target.to_owned(),
        snapshot_id: snapshot_id.to_owned(),
        data_model_version: utiny_core::numerics::DATA_MODEL_VERSION.to_owned(),
        type_rules_version: utiny_core::numerics::TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: utiny_core::numerics::NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest,
        aggregate_layout_digest,
        type_table: table,
        functions,
        itables: Vec::new(),
        extern_imports: Vec::new(),
        exports: Default::default(),
        lazy_functions: BTreeMap::new(),
        asm_units: Vec::new(),
    };
    prune_unreachable_functions(&mut program);
    partition_lazy_functions(&mut program);
    program
}

pub(super) fn modinit_name(module_id: &str) -> String {
    format!("__py_mod_{}", module_id.replace(['.', '-'], "_"))
}
