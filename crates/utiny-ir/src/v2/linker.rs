use utiny_abi::is_valid_c_symbol;
use utiny_base::diagnostic::RelatedSpan;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits, DiagnosticResult};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};

use super::inst::{
    BlockIrV2, FunctionIrV2, ITableDef, InstructionV2, ProgramIrV2, SelectCaseOp, VerifiedIrV2,
};
use super::module::{
    ImportFunc, ModuleIrV2, VerifiedLibraryArchive, VerifiedModuleIrV2, format_canonical_type,
};
use super::types::{
    InterfaceMethodSig, StructFieldDef, TaggedVariantDef, TypeId, TypeKind, TypeTable,
    UnionFieldDef,
};
use super::verify::{verify_ir_v2, verify_ir_v2_library};

// --- abi_boundary ---
// Static utiny.abi.v1 checks for native-external imports.
//
// Implements the statically decidable subset of
// docs/specs/SPEC-ABI-001-utiny-abi-v1.md for symbols that leave the utiny
// world: C identifier grammar (ABI-SYM-01/SYM-07), runtime-handle escape
// (ABI-BOUND-10), slices passed by value (SLICE-02), tagged enums passed by
// value (ABI-LAYOUT-07) and multi-value returns (ABI-CC-06). Aggregate returns
// above the 16-byte by-value limit are lowered through a hidden sret pointer
// by the native backend (P3.1e), so they are legal here.

/// Runs every static boundary rule over the whole-program extern imports.
fn check_extern_abi(program: &ProgramIrV2, bag: &mut DiagnosticBag) {
    for import in &program.extern_imports {
        if !is_valid_c_symbol(&import.symbol) {
            push(
                bag,
                "E-ABI-SYMBOL-INVALID",
                format!(
                    "external symbol {:?} is not a valid C identifier (ABI-SYM-01)",
                    import.symbol
                ),
                &import.source,
                format!("link:abi:symbol:{}", import.symbol),
                "declare the native symbol with an explicit C name matching [A-Za-z_][A-Za-z0-9_]*",
            );
            continue;
        }
        for (index, &ty) in import.params.iter().enumerate() {
            if program.type_table.handle_escape(ty) {
                push(
                    bag,
                    "E-ABI-HANDLE-ESCAPE",
                    format!(
                        "parameter {index} of {:?} passes an utiny runtime handle to native code (ABI-BOUND-10)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:handle:{}:p{index}", import.symbol),
                    "handles such as Map, Chan, Interface, closure, DynValue, Rc or RefCell never cross the native boundary",
                );
            } else if program.type_table.tagged_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "parameter {index} of {:?} passes a tagged enum by value across the native boundary (ABI-LAYOUT-07)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:tagged:{}:p{index}", import.symbol),
                    "pass a pointer to the tagged enum or lower it to an explicit tag and payload",
                );
            } else if program.type_table.slice_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "parameter {index} of {:?} passes a slice by value; the 24-byte utiny_slice layout must not cross a non-utiny boundary and the 16-byte {{ptr,len}} shim is not implemented (SLICE-02)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:slice:{}:p{index}", import.symbol),
                    "pass a pointer to the slice or wait for the SLICE-02 boundary shim",
                );
            } else if let Some((align, size)) = program.type_table.over_aligned_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "parameter {index} of {:?} passes a {size}-byte aggregate by value with align {align} > 8 (ABI-LAYOUT-05)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:align:{}:p{index}", import.symbol),
                    "pass the over-aligned aggregate by pointer",
                );
            }
        }
        if import.results.len() > 1 {
            push(
                bag,
                "E-ABI-TYPE-UNSUPPORTED",
                format!(
                    "external function {:?} returns {} values; multi-value returns are utiny-to-utiny only (ABI-CC-06)",
                    import.symbol,
                    import.results.len()
                ),
                &import.source,
                format!("link:abi:multi:{}", import.symbol),
                "return one C-compatible value or an explicit out-parameter",
            );
            continue;
        }
        for (index, &ty) in import.results.iter().enumerate() {
            if program.type_table.handle_escape(ty) {
                push(
                    bag,
                    "E-ABI-HANDLE-ESCAPE",
                    format!(
                        "return value {index} of {:?} is an utiny runtime handle (ABI-BOUND-10)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:handle:{}:r{index}", import.symbol),
                    "handles such as Map, Chan, Interface, closure, DynValue, Rc or RefCell never cross the native boundary",
                );
            } else if program.type_table.tagged_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "return value {index} of {:?} is a tagged enum returned by value (ABI-LAYOUT-07)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:tagged:{}:r{index}", import.symbol),
                    "return a pointer or an explicit tag and payload pair",
                );
            } else if program.type_table.slice_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "return value {index} of {:?} is a slice by value; the 24-byte utiny_slice layout must not cross a non-utiny boundary and the 16-byte {{ptr,len}} shim is not implemented (SLICE-02)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:slice:{}:r{index}", import.symbol),
                    "return a pointer to the slice or wait for the SLICE-02 boundary shim",
                );
            } else if let Some((align, size)) = program.type_table.over_aligned_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "return value {index} of {:?} is a {size}-byte aggregate by value with align {align} > 8 (ABI-LAYOUT-05)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:align:{}:r{index}", import.symbol),
                    "return a pointer to the over-aligned aggregate",
                );
            }
        }
    }
}

/// ABI-CC-10 (SPEC-ABI-001 7.6): an exception must not unwind out of a
/// public export. Scans every exported function for a statically decidable
/// escape at handler depth 0. The compiler's own rethrow tail for unmatched
/// catch types runs inside an active handler and is not statically
/// decidable here, so it stays on the SPEC runtime-guard TODO path.
fn check_export_unwind(program: &ProgramIrV2, bag: &mut DiagnosticBag) {
    for (symbol, &fn_index) in &program.exports {
        let Some(function) = program.functions.get(fn_index) else {
            continue;
        };
        if let Some(source) = crate::v2::first_unwind_escape(function) {
            push(
                bag,
                "E-ABI-UNWIND-UNSUPPORTED",
                format!(
                    "public export {:?} can unwind out of the utiny.abi.v1 boundary with an exception at handler depth 0 (ABI-CC-10)",
                    symbol
                ),
                &source,
                format!("link:abi:unwind:{}", symbol),
                "catch the exception or convert it into an error-code result inside the export wrapper before it reaches foreign code",
            );
        }
    }
}

fn push(
    bag: &mut DiagnosticBag,
    code: &str,
    message: String,
    source: &utiny_base::diagnostic::SourceSpan,
    anchor: String,
    help: &str,
) {
    let mut diagnostic =
        Diagnostic::user_source_with_span(code, "link", message, source.clone(), help);
    diagnostic.anchor = Some(anchor);
    bag.push_boxed(diagnostic);
}

