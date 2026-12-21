//! r18-c52: order emitted data definitions so an initializer that takes the
//! address of another cell (`font_vga_8x8.data = &fontdata_8x8.data[0]`)
//! follows the definition it references. The sort is stable with respect to
//! the caller's order (value cells first, then top-level address cells).

use std::collections::BTreeSet;

use utiny_core::diagnostic::DiagnosticResult;

use super::dynamic_init;
use super::global_const::{GlobalConst, GlobalDefIR};

pub(super) fn order_defs(defs: &[&GlobalDefIR]) -> DiagnosticResult<Vec<usize>> {
    let names: BTreeSet<&str> = defs.iter().map(|d| d.name.as_str()).collect();
    let mut deps: Vec<BTreeSet<String>> = Vec::with_capacity(defs.len());
    for d in defs {
        let mut set = BTreeSet::new();
        if let Some(init) = &d.init {
            collect_refs(init, &mut set);
        }
        set.remove(&d.name);
        set.retain(|dep| names.contains(dep.as_str()));
        deps.push(set);
    }
    let mut done: BTreeSet<String> = BTreeSet::new();
    let mut remaining: Vec<usize> = (0..defs.len()).collect();
    let mut ordered = Vec::with_capacity(defs.len());
    while !remaining.is_empty() {
        let mut progressed = false;
        let mut still = Vec::new();
        for &idx in &remaining {
            if deps[idx].iter().all(|dep| done.contains(dep)) {
                ordered.push(idx);
                done.insert(defs[idx].name.clone());
                progressed = true;
            } else {
                still.push(idx);
            }
        }
        if !progressed {
            return Err(dynamic_init(
                "a cycle of module-level cell address initializers",
            ));
        }
        remaining = still;
    }
    Ok(ordered)
}

fn collect_refs(k: &GlobalConst, out: &mut BTreeSet<String>) {
    match k {
        GlobalConst::PtrCell { base, .. } => {
            out.insert(base.clone());
        }
        GlobalConst::Agg(items) => {
            for item in items {
                collect_refs(item, out);
            }
        }
        GlobalConst::UnionInit { value, .. } => collect_refs(value, out),
        GlobalConst::FlexAgg { fixed, tail, .. } => {
            for item in fixed {
                collect_refs(item, out);
            }
            collect_refs(tail, out);
        }
        GlobalConst::Scalar { .. }
        | GlobalConst::Float { .. }
        | GlobalConst::Null
        | GlobalConst::Str(_)
        | GlobalConst::FnAddr { .. } => {}
    }
}
