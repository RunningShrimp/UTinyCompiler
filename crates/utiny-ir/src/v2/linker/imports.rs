use super::symbols::{GlobalExport, canonical_sig_key};
use super::type_compat::opaque_link_type_compat;
use super::*;

pub(super) struct ResolvedImportTarget {
    pub(super) global_fn_idx: usize,
    pub(super) imp_params: Vec<TypeId>,
    pub(super) exp_params: Vec<TypeId>,
    pub(super) imp_results: Vec<TypeId>,
    pub(super) exp_results: Vec<TypeId>,
    pub(super) needs_cast: bool,
    pub(super) source: utiny_core::diagnostic::SourceSpan,
}

impl ResolvedImportTarget {
    pub(super) fn exact(global_fn_idx: usize) -> Self {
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

pub(super) struct ImportResolution {
    pub(super) extern_imports: Vec<ImportFunc>,
    pub(super) import_resolutions: Vec<Vec<ResolvedImportTarget>>,
}

pub(super) fn resolve_imports(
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

    ImportResolution {
        extern_imports,
        import_resolutions,
    }
}