// --- entry ---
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
    };

    // Mandatory whole-program verification before returning VerifiedIrV2!
    let verify_res = if allow_native_extern && entry_symbol != "main" {
        verify_ir_v2_library(program, language_profile)
    } else {
        verify_ir_v2(program, language_profile)
    };
    let verified = match verify_res {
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

// --- imports ---
struct ResolvedImportTarget {
    global_fn_idx: usize,
    imp_params: Vec<TypeId>,
    exp_params: Vec<TypeId>,
    imp_results: Vec<TypeId>,
    exp_results: Vec<TypeId>,
    needs_cast: bool,
    source: utiny_base::diagnostic::SourceSpan,
}

impl ResolvedImportTarget {
    fn exact(global_fn_idx: usize) -> Self {
        Self {
            global_fn_idx,
            imp_params: Vec::new(),
            exp_params: Vec::new(),
            imp_results: Vec::new(),
            exp_results: Vec::new(),
            needs_cast: false,
            source: utiny_base::diagnostic::SourceSpan {
                file: String::new(),
                start: 0,
                end: 0,
            },
        }
    }
}

struct ImportResolution {
    extern_imports: Vec<ImportFunc>,
    import_resolutions: Vec<Vec<ResolvedImportTarget>>,
}

fn resolve_imports(
    active_mods: &[&ModuleIrV2],
    type_remaps: &[Vec<TypeId>],
    symbol_map: &BTreeMap<String, GlobalExport>,
    global_table: &TypeTable,
    allow_native_extern: bool,
    bag: &mut DiagnosticBag,
) -> ImportResolution {
    // Native-external imports collected across all modules (AC-NATIVE-07).
    let mut extern_imports: Vec<ImportFunc> = Vec::new();
    let mut import_resolutions: Vec<Vec<ResolvedImportTarget>> =
        Vec::with_capacity(active_mods.len());
    for (midx, m) in active_mods.iter().enumerate() {
        let tremap = &type_remaps[midx];
        let mut resolved = Vec::with_capacity(m.imports.len());
        for imp in &m.imports {
            let Some(exp) = symbol_map.get(&imp.symbol) else {
                // ABI-SYM-07: a symbol defined by a module with only private
                // visibility is not a native extern either. Report the
                // private definition with both declaration spans instead of
                // falling through to E-LINK-UNRESOLVED-SYMBOL.
                let private_definition = active_mods.iter().find_map(|def_mod| {
                    def_mod
                        .exports
                        .iter()
                        .find(|e| !e.is_public && e.symbol == imp.symbol)
                        .map(|e| (*def_mod, e))
                });
                if let Some((def_mod, private_exp)) = private_definition {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-ABI-SYMBOL-NOT-EXPORTED",
                        "link",
                        format!(
                            "external symbol {:?} is defined by module {:?} but is not a public export (ABI-SYM-07): the definition is not part of the module ABI surface",
                            imp.symbol, def_mod.module_id
                        ),
                        imp.source.clone(),
                        "mark the definition public, or import a symbol that the defining module promises to the C ABI",
                    );
                    if let Some(source) = &private_exp.source {
                        diag.related.push(RelatedSpan::new(
                            source.file.clone(),
                            source.start,
                            source.end,
                            format!("private definition of {:?} here", imp.symbol),
                        ));
                    }
                    diag.anchor = Some(format!("link:not-exported:{}:{}", m.module_id, imp.symbol));
                    bag.push_boxed(diag);
                    resolved.push(ResolvedImportTarget::exact(0));
                    continue;
                }
                if allow_native_extern {
                    // Keep the import as a native-external symbol; its CallExtern sites
                    // stay unlinked and are emitted as extern `declare`s downstream.
                    let ext_idx = extern_imports.len();
                    extern_imports.push(imp.clone());
                    resolved.push(ResolvedImportTarget::exact(usize::MAX - ext_idx));
                    continue;
                }
                let mut diag = Diagnostic::user_source_with_span(
                    "E-LINK-UNRESOLVED-SYMBOL",
                    "link",
                    format!("unresolved external symbol {:?}", imp.symbol),
                    imp.source.clone(),
                    "provide a module or library defining this symbol",
                );
                diag.anchor = Some(format!("link:unresolved:{}:{}", m.module_id, imp.symbol));
                bag.push_boxed(diag);
                resolved.push(ResolvedImportTarget::exact(0));
                continue;
            };
            let imp_params: Vec<TypeId> = imp.params.iter().map(|t| tremap[t.0 as usize]).collect();
            let imp_results: Vec<TypeId> =
                imp.results.iter().map(|t| tremap[t.0 as usize]).collect();
            let imp_key = canonical_sig_key(global_table, &imp_params, &imp_results);
            let exact_match =
                exp.params == imp_params && exp.results == imp_results && exp.sig_key == imp_key;
            let opaque_match = !exact_match
                && imp_params.len() == exp.params.len()
                && imp_results.len() == exp.results.len()
                && imp_params
                    .iter()
                    .zip(&exp.params)
                    .all(|(&a, &b)| opaque_link_type_compat(global_table, a, b))
                && imp_results
                    .iter()
                    .zip(&exp.results)
                    .all(|(&a, &b)| opaque_link_type_compat(global_table, a, b));
            // ABI-BOUND-01: only a pointer's const/mut qualification may
            // differ; the relocated call gets PtrToPtr casts. Every other
            // signature difference is an error.
            let qualifier_match = !exact_match
                && !opaque_match
                && imp_params.len() == exp.params.len()
                && imp_results.len() == exp.results.len()
                && imp_params
                    .iter()
                    .zip(&exp.params)
                    .chain(imp_results.iter().zip(&exp.results))
                    .all(|(&a, &b)| pointer_qualifier_compat(global_table, a, b))
                && imp_params
                    .iter()
                    .zip(&exp.params)
                    .chain(imp_results.iter().zip(&exp.results))
                    .any(|(&a, &b)| a != b);
            if !exact_match && !opaque_match && !qualifier_match {
                // ABI-BOUND-01/02: report both declaration sides and split
                // layout-only aggregate differences from type-shape
                // differences. Cross-language pairs use the E-ABI-* family,
                // same-language pairs keep the historical E-LINK-* code.
                let layout_only = signature_layout_only_mismatch(
                    global_table,
                    &imp_params,
                    &exp.params,
                    &imp_results,
                    &exp.results,
                );
                let cross_language = m.language_profile != exp.language_profile;
                let (code, message, help) = if layout_only {
                    (
                        "E-ABI-LAYOUT-MISMATCH",
                        format!(
                            "layout mismatch for external symbol {:?}: module {:?} imports {} but module {:?} ({}) defines {} (ABI-BOUND-02)",
                            imp.symbol,
                            m.module_id,
                            imp_key,
                            exp.module_id,
                            exp.language_profile,
                            exp.sig_key
                        ),
                        "make every by-value aggregate agree field by field: offset, size, align and scalar class must match (SPEC-ABI-001 7.2)",
                    )
                } else if cross_language {
                    (
                        "E-ABI-SIGNATURE-MISMATCH",
                        format!(
                            "signature mismatch for external symbol {:?}: module {:?} ({}) imports {} but module {:?} ({}) defines {} (ABI-BOUND-01)",
                            imp.symbol,
                            m.module_id,
                            m.language_profile,
                            imp_key,
                            exp.module_id,
                            exp.language_profile,
                            exp.sig_key
                        ),
                        "declare the shared ABI type in the shared type block and keep parameter/result shapes equal on both sides (SPEC-ABI-001 7.2)",
                    )
                } else {
                    (
                        "E-LINK-SIGNATURE-MISMATCH",
                        format!(
                            "signature mismatch for external symbol {:?}: module {:?} imports {} but module {:?} defines {} (ABI-VER-03: a change with no row in the SPEC-ABI-001 8.2 compatibility matrix defaults to incompatible)",
                            imp.symbol, m.module_id, imp_key, exp.module_id, exp.sig_key
                        ),
                        "ensure declarations and definitions agree on parameter and return types; only deltas with a row in the SPEC-ABI-001 8.2 compatibility matrix are linkable",
                    )
                };
                let mut diag = Diagnostic::user_source_with_span(
                    code,
                    "link",
                    message,
                    imp.source.clone(),
                    help,
                );
                if let Some(source) = &exp.source {
                    diag.related.push(RelatedSpan::new(
                        source.file.clone(),
                        source.start,
                        source.end,
                        format!("definition of {:?} exported here", imp.symbol),
                    ));
                }
                diag.expected = Some(Box::new(imp_key.into()));
                diag.actual = Some(Box::new(exp.sig_key.clone().into()));
                diag.anchor = Some(if layout_only {
                    format!("link:abi:layout:{}:{}", m.module_id, imp.symbol)
                } else {
                    format!("link:sig:{}:{}", m.module_id, imp.symbol)
                });
                bag.push_boxed(diag);
                resolved.push(ResolvedImportTarget::exact(0));
                continue;
            }
            resolved.push(ResolvedImportTarget {
                global_fn_idx: exp.global_fn_idx,
                imp_params,
                exp_params: exp.params.clone(),
                imp_results,
                exp_results: exp.results.clone(),
                needs_cast: opaque_match || qualifier_match,
                source: imp.source.clone(),
            });
        }
        import_resolutions.push(resolved);
    }

    ImportResolution {
        extern_imports,
        import_resolutions,
    }
}

