//! Inlined translation-unit detection for per-file C11 compilation.
//!
//! ISO C single-unit translation (expat's `xmltok.c` `#include "xmltok_impl.c"`
//! idiom): a `.c` file that is quote-included from any same-profile module
//! file must not compile as its own unit — the host unit inlines it via the
//! preprocessor text pool. This helper collects that inline set so
//! `compile_c_unit` can skip the parts.

use std::collections::BTreeSet;

/// Returns the set of workspace-logical paths that are textually inlined by
/// other same-profile module files and therefore must not compile standalone.
pub(super) fn collect_inlined_units(
    ws: &super::WorkspaceSnapshot,
    profile: &str,
) -> BTreeSet<String> {
    // Collect every same-profile module file (self included: xmltok.c
    // declares its own `#include "xmltok_impl.c"` parts).
    let mut sibling_files: BTreeSet<String> = BTreeSet::new();
    for m in &ws.modules {
        if m.language_profile == profile {
            for f in &m.files {
                sibling_files.insert(f.clone());
            }
        }
    }
    let mut inlined_units: BTreeSet<String> = BTreeSet::new();
    for fpath in &sibling_files {
        if !fpath.ends_with(".c") {
            continue;
        }
        let Some(cf) = ws.snapshot.files.iter().find(|f| f.logical_path == *fpath) else {
            continue;
        };
        let Ok(src) = std::str::from_utf8(&cf.bytes) else {
            continue;
        };
        for line in src.lines() {
            let Some(rest) = line.trim().strip_prefix('#') else {
                continue;
            };
            let rest = rest.trim_start();
            if !rest.starts_with("include") {
                continue;
            }
            if let Some(target) = rest
                .trim_start_matches("include")
                .trim_start()
                .strip_prefix('"')
                .and_then(|s| s.split('"').next())
            {
                if target.ends_with(".c") {
                    // include targets are relative spellings; the unit set
                    // uses workspace-logical paths, so match on suffix.
                    if let Some(full) = sibling_files
                        .iter()
                        .find(|f| f.as_str() == target || f.ends_with(&format!("/{target}")))
                    {
                        inlined_units.insert(full.clone());
                    }
                }
            }
        }
    }

    inlined_units
}
