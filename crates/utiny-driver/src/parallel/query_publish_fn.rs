//! Publishes one verified module into the five-layer query engine
//! (P4.2b Hir keyed by interface fingerprint; P4.2c Signature/Body mirrors).

use utiny_ir::v2::VerifiedModuleIrV2;
use utiny_query::fingerprint_str;

use crate::query_layers::{QueryDep, QueryLayer, QueryLayers, QueryValue};

/// Records Signature, Body and Hir for one compiled unit. The local layers
/// carry only source/toolchain edges — a dependent's Hir cell must never
/// stale this unit's own Signature/Body.
pub(super) fn publish_unit_layers(
    queries: &QueryLayers,
    mid: &str,
    vm: &VerifiedModuleIrV2,
    expected: &[QueryDep],
) {
    let module = vm.module();
    let iface_digest = module.interface_digest.clone();
    let local_deps: Vec<QueryDep> = expected
        .iter()
        .filter(|dep| !matches!(dep, QueryDep::Layer(_, _)))
        .cloned()
        .collect();
    // Signature mirrors the interface surface: exports and imports only, so
    // private helpers (and their bodies) never turn a dependent stale.
    let mut sig_lines: Vec<String> = module
        .exports
        .iter()
        .filter(|e| e.is_public)
        .map(|e| format!("export {}({:?}) -> {:?}", e.symbol, e.params, e.results))
        .chain(
            module
                .imports
                .iter()
                .map(|i| format!("import {}({:?}) -> {:?}", i.symbol, i.params, i.results)),
        )
        .collect();
    sig_lines.sort();
    sig_lines.push(format!("iface:{}", iface_digest));
    let mut body_lines: Vec<String> = module
        .functions
        .iter()
        .map(|f| {
            let insts: usize = f.blocks.iter().map(|b| b.instructions.len()).sum();
            format!("fn {} blocks={} insts={}", f.name, f.blocks.len(), insts)
        })
        .collect();
    body_lines.sort();
    queries.publish(
        QueryLayer::Signature,
        mid,
        QueryValue::Text(sig_lines.join("\n")),
        &local_deps,
    );
    queries.publish(
        QueryLayer::Body,
        mid,
        QueryValue::Text(body_lines.join("\n")),
        &local_deps,
    );
    queries.publish(
        QueryLayer::Hir,
        mid,
        QueryValue::Hir {
            module: Box::new(vm.clone()),
            content_fingerprint: fingerprint_str(&iface_digest),
        },
        expected,
    );
}