// --- layout_compat ---
/// ABI-BOUND-02: by-value aggregates require per-field equality of
/// (offset, size, align, scalar class) in addition to any layout digest.
///
/// This predicate isolates the case where two signatures differ because of
/// aggregate *layout* so the linker can report E-ABI-LAYOUT-MISMATCH instead of
/// a generic signature mismatch. A struct with the same nominal name whose
/// fields were added, removed or reordered (size/align/offset change) is a
/// layout mismatch; a field whose scalar class changed (i32 -> i64) is not,
/// and stays a signature mismatch (ABI-VER-06).
fn layout_only_mismatch(table: &TypeTable, a: TypeId, b: TypeId) -> bool {
    if a == b {
        return false;
    }
    match (table.get(a), table.get(b)) {
        (
            Some(TypeKind::Struct {
                nominal_id: n1,
                fields: f1,
                size: s1,
                align: a1,
                has_flex_array: fl1,
            }),
            Some(TypeKind::Struct {
                nominal_id: n2,
                fields: f2,
                size: s2,
                align: a2,
                has_flex_array: fl2,
            }),
        ) => {
            n1.name == n2.name
                && fl1 == fl2
                && common_fields_compatible(table, f1, f2)
                && (s1 != s2 || a1 != a2 || f1.len() != f2.len() || field_offsets_differ(f1, f2))
        }
        (
            Some(TypeKind::Union {
                nominal_id: n1,
                fields: f1,
                size: s1,
                align: a1,
            }),
            Some(TypeKind::Union {
                nominal_id: n2,
                fields: f2,
                size: s2,
                align: a2,
            }),
        ) => {
            n1.name == n2.name
                && union_fields_compatible(table, f1, f2)
                && (s1 != s2 || a1 != a2 || f1.len() != f2.len())
        }
        _ => false,
    }
}

/// Reordering fields changes the byte offset of the fields that keep their
/// name, even when the multiset of offsets is unchanged; compare by name.
fn field_offsets_differ(f1: &[StructFieldDef], f2: &[StructFieldDef]) -> bool {
    f1.iter()
        .any(|x| match f2.iter().find(|y| y.name == x.name) {
            Some(y) => x.byte_offset != y.byte_offset,
            None => false,
        })
}

/// Fields present under the same name on both sides must keep their scalar
/// class and bitfield shape; added or reordered fields are covered by the
/// caller's size/align/offset comparison.
fn common_fields_compatible(
    table: &TypeTable,
    f1: &[StructFieldDef],
    f2: &[StructFieldDef],
) -> bool {
    f1.iter()
        .all(|x| match f2.iter().find(|y| y.name == x.name) {
            Some(y) => {
                x.bitfield == y.bitfield
                    && (x.ty == y.ty
                        || layout_only_mismatch(table, x.ty, y.ty)
                        || both_pointers(table, x.ty, y.ty))
            }
            None => true,
        })
}

/// Unions keep a single scalar class per field name; the payload bytes are
/// covered by the size/align comparison.
fn union_fields_compatible(table: &TypeTable, f1: &[UnionFieldDef], f2: &[UnionFieldDef]) -> bool {
    f1.iter()
        .all(|x| match f2.iter().find(|y| y.name == x.name) {
            Some(y) => {
                x.ty == y.ty
                    || layout_only_mismatch(table, x.ty, y.ty)
                    || both_pointers(table, x.ty, y.ty)
            }
            None => true,
        })
}

/// Pointer identity is not a layout property: two modules may each declare
/// their own version of a self-referential node type, and the pointer field
/// still occupies one machine word on both sides.
fn both_pointers(table: &TypeTable, a: TypeId, b: TypeId) -> bool {
    matches!(table.get(a), Some(TypeKind::Pointer { .. }))
        && matches!(table.get(b), Some(TypeKind::Pointer { .. }))
}

/// BOUND-02 applies to every by-value aggregate in the signature; if at least
/// one parameter or result pair differs only by layout, the signature check
/// reports a layout mismatch rather than a type mismatch.
fn signature_layout_only_mismatch(
    table: &TypeTable,
    imp_params: &[TypeId],
    exp_params: &[TypeId],
    imp_results: &[TypeId],
    exp_results: &[TypeId],
) -> bool {
    imp_params.len() == exp_params.len()
        && imp_results.len() == exp_results.len()
        && imp_params
            .iter()
            .zip(exp_params)
            .chain(imp_results.iter().zip(exp_results))
            .all(|(&a, &b)| a == b || layout_only_mismatch(table, a, b))
        && imp_params
            .iter()
            .zip(exp_params)
            .chain(imp_results.iter().zip(exp_results))
            .any(|(&a, &b)| a != b)
}

// --- libraries ---
struct LibraryIndex<'a> {
    mods: Vec<&'a ModuleIrV2>,
    sym_to_idx: BTreeMap<String, usize>,
}

fn index_libraries<'a>(libraries: &[&'a VerifiedLibraryArchive]) -> LibraryIndex<'a> {
    let mut lib_mods: Vec<&ModuleIrV2> = Vec::new();
    let mut lib_sym_to_idx: BTreeMap<String, usize> = BTreeMap::new();
    for lib in libraries {
        for vm in &lib.modules {
            let m = vm.module();
            let lidx = lib_mods.len();
            lib_mods.push(m);
            for exp in &m.exports {
                if exp.is_public {
                    lib_sym_to_idx.entry(exp.symbol.clone()).or_insert(lidx);
                }
            }
        }
    }
    LibraryIndex {
        mods: lib_mods,
        sym_to_idx: lib_sym_to_idx,
    }
}

fn collect_active_modules(modules: &[VerifiedModuleIrV2]) -> Vec<&ModuleIrV2> {
    let mut active_mods: Vec<&ModuleIrV2> =
        modules.iter().map(VerifiedModuleIrV2::module).collect();
    active_mods.sort_by(|a, b| a.module_id.cmp(&b.module_id));
    active_mods
}

fn collect_primary_exports(
    active_mods: &[&ModuleIrV2],
    bag: &mut DiagnosticBag,
) -> BTreeSet<String> {
    let mut active_exports: BTreeSet<String> = BTreeSet::new();
    for m in active_mods {
        for exp in &m.exports {
            if exp.is_public && !active_exports.insert(exp.symbol.clone()) {
                let mut diag = Diagnostic::project_config(
                    "E-LINK-DUPLICATE-SYMBOL",
                    format!(
                        "duplicate exported symbol {:?} (ABI-VER-08: utiny.abi.v1 has no function overloading)",
                        exp.symbol
                    ),
                    "ensure each exported symbol is defined in only one module",
                );
                diag.stage = "link".to_owned();
                diag.anchor = Some(format!("link:dup:{}", exp.symbol));
                bag.push_boxed(diag);
            }
        }
    }
    active_exports
}

