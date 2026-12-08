use super::*;

pub(super) struct LibraryIndex<'a> {
    pub(super) mods: Vec<&'a ModuleIrV2>,
    pub(super) sym_to_idx: BTreeMap<String, usize>,
}

pub(super) fn index_libraries<'a>(libraries: &[&'a VerifiedLibraryArchive]) -> LibraryIndex<'a> {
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

pub(super) fn collect_active_modules(modules: &[VerifiedModuleIrV2]) -> Vec<&ModuleIrV2> {
    let mut active_mods: Vec<&ModuleIrV2> =
        modules.iter().map(VerifiedModuleIrV2::module).collect();
    active_mods.sort_by(|a, b| a.module_id.cmp(&b.module_id));
    active_mods
}

pub(super) fn collect_primary_exports(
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

pub(super) fn pull_reachable_modules<'a>(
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
