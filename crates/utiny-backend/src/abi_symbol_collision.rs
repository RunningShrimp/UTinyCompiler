//! ABI-SYM-06: the same public symbol exported from more than one module.
//!
//! Header and manifest generation are pure functions of the verified modules, so
//! both emitters call this check before merging. The diagnostic names both
//! module ids and carries both declaration spans when the frontend recorded them
//! in `ExportFunc::source` (C modular and minilang frontends do; compiler
//! generated helpers do not).

use std::collections::BTreeMap;

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, RelatedSpan, SourceSpan};
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::abi_header::abi_error;

/// Rejects a public, non-hidden export symbol seen in two declarations.
///
/// This covers both a symbol exported by two modules and the same symbol
/// exported twice by one module: in both cases the merged C ABI surface would
/// name one symbol twice.
pub(crate) fn ensure_unique_public_exports(modules: &[VerifiedModuleIrV2]) -> DiagnosticResult<()> {
    let mut seen: BTreeMap<&str, (&str, Option<&SourceSpan>)> = BTreeMap::new();
    for module in modules {
        let m = module.module();
        for export in m.exports.iter().filter(|e| e.is_public && !e.is_hidden) {
            if let Some(&(first_module, first_source)) = seen.get(export.symbol.as_str()) {
                return Err(collision_error(
                    &export.symbol,
                    first_module,
                    first_source,
                    &m.module_id,
                    export.source.as_ref(),
                ));
            }
            seen.insert(
                export.symbol.as_str(),
                (m.module_id.as_str(), export.source.as_ref()),
            );
        }
    }
    Ok(())
}

fn collision_error(
    symbol: &str,
    first_module: &str,
    first: Option<&SourceSpan>,
    second_module: &str,
    second: Option<&SourceSpan>,
) -> Box<Diagnostic> {
    let mut diag = abi_error(
        "E-ABI-SYMBOL-COLLISION",
        format!(
            "public export symbol {symbol:?} is exported more than once (ABI-SYM-06): module {first_module:?} and module {second_module:?}"
        ),
        "give each public export a unique symbol; internal helpers must be hidden from the C ABI surface (SPEC-ABI-001 6.4)",
    );
    let mut related = Vec::new();
    if let Some(span) = first {
        related.push(RelatedSpan::new(
            &span.file,
            span.start,
            span.end,
            format!("first export of {symbol:?} (module {first_module:?})"),
        ));
    }
    if let Some(span) = second {
        related.push(RelatedSpan::new(
            &span.file,
            span.start,
            span.end,
            format!("second export of {symbol:?} (module {second_module:?})"),
        ));
        diag.primary = Some(Box::new(span.clone()));
    } else if let Some(span) = first {
        diag.primary = Some(Box::new(span.clone()));
    }
    diag.related = Box::new(related);
    diag
}