fn pull_reachable_modules<'a>(
    library: &LibraryIndex<'a>,
    active_mods: &mut Vec<&'a ModuleIrV2>,
    active_exports: &mut BTreeSet<String>,
) {
    let lib_mods = &library.mods;
    let lib_sym_to_idx = &library.sym_to_idx;
    let mut pulled_lib_indices: BTreeSet<usize> = BTreeSet::new();
    let mut pending_imports: VecDeque<String> = VecDeque::new();
    for m in active_mods.iter() {
        for imp in &m.imports {
            pending_imports.push_back(imp.symbol.clone());
        }
    }
    while let Some(sym) = pending_imports.pop_front() {
        if active_exports.contains(&sym) {
            continue;
        }
        if let Some(&lidx) = lib_sym_to_idx.get(&sym) {
            if pulled_lib_indices.insert(lidx) {
                let lm = lib_mods[lidx];
                for exp in &lm.exports {
                    if exp.is_public {
                        active_exports.insert(exp.symbol.clone());
                    }
                }
                for imp in &lm.imports {
                    pending_imports.push_back(imp.symbol.clone());
                }
                active_mods.push(lm);
            }
        }
    }
}

// --- merge ---
fn merge_type_table(local: &TypeTable, global: &mut TypeTable) -> Vec<TypeId> {
    let n = local.len();
    let mut memo: Vec<Option<TypeId>> = vec![None; n];
    // Fixed v2 scalar/string prefix 0..=14 maps 1-to-1
    for (i, slot) in memo.iter_mut().enumerate().take(15.min(n)) {
        *slot = Some(TypeId(i as u32));
    }
    for i in 0..n {
        remap_type_id(TypeId(i as u32), local, global, &mut memo);
    }
    memo.into_iter().map(|id| id.expect("remapped")).collect()
}

fn remap_type_id(
    id: TypeId,
    local: &TypeTable,
    global: &mut TypeTable,
    memo: &mut [Option<TypeId>],
) -> TypeId {
    if let Some(mapped) = memo[id.0 as usize] {
        return mapped;
    }
    let kind = local.get(id).expect("verified local type").clone();
    let mapped_kind = match kind {
        TypeKind::Unit
        | TypeKind::Bool
        | TypeKind::Int { .. }
        | TypeKind::Float { .. }
        | TypeKind::Complex { .. }
        | TypeKind::String => kind,
        TypeKind::Array { elem, len } => TypeKind::Array {
            elem: remap_type_id(elem, local, global, memo),
            len,
        },
        TypeKind::Slice { elem } => TypeKind::Slice {
            elem: remap_type_id(elem, local, global, memo),
        },
        TypeKind::Pointer {
            target,
            qualifiers,
            allow_arithmetic,
        } => TypeKind::Pointer {
            target: remap_type_id(target, local, global, memo),
            qualifiers,
            allow_arithmetic,
        },
        TypeKind::Func {
            params,
            results,
            is_closure,
        } => TypeKind::Func {
            params: params
                .into_iter()
                .map(|t| remap_type_id(t, local, global, memo))
                .collect(),
            results: results
                .into_iter()
                .map(|t| remap_type_id(t, local, global, memo))
                .collect(),
            is_closure,
        },
        TypeKind::Map { key, value } => TypeKind::Map {
            key: remap_type_id(key, local, global, memo),
            value: remap_type_id(value, local, global, memo),
        },
        TypeKind::Chan { elem, dir } => TypeKind::Chan {
            elem: remap_type_id(elem, local, global, memo),
            dir,
        },
        TypeKind::Struct {
            mut nominal_id,
            fields,
            size,
            align,
            has_flex_array,
        } => {
            // Normalize file and local-TypeId-dependent def_digest so identical C header structs
            // across separate translation units unify to a single canonical global TypeId!
            nominal_id.file.clear();
            let layout_key: Vec<(&str, u64)> = fields
                .iter()
                .map(|f| (f.name.as_str(), f.byte_offset))
                .collect();
            nominal_id.def_digest = utiny_base::source::digest_bytes(
                format!(
                    "{}:{}:{size}:{align}:{has_flex_array}:{layout_key:?}",
                    nominal_id.profile, nominal_id.name
                )
                .as_bytes(),
            );
            if let Some(existing_idx) = global.entries().iter().position(|e| {
                matches!(
                    e,
                    TypeKind::Struct {
                        nominal_id: nid,
                        size: s,
                        align: a,
                        has_flex_array: hf,
                        fields: ef,
                    } if *nid == nominal_id && *s == size && *a == align && *hf == has_flex_array && ef.len() == fields.len()
                )
            }) {
                let gid = TypeId(existing_idx as u32);
                // ABI-VER-03: bind the local id before comparing so
                // self-referential fields resolve to the candidate; a
                // scalar-class or field-shape collision leaves a distinct
                // entry for the import check to report.
                memo[id.0 as usize] = Some(gid);
                let candidate = global.entries()[existing_idx].clone();
                if struct_fields_unify(&fields, &candidate, local, global, memo) {
                    return gid;
                }
                memo[id.0 as usize] = None;
            }
            let gid = global.push_raw(TypeKind::Unit);
            memo[id.0 as usize] = Some(gid);
            let fields = fields
                .into_iter()
                .map(|f| StructFieldDef {
                    ty: remap_type_id(f.ty, local, global, memo),
                    ..f
                })
                .collect();
            global.set_entry(
                gid,
                TypeKind::Struct {
                    nominal_id,
                    fields,
                    size,
                    align,
                    has_flex_array,
                },
            );
            return gid;
        }
        TypeKind::Union {
            mut nominal_id,
            fields,
            size,
            align,
        } => {
            nominal_id.file.clear();
            let fields = fields
                .into_iter()
                .map(|f| UnionFieldDef {
                    ty: remap_type_id(f.ty, local, global, memo),
                    ..f
                })
                .collect();
            TypeKind::Union {
                nominal_id,
                fields,
                size,
                align,
            }
        }
        TypeKind::Enum {
            mut nominal_id,
            underlying,
            variants,
        } => {
            nominal_id.file.clear();
            TypeKind::Enum {
                nominal_id,
                underlying: remap_type_id(underlying, local, global, memo),
                variants,
            }
        }
        TypeKind::Interface {
            nominal_id,
            methods,
        } => TypeKind::Interface {
            nominal_id,
            methods: methods
                .into_iter()
                .map(|m| InterfaceMethodSig {
                    name: m.name,
                    params: m
                        .params
                        .into_iter()
                        .map(|t| remap_type_id(t, local, global, memo))
                        .collect(),
                    results: m
                        .results
                        .into_iter()
                        .map(|t| remap_type_id(t, local, global, memo))
                        .collect(),
                })
                .collect(),
        },
        TypeKind::Named {
            mut nominal_id,
            underlying,
        } => {
            nominal_id.file.clear();
            TypeKind::Named {
                nominal_id,
                underlying: remap_type_id(underlying, local, global, memo),
            }
        }
        TypeKind::TaggedEnum {
            mut nominal_id,
            variants,
        } => {
            nominal_id.file.clear();
            let variant_key: Vec<(&str, u32, usize)> = variants
                .iter()
                .map(|v| (v.name.as_str(), v.tag, v.payload.len()))
                .collect();
            nominal_id.def_digest = utiny_base::source::digest_bytes(
                format!("{}:{}:{variant_key:?}", nominal_id.profile, nominal_id.name).as_bytes(),
            );
            if let Some(existing_idx) = global.entries().iter().position(|e| {
                matches!(
                    e,
                    TypeKind::TaggedEnum {
                        nominal_id: nid,
                        variants: ev,
                    } if *nid == nominal_id && ev.len() == variants.len()
                )
            }) {
                let gid = TypeId(existing_idx as u32);
                // ABI-VER-03: bind before comparing; a payload scalar-class
                // collision keeps both enums distinct so aggregate fields
                // referencing them compare unequal at the import check.
                memo[id.0 as usize] = Some(gid);
                let candidate = global.entries()[existing_idx].clone();
                if tagged_variants_unify(&variants, &candidate, local, global, memo) {
                    return gid;
                }
                memo[id.0 as usize] = None;
            }
            let gid = global.push_raw(TypeKind::Unit);
            memo[id.0 as usize] = Some(gid);
            let mapped_variants = variants
                .into_iter()
                .map(|v| TaggedVariantDef {
                    name: v.name,
                    tag: v.tag,
                    payload: v
                        .payload
                        .into_iter()
                        .map(|t| remap_type_id(t, local, global, memo))
                        .collect(),
                })
                .collect();
            global.set_entry(
                gid,
                TypeKind::TaggedEnum {
                    nominal_id,
                    variants: mapped_variants,
                },
            );
            return gid;
        }
        TypeKind::DynValue => TypeKind::DynValue,
        TypeKind::Rc { elem } => TypeKind::Rc {
            elem: remap_type_id(elem, local, global, memo),
        },
        TypeKind::RefCell { elem } => TypeKind::RefCell {
            elem: remap_type_id(elem, local, global, memo),
        },
    };
    let gid = global.intern(mapped_kind);
    memo[id.0 as usize] = Some(gid);
    gid
}

