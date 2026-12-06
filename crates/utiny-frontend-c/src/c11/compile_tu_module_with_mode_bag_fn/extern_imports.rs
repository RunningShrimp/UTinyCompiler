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
