//! Deterministic `utiny.abi.v1` manifest dump (`SPEC-ABI-001` ABI-SYM-09).
//!
//! The manifest is the single source of truth for symbol, signature and
//! `layout_digest` (ABI-VER-02). It is a pure function of the verified modules:
//! public exports are sorted by symbol, key order is fixed, nothing time- or
//! path-dependent is written, so the same IR always produces the same bytes.

use std::collections::BTreeMap;

use utiny_core::diagnostic::DiagnosticResult;
use utiny_core::source::digest_bytes;
use utiny_ir::v2::{TypeId, VerifiedModuleIrV2};

use crate::abi_header::{Position, abi_error, type_key, validate_symbol};

pub const ABI_MANIFEST_NAME: &str = "utiny.abi.json";

struct Entry {
    symbol: String,
    params: Vec<String>,
    results: Vec<String>,
    layout_digest: String,
}

/// Renders the deterministic ABI manifest for every public export.
pub fn emit_abi_manifest(modules: &[VerifiedModuleIrV2]) -> DiagnosticResult<String> {
    let mut entries: Vec<Entry> = Vec::new();
    for module in modules {
        let m = module.module();
        let table = &m.local_type_table;
        for export in m
            .exports
            .iter()
            .filter(|export| export.is_public && !export.is_hidden)
        {
            validate_symbol(&export.symbol)?;
            let mut fn_types: BTreeMap<String, TypeId> = BTreeMap::new();
            let mut params = Vec::with_capacity(export.params.len());
            for &param in &export.params {
                params.push(type_key(table, param, Position::Param, &mut fn_types)?);
            }
            if export.results.len() > 1 {
                return Err(abi_error(
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "public export {:?} returns {} values; a C prototype has exactly one result (ABI-CC-06)",
                        export.symbol,
                        export.results.len()
                    ),
                    "return one value and pass the rest through pointer parameters",
                ));
            }
            let mut results = Vec::with_capacity(export.results.len());
            for &result in &export.results {
                results.push(type_key(table, result, Position::Result, &mut fn_types)?);
            }
            let preimage = signature_preimage(&params, &results);
            entries.push(Entry {
                symbol: export.symbol.clone(),
                params,
                results,
                layout_digest: digest_bytes(preimage.as_bytes()),
            });
        }
    }
    entries.sort_by(|left, right| left.symbol.cmp(&right.symbol));
    for pair in entries.windows(2) {
        if pair[0].symbol == pair[1].symbol {
            return Err(abi_error(
                "E-ABI-SYMBOL-INVALID",
                format!(
                    "public export symbol {:?} is exported by more than one module (ABI-SYM-06)",
                    pair[0].symbol
                ),
                "give each public export a unique symbol",
            ));
        }
    }
    Ok(render(&entries))
}

/// The digest covers the ABI identity and the canonical signature. For the
/// types utiny.abi.v1 admits, the signature text fully determines the layout
/// (scalars, String, opaque pointers and function pointers), so two different
/// layouts cannot share a digest; by-value aggregates are rejected above.
fn signature_preimage(params: &[String], results: &[String]) -> String {
    format!("utiny.abi.v1|{}|{}", params.join(","), results.join(","))
}

fn render(entries: &[Entry]) -> String {
    let mut out = String::from(
        "{\n  \"abi\": \"utiny.abi.v1\",\n  \"abi_version\": \"1.0\",\n  \"symbols\": [\n",
    );
    for (index, entry) in entries.iter().enumerate() {
        out.push_str("    {\n");
        out.push_str(&format!("      \"symbol\": \"{}\",\n", entry.symbol));
        out.push_str(&format!(
            "      \"params\": [{}],\n",
            quote_list(&entry.params)
        ));
        out.push_str(&format!(
            "      \"results\": [{}],\n",
            quote_list(&entry.results)
        ));
        out.push_str(&format!(
            "      \"layout_digest\": \"{}\"\n",
            entry.layout_digest
        ));
        out.push_str(if index + 1 == entries.len() {
            "    }\n"
        } else {
            "    },\n"
        });
    }
    out.push_str("  ]\n}\n");
    out
}

fn quote_list(items: &[String]) -> String {
    items
        .iter()
        .map(|item| format!("\"{item}\""))
        .collect::<Vec<_>>()
        .join(", ")
}