// --- relocate ---
struct RelocatedProgram {
    functions: Vec<FunctionIrV2>,
    itables: Vec<ITableDef>,
}

fn relocate_all(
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
                                        mode: super::inst::CastMode::PtrToPtr,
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
                                mode: super::inst::CastMode::PtrToPtr,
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
                terminator: b.terminator,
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

// --- relocate_call ---
fn relocate_call(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
    fremap: &[usize],
    imp_res: &[ResolvedImportTarget],
    itable_base: usize,
) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::CallDirect { function } => InstructionV2::CallDirect {
            function: fremap[function],
        },
        InstructionV2::CallExtern { import_idx } => InstructionV2::CallDirect {
            function: imp_res[import_idx].global_fn_idx,
        },
        InstructionV2::CallIndirectAt { func_ty, source } => InstructionV2::CallIndirectAt {
            func_ty: rt(func_ty),
            source,
        },
        InstructionV2::MakeClosure {
            func_ty,
            function,
            env_ptr_ty,
        } => InstructionV2::MakeClosure {
            func_ty: rt(func_ty),
            function: fremap[function],
            env_ptr_ty: env_ptr_ty.map(&rt),
        },
        InstructionV2::MakeInterface {
            iface_ty,
            concrete_ty,
            itable_idx,
        } => InstructionV2::MakeInterface {
            iface_ty: rt(iface_ty),
            concrete_ty: rt(concrete_ty),
            itable_idx: itable_idx.map(|i| i + itable_base),
        },
        InstructionV2::WidenInterface {
            src_iface_ty,
            dst_iface_ty,
        } => InstructionV2::WidenInterface {
            src_iface_ty: rt(src_iface_ty),
            dst_iface_ty: rt(dst_iface_ty),
        },
        InstructionV2::CallInterfaceAt {
            iface_ty,
            method_idx,
            source,
        } => InstructionV2::CallInterfaceAt {
            iface_ty: rt(iface_ty),
            method_idx,
            source,
        },
        InstructionV2::TypeAssertAt {
            src_iface_ty,
            target_ty,
            checked,
            source,
        } => InstructionV2::TypeAssertAt {
            src_iface_ty: rt(src_iface_ty),
            target_ty: rt(target_ty),
            checked,
            source,
        },
        InstructionV2::InterfaceTypeId(ty) => InstructionV2::InterfaceTypeId(rt(ty)),
        _ => return None,
    })
}

// --- relocate_concurrency ---
fn relocate_concurrency(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
    fremap: &[usize],
) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::ChanMakeAt { chan_ty, source } => InstructionV2::ChanMakeAt {
            chan_ty: rt(chan_ty),
            source,
        },
        InstructionV2::ChanSendAt { chan_ty, source } => InstructionV2::ChanSendAt {
            chan_ty: rt(chan_ty),
            source,
        },
        InstructionV2::ChanRecvAt {
            chan_ty,
            checked,
            source,
        } => InstructionV2::ChanRecvAt {
            chan_ty: rt(chan_ty),
            checked,
            source,
        },
        InstructionV2::ChanCloseAt { chan_ty, source } => InstructionV2::ChanCloseAt {
            chan_ty: rt(chan_ty),
            source,
        },
        InstructionV2::ChanLen(ty) => InstructionV2::ChanLen(rt(ty)),
        InstructionV2::ChanCap(ty) => InstructionV2::ChanCap(rt(ty)),
        InstructionV2::SpawnGoroutineDirect { function, source } => {
            InstructionV2::SpawnGoroutineDirect {
                function: fremap[function],
                source,
            }
        }
        InstructionV2::SpawnGoroutineIndirect { func_ty, source } => {
            InstructionV2::SpawnGoroutineIndirect {
                func_ty: rt(func_ty),
                source,
            }
        }
        InstructionV2::SelectAt {
            cases,
            has_default,
            site_id,
            source,
        } => InstructionV2::SelectAt {
            cases: cases
                .into_iter()
                .map(|c| match c {
                    SelectCaseOp::Send { chan_ty } => SelectCaseOp::Send {
                        chan_ty: rt(chan_ty),
                    },
                    SelectCaseOp::Recv {
                        chan_ty,
                        dst_slot,
                        ok_slot,
                    } => SelectCaseOp::Recv {
                        chan_ty: rt(chan_ty),
                        dst_slot,
                        ok_slot,
                    },
                })
                .collect(),
            has_default,
            site_id,
            source,
        },
        _ => return None,
    })
}

// --- relocate_inst ---
fn relocate_inst(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
    fremap: &[usize],
    imp_res: &[ResolvedImportTarget],
    itable_base: usize,
) -> InstructionV2 {
    if let Some(out) = relocate_value(inst, &rt, fremap) {
        return out;
    }
    if let Some(out) = relocate_memory(inst, &rt) {
        return out;
    }
    if let Some(out) = relocate_numeric(inst, &rt) {
        return out;
    }
    if let Some(out) = relocate_call(inst, &rt, fremap, imp_res, itable_base) {
        return out;
    }
    if let Some(out) = relocate_concurrency(inst, &rt, fremap) {
        return out;
    }
    if let Some(out) = relocate_runtime(inst, &rt) {
        return out;
    }
    inst.clone()
}

