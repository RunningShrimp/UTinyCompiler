//! N-04 (2026-12-18): source storage class of file-scope variables.
//! The function-only `exports` surface cannot carry it, so the frontend
//! records the external-linkage data definitions in
//! `ModuleIrV2::data_exports` and this module folds them into the
//! `GlobalDefIR::is_public` flags at the one call site that renders the
//! entry-less C text.

use std::collections::BTreeSet;

use super::global_const::GlobalDefs;

/// Marks every data definition whose name the frontend recorded as an
/// external-linkage definition (tentative definitions included, C11 6.9.2)
/// as `is_public`, so the C renderer emits it WITHOUT `static` and other
/// translation units' `extern` references bind at link time. `static`
/// definitions keep `is_public == false`; `extern`-only declarations never
/// become definitions. The llvm-ir route keeps its own cell-naming gap
/// (N01D-03) and the linked routes keep the runtime init chain, so callers
/// apply this where the entry-less C text is built.
pub fn apply_data_exports(gdefs: &mut GlobalDefs, data_exports: &[String]) {
    let external: BTreeSet<&str> = data_exports.iter().map(String::as_str).collect();
    for d in &mut gdefs.defs {
        if external.contains(d.name.as_str()) {
            d.is_public = true;
        }
    }
}
