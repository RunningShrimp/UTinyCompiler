use super::abi_boundary::{check_export_unwind, check_extern_abi};
use super::imports::{ImportResolution, resolve_imports};
use super::libraries::{
    collect_active_modules, collect_primary_exports, index_libraries, pull_reachable_modules,
};
use super::merge::merge_type_table;
use super::relocate::relocate_all;
use super::symbols::{assign_function_indices, build_symbol_map};

use super::*;

/// Deterministically links verified `.utmod` modules and demand-pulled `.utlib` archive members
/// into a single whole-program `VerifiedIrV2` (mandatorily verified by `verify_ir_v2`).
pub fn link_modules_v2(
    language_profile: &str,
    target: &str,
    snapshot_id: &str,
    entry_symbol: &str,
    modules: &[VerifiedModuleIrV2],
    libraries: &[&VerifiedLibraryArchive],
) -> DiagnosticResult<VerifiedIrV2> {
    link_modules_v2_bag(
        language_profile,
        target,
        snapshot_id,
        entry_symbol,
        modules,
        libraries,
        DiagnosticLimits::default(),
    )
    .map_err(|bag| {
        let first = bag
            .into_raw()
            .into_iter()
            .next()
            .unwrap_or_else(|| *Diagnostic::project_config("E-LINK-ENTRY", "link failed", ""));
        Box::new(first)
    })
}

/// Multi-error variant of `link_modules_v2` collecting all duplicate, unresolved,
/// signature-mismatch, and missing-entry link diagnostics in a single deterministic pass.
pub fn link_modules_v2_bag(
    language_profile: &str,
    target: &str,
    snapshot_id: &str,
    entry_symbol: &str,
    modules: &[VerifiedModuleIrV2],
    libraries: &[&VerifiedLibraryArchive],
    limits: DiagnosticLimits,
) -> Result<VerifiedIrV2, DiagnosticBag> {
    link_modules_v2_bag_extern(
        language_profile,
        target,
        snapshot_id,
        entry_symbol,
        modules,
        libraries,
        limits,
        false,
    )
}

/// `link_modules_v2_bag` with an explicit `allow_native_extern` switch. When true,
/// imports with no defining module are collected into the whole-program
/// `extern_imports` (native libraries resolved downstream via `-L DIR -l LIB`,
/// AC-NATIVE-07) instead of raising `E-LINK-UNRESOLVED-SYMBOL`.
#[allow(clippy::too_many_arguments)]
pub fn link_modules_v2_bag_extern(
    language_profile: &str,
    target: &str,
    snapshot_id: &str,
    entry_symbol: &str,
    modules: &[VerifiedModuleIrV2],
    libraries: &[&VerifiedLibraryArchive],
    limits: DiagnosticLimits,
    allow_native_extern: bool,
) -> Result<VerifiedIrV2, DiagnosticBag> {
    let mut bag = DiagnosticBag::new(limits);

    // 1. Index all library modules by exported symbol for deterministic demand-pull (DME)
    let library = index_libraries(libraries);

    // Primary modules in deterministic sorted order by module_id
    let mut active_mods = collect_active_modules(modules);

    let mut active_exports = collect_primary_exports(&active_mods, &mut bag);

    // Demand-pull reachable library modules
    pull_reachable_modules(&library, &mut active_mods, &mut active_exports);

    // 2. Merge local TypeTables into one normalized global TypeTable
    let mut global_table = TypeTable::new_v2();
    let mut type_remaps: Vec<Vec<TypeId>> = Vec::with_capacity(active_mods.len());
    for m in &active_mods {
        let remap = merge_type_table(&m.local_type_table, &mut global_table);
        type_remaps.push(remap);
    }

    // 3. Assign global function indices (placing `entry_symbol` at index 0!)
    let layout = assign_function_indices(&active_mods, entry_symbol, &mut bag);

    // 4. Build global export map & check every ImportFunc resolves with matching signature
    let symbol_map = build_symbol_map(
        &active_mods,
        &type_remaps,
        &layout.fn_remaps,
        &global_table,
        &mut bag,
    );
    // Whole-program C ABI exports (ABI-CC-05): only symbols that are public and
    // not hidden compiler helpers are promised to native callers.
    let exports: BTreeMap<String, usize> = symbol_map
        .iter()
        .filter(|(_, export)| !export.is_hidden)
        .map(|(symbol, export)| (symbol.clone(), export.global_fn_idx))
        .collect();
    let ImportResolution {
        extern_imports,
        import_resolutions,
    } = resolve_imports(
        &active_mods,
        &type_remaps,
        &symbol_map,
        &global_table,
        allow_native_extern,
        &mut bag,
    );

    if !bag.is_empty() {
        return Err(bag);
    }

    // 5. Relocate all functions & itables into unified global arrays
    let relocated = relocate_all(
        &active_mods,
        &type_remaps,
        &layout.fn_remaps,
        &import_resolutions,
        extern_imports.len(),
        entry_symbol,
        layout.total_fns,
    );

    let type_table_digest = global_table.digest();
    let aggregate_layout_digest = global_table.aggregate_layout_digest();
    let program = ProgramIrV2 {
        target: target.to_owned(),
        snapshot_id: snapshot_id.to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest,
        aggregate_layout_digest,
        type_table: global_table,
        functions: relocated.functions,
        itables: relocated.itables,
        extern_imports,
        exports,
        lazy_functions: BTreeMap::new(),
        // asm-cpp modules never reach the linker (no functions, no entry), but
        // the struct field stays complete for the shared constructor.
        asm_units: active_mods
            .iter()
            .flat_map(|m| m.asm_units.iter().cloned())
            .collect(),
    };

    // Mandatory whole-program verification before returning VerifiedIrV2!
    let verified = match verify_ir_v2(program, language_profile) {
        Ok(verified) => verified,
        Err(diag) => {
            bag.push_boxed(diag);
            return Err(bag);
        }
    };
    // utiny.abi.v1 native-external boundary rules (ADR-018 Phase 3 P3.1).
    check_extern_abi(verified.program(), &mut bag);
    check_export_unwind(verified.program(), &mut bag);
    if !bag.is_empty() {
        return Err(bag);
    }
    Ok(verified)
}