// --- relocate_memory ---
fn relocate_memory(inst: &InstructionV2, rt: impl Fn(TypeId) -> TypeId) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::StackAllocAt {
            ptr_ty,
            count_on_stack,
            readonly,
            source,
        } => InstructionV2::StackAllocAt {
            ptr_ty: rt(ptr_ty),
            count_on_stack,
            readonly,
            source,
        },
        InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack,
            source,
        } => InstructionV2::HeapAllocAt {
            ptr_ty: rt(ptr_ty),
            count_on_stack,
            source,
        },
        InstructionV2::GlobalCell {
            name,
            ptr_ty,
            source,
        } => InstructionV2::GlobalCell {
            name,
            ptr_ty: rt(ptr_ty),
            source,
        },
        InstructionV2::HeapFreeAt { ptr_ty, source } => InstructionV2::HeapFreeAt {
            ptr_ty: rt(ptr_ty),
            source,
        },
        InstructionV2::MarkReadonly { ptr_ty } => {
            InstructionV2::MarkReadonly { ptr_ty: rt(ptr_ty) }
        }
        InstructionV2::LoadPtrAt {
            ptr_ty,
            volatile,
            atomic,
            source,
        } => InstructionV2::LoadPtrAt {
            ptr_ty: rt(ptr_ty),
            volatile,
            atomic,
            source,
        },
        InstructionV2::StorePtrAt {
            ptr_ty,
            volatile,
            atomic,
            source,
        } => InstructionV2::StorePtrAt {
            ptr_ty: rt(ptr_ty),
            volatile,
            atomic,
            source,
        },
        InstructionV2::PtrAddAt { ptr_ty, source } => InstructionV2::PtrAddAt {
            ptr_ty: rt(ptr_ty),
            source,
        },
        InstructionV2::PtrDiffAt { ptr_ty, source } => InstructionV2::PtrDiffAt {
            ptr_ty: rt(ptr_ty),
            source,
        },
        InstructionV2::FieldPtr {
            ptr_ty,
            field_idx,
            out_ptr_ty,
        } => InstructionV2::FieldPtr {
            ptr_ty: rt(ptr_ty),
            field_idx,
            out_ptr_ty: rt(out_ptr_ty),
        },
        InstructionV2::SliceMakeAt {
            slice_ty,
            has_cap,
            source,
        } => InstructionV2::SliceMakeAt {
            slice_ty: rt(slice_ty),
            has_cap,
            source,
        },
        InstructionV2::SliceSubAt {
            slice_ty,
            has_max,
            source,
        } => InstructionV2::SliceSubAt {
            slice_ty: rt(slice_ty),
            has_max,
            source,
        },
        InstructionV2::SliceLen(ty) => InstructionV2::SliceLen(rt(ty)),
        InstructionV2::SliceCap(ty) => InstructionV2::SliceCap(rt(ty)),
        InstructionV2::SliceGetAt { slice_ty, source } => InstructionV2::SliceGetAt {
            slice_ty: rt(slice_ty),
            source,
        },
        InstructionV2::SliceSetAt { slice_ty, source } => InstructionV2::SliceSetAt {
            slice_ty: rt(slice_ty),
            source,
        },
        InstructionV2::SliceAppendAt { slice_ty, source } => InstructionV2::SliceAppendAt {
            slice_ty: rt(slice_ty),
            source,
        },
        InstructionV2::SliceCopyAt { slice_ty, source } => InstructionV2::SliceCopyAt {
            slice_ty: rt(slice_ty),
            source,
        },
        InstructionV2::SliceFromArrayPtr {
            slice_ty,
            array_ptr_ty,
        } => InstructionV2::SliceFromArrayPtr {
            slice_ty: rt(slice_ty),
            array_ptr_ty: rt(array_ptr_ty),
        },
        _ => return None,
    })
}

// --- relocate_numeric ---
fn relocate_numeric(inst: &InstructionV2, rt: impl Fn(TypeId) -> TypeId) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::IntOpAt {
            ty,
            op,
            overflow,
            source,
        } => InstructionV2::IntOpAt {
            ty: rt(ty),
            op,
            overflow,
            source,
        },
        InstructionV2::FloatOpAt { ty, op, source } => InstructionV2::FloatOpAt {
            ty: rt(ty),
            op,
            source,
        },
        InstructionV2::ComplexOpAt { ty, op, source } => InstructionV2::ComplexOpAt {
            ty: rt(ty),
            op,
            source,
        },
        InstructionV2::CompareAt { ty, op, source } => InstructionV2::CompareAt {
            ty: rt(ty),
            op,
            source,
        },
        InstructionV2::CastAt {
            from,
            to,
            mode,
            source,
        } => InstructionV2::CastAt {
            from: rt(from),
            to: rt(to),
            mode,
            source,
        },
        _ => return None,
    })
}

// --- relocate_runtime ---
fn relocate_runtime(inst: &InstructionV2, rt: impl Fn(TypeId) -> TypeId) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::BuiltinAt { op, aux_ty, source } => InstructionV2::BuiltinAt {
            op,
            aux_ty: aux_ty.map(&rt),
            source,
        },
        InstructionV2::DeferPush {
            func_ty,
            recover_block,
        } => InstructionV2::DeferPush {
            func_ty: rt(func_ty),
            recover_block,
        },
        InstructionV2::DeferRun { source } => InstructionV2::DeferRun { source },
        InstructionV2::PanicAt { any_ty, source } => InstructionV2::PanicAt {
            any_ty: rt(any_ty),
            source,
        },
        InstructionV2::Recover { any_ty } => InstructionV2::Recover { any_ty: rt(any_ty) },
        InstructionV2::MakeTaggedEnum { ty, variant_idx } => InstructionV2::MakeTaggedEnum {
            ty: rt(ty),
            variant_idx,
        },
        InstructionV2::TaggedEnumTag { ty } => InstructionV2::TaggedEnumTag { ty: rt(ty) },
        InstructionV2::TaggedEnumPayloadAt {
            ty,
            variant_idx,
            field_idx,
            source,
        } => InstructionV2::TaggedEnumPayloadAt {
            ty: rt(ty),
            variant_idx,
            field_idx,
            source,
        },
        InstructionV2::DynBox { from_ty } => InstructionV2::DynBox {
            from_ty: rt(from_ty),
        },
        InstructionV2::DynUnboxAt { to_ty, source } => InstructionV2::DynUnboxAt {
            to_ty: rt(to_ty),
            source,
        },
        InstructionV2::CleanupPush { func_ty } => InstructionV2::CleanupPush {
            func_ty: rt(func_ty),
        },
        InstructionV2::TryPush {
            catch_block,
            exc_ty,
        } => InstructionV2::TryPush {
            catch_block,
            exc_ty: rt(exc_ty),
        },
        InstructionV2::ThrowAt { exc_ty, source } => InstructionV2::ThrowAt {
            exc_ty: rt(exc_ty),
            source,
        },
        InstructionV2::CatchValue { exc_ty } => InstructionV2::CatchValue { exc_ty: rt(exc_ty) },
        InstructionV2::RcNewAt {
            rc_ty,
            mutable,
            source,
        } => InstructionV2::RcNewAt {
            rc_ty: rt(rc_ty),
            mutable,
            source,
        },
        InstructionV2::RcClone { rc_ty } => InstructionV2::RcClone { rc_ty: rt(rc_ty) },
        InstructionV2::RcDropAt { rc_ty, source } => InstructionV2::RcDropAt {
            rc_ty: rt(rc_ty),
            source,
        },
        InstructionV2::RcDerefAt { rc_ty, source } => InstructionV2::RcDerefAt {
            rc_ty: rt(rc_ty),
            source,
        },
        InstructionV2::RcAsPtrAt {
            rc_ty,
            out_ptr_ty,
            source,
        } => InstructionV2::RcAsPtrAt {
            rc_ty: rt(rc_ty),
            out_ptr_ty: rt(out_ptr_ty),
            source,
        },
        InstructionV2::RcStrongCount { rc_ty } => InstructionV2::RcStrongCount { rc_ty: rt(rc_ty) },
        InstructionV2::RefCellNewAt { cell_ty, source } => InstructionV2::RefCellNewAt {
            cell_ty: rt(cell_ty),
            source,
        },
        InstructionV2::RefCellBorrowAt {
            cell_ty,
            ptr_ty,
            mutable,
            source,
        } => InstructionV2::RefCellBorrowAt {
            cell_ty: rt(cell_ty),
            ptr_ty: rt(ptr_ty),
            mutable,
            source,
        },
        InstructionV2::RefCellReleaseAt {
            cell_ty,
            mutable,
            source,
        } => InstructionV2::RefCellReleaseAt {
            cell_ty: rt(cell_ty),
            mutable,
            source,
        },
        _ => return None,
    })
}

