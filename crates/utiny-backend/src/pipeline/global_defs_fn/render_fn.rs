//! N-03 (2026-12-18): assembles the module-level data section of the
//! entry-less C text — nominal type definitions first (the data definitions
//! spell their types), then the string-literal objects, then the value cells
//! and finally the address-constant cells, which reference the objects and
//! functions before them.

use std::collections::BTreeMap;

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::types::{TypeId, TypeTable};

use super::const_text_fn::{RenderCtx, render_c_def_ctx};
use super::def_order_fn::order_defs;
use super::global_const::{GlobalConst, GlobalDefIR, GlobalDefs};
use super::type_defs_fn::render_type_defs;

/// The full data-definition lines for one entry-less module: type
/// definitions, literal objects, value cells, address-constant cells.
pub fn render_module_data_defs(
    table: &TypeTable,
    gdefs: &GlobalDefs,
    fn_names: &BTreeMap<String, String>,
) -> DiagnosticResult<Vec<String>> {
    let mut cell_tys: BTreeMap<String, TypeId> = gdefs
        .defs
        .iter()
        .chain(gdefs.lits.iter())
        .map(|d| (d.name.clone(), d.content_ty))
        .collect();
    // W9M-3: an interface array an initializer addresses keeps the element
    // form (`&ext_arr[0]`), so its cell type must be known here as well.
    for (name, ptr_ty) in &gdefs.extern_refs {
        cell_tys.insert(name.clone(), super::pointee_of(table, *ptr_ty)?);
    }
    let ctx = RenderCtx {
        cell_tys: &cell_tys,
        fn_names,
    };
    let mut lines = render_type_defs(table, &gdefs.defs, &gdefs.lits)?;
    for d in &gdefs.lits {
        lines.push(render_c_def_ctx(table, d, &ctx)?);
    }
    let mut value_defs = Vec::new();
    let mut address_defs = Vec::new();
    for d in &gdefs.defs {
        let is_address_init = matches!(
            &d.init,
            Some(GlobalConst::PtrCell { .. }) | Some(GlobalConst::FnAddr { .. })
        );
        if is_address_init {
            address_defs.push(d);
        } else {
            value_defs.push(d);
        }
    }
    let mut ordered: Vec<&GlobalDefIR> = value_defs;
    ordered.extend(address_defs);
    for idx in order_defs(&ordered)? {
        lines.push(render_c_def_ctx(table, ordered[idx], &ctx)?);
    }
    Ok(lines)
}
