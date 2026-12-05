use super::*;

pub(crate) fn collect_ident_words(src: &str, out: &mut BTreeSet<String>) {
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                let c = bytes[i];
                i += 1;
                if c == q {
                    break;
                }
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &src[start..i];
            if !matches!(
                word,
                "int"
                    | "void"
                    | "char"
                    | "short"
                    | "long"
                    | "float"
                    | "double"
                    | "signed"
                    | "unsigned"
                    | "const"
                    | "volatile"
                    | "static"
                    | "extern"
                    | "inline"
                    | "struct"
                    | "union"
                    | "enum"
                    | "typedef"
                    | "return"
                    | "if"
                    | "else"
                    | "for"
                    | "while"
                    | "do"
                    | "switch"
                    | "case"
                    | "default"
                    | "break"
                    | "continue"
                    | "goto"
                    | "sizeof"
                    | "_Bool"
                    | "bool"
                    | "restrict"
                    | "_Atomic"
            ) {
                out.insert(word.to_owned());
            }
            continue;
        }
        i += 1;
    }
}

pub(crate) fn emit_unused_include_warnings(
    file_path: &str,
    unit: &PreprocessedUnit,
    bag: &mut DiagnosticBag,
) {
    if unit.direct_user_includes.is_empty() {
        return;
    }
    let mut root_idents = BTreeSet::new();
    for lo in &unit.line_origins {
        if lo.file == file_path {
            if let Some(seg) = unit.expanded.get(lo.expanded_range.clone()) {
                collect_ident_words(seg, &mut root_idents);
            }
        }
    }
    let mut used_macro_files = BTreeSet::new();
    for site in &unit.expansion_sites {
        if site.call_file == file_path {
            used_macro_files.insert(site.macro_origin.file.as_str());
        }
    }
    for inc in &unit.direct_user_includes {
        // Compute transitive headers reachable from inc.resolved_path
        let mut reachable = BTreeSet::new();
        let mut stack = vec![inc.resolved_path.as_str()];
        while let Some(cur) = stack.pop() {
            if reachable.insert(cur) {
                for (from, to) in &unit.include_edges {
                    if from == cur {
                        stack.push(to.as_str());
                    }
                }
            }
        }
        if reachable.iter().any(|h| used_macro_files.contains(h)) {
            continue;
        }
        let mut hdr_idents = BTreeSet::new();
        if let Some(seg) = unit.expanded.get(inc.expanded_range.clone()) {
            collect_ident_words(seg, &mut hdr_idents);
        }
        let any_used = hdr_idents.iter().any(|id| root_idents.contains(id));
        if !any_used {
            let mut diag = *Diagnostic::warning_with_span(
                "W-UNUSED-INCLUDE",
                "preprocess",
                format!("included header \"{}\" is not used", inc.include_name),
                SourceSpan {
                    file: file_path.to_owned(),
                    start: inc.directive_span.start,
                    end: inc.directive_span.end,
                },
                format!("remove unused `#include \"{}\"`", inc.include_name),
            );
            diag.anchor = Some(format!("include:{}", inc.include_name));
            bag.push(diag);
        }
    }
}

/// Remaps C11 diagnostic spans from preprocessed `unit.expanded` offsets back to original source
/// file offsets and attaches macro definition provenance when a span overlaps a macro expansion.
pub fn attach_preproc_provenance(diag: &mut Diagnostic, unit: &PreprocessedUnit) {
    if let Some(primary) = diag.primary.clone() {
        let mut remapped_macro = false;
        for site in &unit.expansion_sites {
            if primary.start < site.expanded_range.end && primary.end > site.expanded_range.start {
                diag.primary = Some(Box::new(SourceSpan {
                    file: site.call_file.clone(),
                    start: site.call_span.start,
                    end: site.call_span.end,
                }));
                diag.related.push(
                    RelatedSpan::new(
                        site.macro_origin.file.clone(),
                        site.macro_origin.span.start,
                        site.macro_origin.span.end,
                        format!("expanded from macro {}", site.macro_origin.name),
                    )
                    .with_kind("macro_definition"),
                );
                remapped_macro = true;
                break;
            }
        }
        if !remapped_macro {
            if let Some(mapped) = remap_span_via_line_origins(primary.start, primary.end, unit) {
                diag.primary = Some(Box::new(mapped));
            }
        }
    }

    for rel in diag.related.iter_mut() {
        if rel.kind.as_deref() == Some("macro_definition") {
            continue;
        }
        if let Some(mapped) = remap_span_via_line_origins(rel.start, rel.end, unit) {
            rel.file = mapped.file;
            rel.start = mapped.start;
            rel.end = mapped.end;
        }
    }
}

pub(crate) fn remap_span_via_line_origins(
    start: usize,
    end: usize,
    unit: &PreprocessedUnit,
) -> Option<SourceSpan> {
    let origin = unit
        .line_origins
        .iter()
        .find(|o| start >= o.expanded_range.start && start <= o.expanded_range.end)?;
    let rel_start = start.saturating_sub(origin.expanded_range.start);
    let clamped_end = end.max(start).min(origin.expanded_range.end);
    let rel_end = clamped_end.saturating_sub(origin.expanded_range.start);
    let orig_start = (origin.orig_range.start + rel_start).min(origin.orig_range.end);
    let orig_end = (origin.orig_range.start + rel_end)
        .min(origin.orig_range.end)
        .max(orig_start);
    Some(SourceSpan {
        file: origin.file.clone(),
        start: orig_start,
        end: orig_end,
    })
}
