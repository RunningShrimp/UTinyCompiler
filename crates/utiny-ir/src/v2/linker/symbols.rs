use super::*;

pub(super) struct GlobalExport {
    pub(super) global_fn_idx: usize,
    pub(super) params: Vec<TypeId>,
    pub(super) results: Vec<TypeId>,
    pub(super) sig_key: String,
    pub(super) is_hidden: bool,
    /// ABI-BOUND-01: the exporting module's language profile decides whether a
    /// cross-module signature mismatch is a cross-language
    /// E-ABI-SIGNATURE-MISMATCH or a same-language E-LINK-SIGNATURE-MISMATCH.
    pub(super) language_profile: String,
    /// ABI-BOUND-01: the exporting module id, named in mismatch messages.
    pub(super) module_id: String,
    /// ABI-BOUND-01: source location of the export declaration, when the
    /// frontend knows it. Mismatch diagnostics report both sides.
    pub(super) source: Option<utiny_core::diagnostic::SourceSpan>,
}

pub(super) struct FunctionLayout {
    pub(super) fn_remaps: Vec<Vec<usize>>,
    pub(super) total_fns: usize,
}

pub(super) fn assign_function_indices(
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

pub(super) fn build_symbol_map(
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

pub(super) fn canonical_sig_key(
    table: &TypeTable,
    params: &[TypeId],
    results: &[TypeId],
) -> String {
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
