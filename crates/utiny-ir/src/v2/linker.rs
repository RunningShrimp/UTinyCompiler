use std::collections::{BTreeMap, BTreeSet, VecDeque};

use utiny_core::diagnostic::{Diagnostic, DiagnosticLimits, DiagnosticResult};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};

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
use super::verify::verify_ir_v2;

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

    // Primary modules in deterministic sorted order by module_id
    let mut active_mods: Vec<&ModuleIrV2> =
        modules.iter().map(VerifiedModuleIrV2::module).collect();
    active_mods.sort_by(|a, b| a.module_id.cmp(&b.module_id));

    let mut active_exports: BTreeSet<String> = BTreeSet::new();
    for m in &active_mods {
        for exp in &m.exports {
            if exp.is_public && !active_exports.insert(exp.symbol.clone()) {
                let mut diag = Diagnostic::project_config(
                    "E-LINK-DUPLICATE-SYMBOL",
                    format!("duplicate exported symbol {:?}", exp.symbol),
                    "ensure each exported symbol is defined in only one module",
                );
                diag.stage = "link".to_owned();
                diag.anchor = Some(format!("link:dup:{}", exp.symbol));
                bag.push_boxed(diag);
            }
        }
    }

    // Demand-pull reachable library modules
    let mut pulled_lib_indices: BTreeSet<usize> = BTreeSet::new();
    let mut pending_imports: VecDeque<String> = VecDeque::new();
    for m in &active_mods {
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

    // 2. Merge local TypeTables into one normalized global TypeTable
    let mut global_table = TypeTable::new_v2();
    let mut type_remaps: Vec<Vec<TypeId>> = Vec::with_capacity(active_mods.len());
    for m in &active_mods {
        let remap = merge_type_table(&m.local_type_table, &mut global_table);
        type_remaps.push(remap);
    }

    // 3. Assign global function indices (placing `entry_symbol` at index 0!)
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

    // 4. Build global export map & check every ImportFunc resolves with matching signature
    struct GlobalExport {
        global_fn_idx: usize,
        params: Vec<TypeId>,
        results: Vec<TypeId>,
        sig_key: String,
    }
    let mut symbol_map: BTreeMap<String, GlobalExport> = BTreeMap::new();
    for (midx, m) in active_mods.iter().enumerate() {
        let tremap = &type_remaps[midx];
        for exp in &m.exports {
            if !exp.is_public {
                continue;
            }
            let params: Vec<TypeId> = exp.params.iter().map(|t| tremap[t.0 as usize]).collect();
            let results: Vec<TypeId> = exp.results.iter().map(|t| tremap[t.0 as usize]).collect();
            let sig_key = canonical_sig_key(&global_table, &params, &results);
            symbol_map
                .entry(exp.symbol.clone())
                .or_insert(GlobalExport {
                    global_fn_idx: fn_remaps[midx][exp.local_fn_idx],
                    params,
                    results,
                    sig_key,
                });
        }
    }

    // Native-external imports collected across all modules (AC-NATIVE-07).
    let mut extern_imports: Vec<ImportFunc> = Vec::new();
    let mut import_resolutions: Vec<Vec<ResolvedImportTarget>> =
        Vec::with_capacity(active_mods.len());
    for (midx, m) in active_mods.iter().enumerate() {
        let tremap = &type_remaps[midx];
        let mut resolved = Vec::with_capacity(m.imports.len());
        for imp in &m.imports {
            let Some(exp) = symbol_map.get(&imp.symbol) else {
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
            let imp_key = canonical_sig_key(&global_table, &imp_params, &imp_results);
            let exact_match =
                exp.params == imp_params && exp.results == imp_results && exp.sig_key == imp_key;
            let opaque_match = !exact_match
                && imp_params.len() == exp.params.len()
                && imp_results.len() == exp.results.len()
                && imp_params
                    .iter()
                    .zip(&exp.params)
                    .all(|(&a, &b)| opaque_link_type_compat(&global_table, a, b))
                && imp_results
                    .iter()
                    .zip(&exp.results)
                    .all(|(&a, &b)| opaque_link_type_compat(&global_table, a, b));
            if !exact_match && !opaque_match {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-LINK-SIGNATURE-MISMATCH",
                    "link",
                    format!(
                        "signature mismatch for external symbol {:?}: expected {} but definition has {}",
                        imp.symbol, imp_key, exp.sig_key
                    ),
                    imp.source.clone(),
                    "ensure declarations and definitions agree on parameter and return types",
                );
                diag.expected = Some(Box::new(imp_key.into()));
                diag.actual = Some(Box::new(exp.sig_key.clone().into()));
                diag.anchor = Some(format!("link:sig:{}:{}", m.module_id, imp.symbol));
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
                needs_cast: opaque_match,
                source: imp.source.clone(),
            });
        }
        import_resolutions.push(resolved);
    }

    if !bag.is_empty() {
        return Err(bag);
    }

    // 5. Relocate all functions & itables into unified global arrays
    let total_fns = next_fn_idx;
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
                extern_imports.len(),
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
        functions,
        itables: global_itables,
        extern_imports,
    };

    // Mandatory whole-program verification before returning VerifiedIrV2!
    verify_ir_v2(program, language_profile).map_err(|diag| {
        let mut bag = DiagnosticBag::new(limits);
        bag.push_boxed(diag);
        bag
    })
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
            nominal_id.def_digest = utiny_core::source::digest_bytes(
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
                memo[id.0 as usize] = Some(gid);
                return gid;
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
            nominal_id.def_digest = utiny_core::source::digest_bytes(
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
                memo[id.0 as usize] = Some(gid);
                return gid;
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

struct ResolvedImportTarget {
    global_fn_idx: usize,
    imp_params: Vec<TypeId>,
    exp_params: Vec<TypeId>,
    imp_results: Vec<TypeId>,
    exp_results: Vec<TypeId>,
    needs_cast: bool,
    source: utiny_core::diagnostic::SourceSpan,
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
            source: utiny_core::diagnostic::SourceSpan {
                file: String::new(),
                start: 0,
                end: 0,
            },
        }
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

fn relocate_inst(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
    fremap: &[usize],
    imp_res: &[ResolvedImportTarget],
    itable_base: usize,
) -> InstructionV2 {
    match inst.clone() {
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
        InstructionV2::SliceFromArrayPtr {
            slice_ty,
            array_ptr_ty,
        } => InstructionV2::SliceFromArrayPtr {
            slice_ty: rt(slice_ty),
            array_ptr_ty: rt(array_ptr_ty),
        },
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
        other => other,
    }
}