// --- relocate_value ---
fn relocate_value(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
    fremap: &[usize],
) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::ConstInt { ty, bits } => InstructionV2::ConstInt { ty: rt(ty), bits },
        InstructionV2::ConstFloat { ty, bits } => InstructionV2::ConstFloat { ty: rt(ty), bits },
        InstructionV2::ConstComplex {
            ty,
            re_bits,
            im_bits,
        } => InstructionV2::ConstComplex {
            ty: rt(ty),
            re_bits,
            im_bits,
        },
        InstructionV2::ConstNull(ty) => InstructionV2::ConstNull(rt(ty)),
        InstructionV2::ConstFunc { ty, function } => InstructionV2::ConstFunc {
            ty: rt(ty),
            function: fremap[function],
        },
        InstructionV2::ZeroInit(ty) => InstructionV2::ZeroInit(rt(ty)),
        InstructionV2::Local(slot, ty) => InstructionV2::Local(slot, rt(ty)),
        InstructionV2::MakeArray { ty, len } => InstructionV2::MakeArray { ty: rt(ty), len },
        InstructionV2::MakeStruct { ty } => InstructionV2::MakeStruct { ty: rt(ty) },
        InstructionV2::MakeUnion { ty, field_idx } => InstructionV2::MakeUnion {
            ty: rt(ty),
            field_idx,
        },
        InstructionV2::IndexArrayAt { ty, source } => {
            InstructionV2::IndexArrayAt { ty: rt(ty), source }
        }
        InstructionV2::SetArrayElemAt { ty, source } => {
            InstructionV2::SetArrayElemAt { ty: rt(ty), source }
        }
        InstructionV2::ProjectField { ty, field_idx } => InstructionV2::ProjectField {
            ty: rt(ty),
            field_idx,
        },
        InstructionV2::SetField { ty, field_idx } => InstructionV2::SetField {
            ty: rt(ty),
            field_idx,
        },
        InstructionV2::ReadUnionFieldAt {
            ty,
            field_idx,
            source,
        } => InstructionV2::ReadUnionFieldAt {
            ty: rt(ty),
            field_idx,
            source,
        },
        InstructionV2::WriteUnionFieldAt {
            ty,
            field_idx,
            source,
        } => InstructionV2::WriteUnionFieldAt {
            ty: rt(ty),
            field_idx,
            source,
        },
        InstructionV2::WrapNamed { from, to } => InstructionV2::WrapNamed {
            from: rt(from),
            to: rt(to),
        },
        InstructionV2::UnwrapNamed { from, to } => InstructionV2::UnwrapNamed {
            from: rt(from),
            to: rt(to),
        },
        InstructionV2::MapMake { map_ty } => InstructionV2::MapMake { map_ty: rt(map_ty) },
        InstructionV2::MapGetAt { map_ty, source } => InstructionV2::MapGetAt {
            map_ty: rt(map_ty),
            source,
        },
        InstructionV2::MapSetAt { map_ty, source } => InstructionV2::MapSetAt {
            map_ty: rt(map_ty),
            source,
        },
        InstructionV2::MapDeleteAt { map_ty, source } => InstructionV2::MapDeleteAt {
            map_ty: rt(map_ty),
            source,
        },
        InstructionV2::MapLen(ty) => InstructionV2::MapLen(rt(ty)),
        InstructionV2::MapEntriesAt {
            map_ty,
            keys_slice_ty,
            vals_slice_ty,
            source,
        } => InstructionV2::MapEntriesAt {
            map_ty: rt(map_ty),
            keys_slice_ty: rt(keys_slice_ty),
            vals_slice_ty: rt(vals_slice_ty),
            source,
        },
        _ => return None,
    })
}

// --- symbols ---
struct GlobalExport {
    global_fn_idx: usize,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    sig_key: String,
    is_hidden: bool,
    /// ABI-BOUND-01: the exporting module's language profile decides whether a
    /// cross-module signature mismatch is a cross-language
    /// E-ABI-SIGNATURE-MISMATCH or a same-language E-LINK-SIGNATURE-MISMATCH.
    language_profile: String,
    /// ABI-BOUND-01: the exporting module id, named in mismatch messages.
    module_id: String,
    /// ABI-BOUND-01: source location of the export declaration, when the
    /// frontend knows it. Mismatch diagnostics report both sides.
    source: Option<utiny_base::diagnostic::SourceSpan>,
}

struct FunctionLayout {
    fn_remaps: Vec<Vec<usize>>,
    total_fns: usize,
}

fn assign_function_indices(
    active_mods: &[&ModuleIrV2],
    entry_symbol: &str,
    bag: &mut DiagnosticBag,
) -> FunctionLayout {
    let mut entry_location: Option<(usize, usize)> = None;
    for (midx, m) in active_mods.iter().enumerate() {
        for exp in &m.exports {
            if exp.is_public && exp.symbol == entry_symbol {
                entry_location = Some((midx, exp.local_fn_idx));
            }
        }
    }
    if entry_location.is_none() {
        let mut diag = Diagnostic::project_config(
            "E-LINK-ENTRY",
            format!("no module exports required entry symbol {entry_symbol:?}"),
            "define the required entry function (e.g. main)",
        );
        diag.stage = "link".to_owned();
        diag.anchor = Some(format!("link:entry:{entry_symbol}"));
        bag.push_boxed(diag);
    }

    let mut fn_remaps: Vec<Vec<usize>> = active_mods
        .iter()
        .map(|m| vec![0; m.functions.len()])
        .collect();
    let mut next_fn_idx = 1_usize; // 0 is reserved for entry
    for (midx, m) in active_mods.iter().enumerate() {
        for (lidx, slot) in fn_remaps[midx]
            .iter_mut()
            .enumerate()
            .take(m.functions.len())
        {
            if entry_location == Some((midx, lidx)) {
                *slot = 0;
            } else {
                *slot = next_fn_idx;
                next_fn_idx += 1;
            }
        }
    }
    let total_fns = next_fn_idx;
    FunctionLayout {
        fn_remaps,
        total_fns,
    }
}

fn build_symbol_map(
    active_mods: &[&ModuleIrV2],
    type_remaps: &[Vec<TypeId>],
    fn_remaps: &[Vec<usize>],
    global_table: &TypeTable,
    bag: &mut DiagnosticBag,
) -> BTreeMap<String, GlobalExport> {
    let mut symbol_map: BTreeMap<String, GlobalExport> = BTreeMap::new();
    for (midx, m) in active_mods.iter().enumerate() {
        let tremap = &type_remaps[midx];
        for exp in &m.exports {
            if !exp.is_public {
                continue;
            }
            let params: Vec<TypeId> = exp.params.iter().map(|t| tremap[t.0 as usize]).collect();
            let results: Vec<TypeId> = exp.results.iter().map(|t| tremap[t.0 as usize]).collect();
            let sig_key = canonical_sig_key(global_table, &params, &results);
            if let Some(first) = symbol_map.get(&exp.symbol) {
                // P3.2e: two public exports of the same plain name across
                // modules collide at link time - the native object symbols
                // would collide at the platform linker, and VM import
                // resolution would silently pick the first module. Report the
                // collision instead of a silent first-wins (ABI-SYM-06).
                let mut diag = Diagnostic::project_config(
                    "E-ABI-SYMBOL-COLLISION",
                    format!(
                        "public symbol {:?} is exported by modules {:?} and {:?} (ABI-SYM-06)",
                        exp.symbol, first.module_id, m.module_id
                    ),
                    "rename one of the pub functions so every public export keeps a unique plain C symbol",
                );
                diag.stage = "link".to_owned();
                diag.anchor = Some(format!("link:collision:{}", exp.symbol));
                bag.push_boxed(diag);
                continue;
            }
            symbol_map.insert(
                exp.symbol.clone(),
                GlobalExport {
                    global_fn_idx: fn_remaps[midx][exp.local_fn_idx],
                    params,
                    results,
                    sig_key,
                    is_hidden: exp.is_hidden,
                    language_profile: m.language_profile.clone(),
                    module_id: m.module_id.clone(),
                    source: exp.source.clone(),
                },
            );
        }
    }
    symbol_map
}

