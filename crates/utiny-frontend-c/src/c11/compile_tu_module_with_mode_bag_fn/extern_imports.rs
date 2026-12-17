use super::*;

/// Collects one extern import per declared function that has no definition in
/// this translation unit.
pub(super) fn collect_extern_imports(
    all_signatures: &BTreeMap<String, Signature>,
    function_indices: &BTreeMap<String, usize>,
    declaration_spans: &BTreeMap<String, SourceSpan>,
    env: &mut C11TypeEnv,
) -> (Vec<ImportFunc>, BTreeMap<String, usize>) {
    let mut candidate_imports: Vec<ImportFunc> = Vec::new();
    let mut extern_map: BTreeMap<String, usize> = BTreeMap::new();
    for (name, sig) in all_signatures {
        if function_indices.contains_key(name) {
            continue;
        }
        let params: Vec<_> = sig.params.iter().map(|t| env.intern_ir(t)).collect();
        let results = if sig.return_type == C11Type::Void {
            Vec::new()
        } else {
            vec![env.intern_ir(&sig.return_type)]
        };
        let idx = candidate_imports.len();
        extern_map.insert(name.clone(), idx);
        candidate_imports.push(ImportFunc {
            symbol: name.clone(),
            params,
            results,
            source: declaration_spans[name].clone(),
        });
    }
    (candidate_imports, extern_map)
}

/// Appends one import per block-scope `extern` function the TU does not
/// define (C11 6.2.2p5). Call sites emitted placeholder indices
/// `extern_map.len() + slot` during body descent — the same `CallExtern`
/// path as file-scope prototypes — so appending in declaration order turns
/// every placeholder into a real index; the shared used-import remap then
/// compacts declarations that are never called away.
pub(super) fn append_block_extern_imports(
    candidate_imports: &mut Vec<ImportFunc>,
    env: &mut C11TypeEnv,
) {
    use super::super::c11_result::BlockExternFn;

    let mut by_slot: Vec<(usize, String, BlockExternFn)> = env
        .block_extern_fns
        .iter()
        .map(|(name, (slot, declared))| (*slot, name.clone(), declared.clone()))
        .collect();
    by_slot.sort_unstable_by_key(|(slot, _, _)| *slot);
    for (_slot, name, declared) in by_slot {
        let params: Vec<_> = declared.params.iter().map(|t| env.intern_ir(t)).collect();
        let results = if declared.return_type == C11Type::Void {
            Vec::new()
        } else {
            vec![env.intern_ir(&declared.return_type)]
        };
        candidate_imports.push(ImportFunc {
            symbol: name,
            params,
            results,
            source: declared.source,
        });
    }
}
