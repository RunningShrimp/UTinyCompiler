use utiny_core::diagnostic::RelatedSpan;

use super::layout_compat::signature_layout_only_mismatch;
use super::symbols::{GlobalExport, canonical_sig_key};
use super::type_compat::{opaque_link_type_compat, pointer_qualifier_compat};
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
                    // The module's local TypeIds must be remapped into the merged
                    // global type table like every other function signature.
                    let ext_idx = extern_imports.len();
                    let mut mapped = imp.clone();
                    mapped.params = imp.params.iter().map(|t| tremap[t.0 as usize]).collect();
                    mapped.results = imp.results.iter().map(|t| tremap[t.0 as usize]).collect();
                    extern_imports.push(mapped);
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