fn canonical_sig_key(table: &TypeTable, params: &[TypeId], results: &[TypeId]) -> String {
    let mut out = String::from("(");
    for (i, &p) in params.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        format_canonical_type(table, p, &mut out, 0);
    }
    out.push_str(")->(");
    for (i, &r) in results.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        format_canonical_type(table, r, &mut out, 0);
    }
    out.push(')');
    out
}

// --- type_compat ---
/// ABI-BOUND-01: when linking an import to an export, only a pointer's
/// `const`/`mut` qualification may differ between the two declarations. The
/// pointee and every other qualifier must still match exactly.
fn pointer_qualifier_compat(table: &TypeTable, a: TypeId, b: TypeId) -> bool {
    if a == b {
        return true;
    }
    match (table.get(a), table.get(b)) {
        (
            Some(TypeKind::Pointer {
                target: t1,
                qualifiers: q1,
                allow_arithmetic: c1,
            }),
            Some(TypeKind::Pointer {
                target: t2,
                qualifiers: q2,
                allow_arithmetic: c2,
            }),
        ) => {
            t1 == t2
                && c1 == c2
                && q1.is_volatile == q2.is_volatile
                && q1.is_restrict == q2.is_restrict
                && q1.is_atomic == q2.is_atomic
        }
        _ => false,
    }
}

/// Checks ISO C11 §6.2.7p1 cross-TU pointer compatibility:
/// 1. Opaque forward-declared struct/union pointer (`Pointer { target: Unit }`) matches
///    concrete `Pointer { target: Struct | Union }`.
/// 2. Anonymous `typedef struct { ... }` / `typedef union { ... }` (`__anon_struct_*` /
///    `__anon_union_*`) with identical member names, offsets, size, align, and compatible field types.
fn opaque_link_type_compat(table: &TypeTable, a: TypeId, b: TypeId) -> bool {
    if a == b {
        return true;
    }
    match (table.get(a), table.get(b)) {
        (
            Some(TypeKind::Pointer {
                target: t1,
                qualifiers: q1,
                ..
            }),
            Some(TypeKind::Pointer {
                target: t2,
                qualifiers: q2,
                ..
            }),
        ) if q1.is_const == q2.is_const => {
            let k1 = table.get(*t1);
            let k2 = table.get(*t2);
            if (matches!(k1, Some(TypeKind::Unit))
                && matches!(k2, Some(TypeKind::Struct { .. } | TypeKind::Union { .. })))
                || (matches!(k2, Some(TypeKind::Unit))
                    && matches!(k1, Some(TypeKind::Struct { .. } | TypeKind::Union { .. })))
            {
                return true;
            }
            anon_aggregate_layout_compat(table, *t1, *t2)
        }
        _ => false,
    }
}

/// ABI-VER-03: a candidate struct entry only unifies when every field keeps
/// its name, offset, bitfield width and scalar class. Incoming field types
/// resolve through the linker's remap; pointer fields may differ only by
/// qualifiers (ABI-BOUND-01). A collision leaves both entries distinct so the
/// import check reports E-LINK-SIGNATURE-MISMATCH.
fn struct_fields_unify(
    fields: &[StructFieldDef],
    candidate: &TypeKind,
    local: &TypeTable,
    global: &mut TypeTable,
    memo: &mut [Option<TypeId>],
) -> bool {
    let TypeKind::Struct { fields: ef, .. } = candidate else {
        return false;
    };
    let ef = ef.clone();
    fields.len() == ef.len()
        && fields.iter().zip(&ef).all(|(lf, gf)| {
            lf.name == gf.name
                && lf.byte_offset == gf.byte_offset
                && lf.bitfield == gf.bitfield
                && {
                    let mapped = remap_type_id(lf.ty, local, global, memo);
                    mapped == gf.ty || pointer_qualifier_compat(global, mapped, gf.ty)
                }
        })
}

/// ABI-VER-03: same reasoning for tagged enums: every variant must keep its
/// name, tag and payload scalar classes, or both entries stay distinct and
/// aggregate fields referencing them compare unequal at the import check.
fn tagged_variants_unify(
    variants: &[TaggedVariantDef],
    candidate: &TypeKind,
    local: &TypeTable,
    global: &mut TypeTable,
    memo: &mut [Option<TypeId>],
) -> bool {
    let TypeKind::TaggedEnum { variants: ev, .. } = candidate else {
        return false;
    };
    let ev = ev.clone();
    variants.len() == ev.len()
        && variants.iter().zip(&ev).all(|(lv, gv)| {
            lv.name == gv.name
                && lv.tag == gv.tag
                && lv.payload.len() == gv.payload.len()
                && lv
                    .payload
                    .iter()
                    .zip(&gv.payload)
                    .all(|(&lp, &gp)| remap_type_id(lp, local, global, memo) == gp)
        })
}

fn anon_aggregate_layout_compat(table: &TypeTable, a: TypeId, b: TypeId) -> bool {
    if a == b {
        return true;
    }
    match (table.get(a), table.get(b)) {
        (
            Some(TypeKind::Struct {
                nominal_id: n1,
                fields: f1,
                size: s1,
                align: a1,
                has_flex_array: fl1,
            }),
            Some(TypeKind::Struct {
                nominal_id: n2,
                fields: f2,
                size: s2,
                align: a2,
                has_flex_array: fl2,
            }),
        ) if n1.name.starts_with("__anon_struct_")
            && n2.name.starts_with("__anon_struct_")
            && s1 == s2
            && a1 == a2
            && fl1 == fl2
            && f1.len() == f2.len() =>
        {
            f1.iter().zip(f2.iter()).all(|(x, y)| {
                x.name == y.name
                    && x.byte_offset == y.byte_offset
                    && x.bitfield == y.bitfield
                    && (x.ty == y.ty
                        || opaque_link_type_compat(table, x.ty, y.ty)
                        || anon_aggregate_layout_compat(table, x.ty, y.ty))
            })
        }
        (
            Some(TypeKind::Union {
                nominal_id: n1,
                fields: f1,
                size: s1,
                align: a1,
            }),
            Some(TypeKind::Union {
                nominal_id: n2,
                fields: f2,
                size: s2,
                align: a2,
            }),
        ) if n1.name.starts_with("__anon_union_")
            && n2.name.starts_with("__anon_union_")
            && s1 == s2
            && a1 == a2
            && f1.len() == f2.len() =>
        {
            f1.iter().zip(f2.iter()).all(|(x, y)| {
                x.name == y.name
                    && (x.ty == y.ty
                        || opaque_link_type_compat(table, x.ty, y.ty)
                        || anon_aggregate_layout_compat(table, x.ty, y.ty))
            })
        }
        _ => false,
    }
}
