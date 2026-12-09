use utiny_core::diagnostic::{Diagnostic, SourceSpan};

use crate::v2::inst::FunctionIrV2;

pub(super) fn use_after_free(
    func: &FunctionIrV2,
    site: u32,
    span: Option<&SourceSpan>,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-UB-USE-AFTER-FREE",
        format!(
            "function {:?} uses heap memory after it was freed (allocation site {site}; use-after-free)",
            func.name
        ),
        format!(
            "reorder {:?} so every load or store through the pointer happens before the release, or allocate a fresh block for the later use (check --miri)",
            func.name
        ),
    );
    diagnostic.primary = span.map(|span| Box::new(span.clone()));
    diagnostic.anchor = Some(format!("check:ub:lifecycle:{}", func.name));
    diagnostic
}

pub(super) fn double_free(
    func: &FunctionIrV2,
    site: u32,
    span: Option<&SourceSpan>,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-UB-DOUBLE-FREE",
        format!(
            "function {:?} releases the same heap allocation twice (allocation site {site}; double-free)",
            func.name
        ),
        format!(
            "free each allocation exactly once in {:?}: after the first release the pointer must not be freed again (check --miri)",
            func.name
        ),
    );
    diagnostic.primary = span.map(|span| Box::new(span.clone()));
    diagnostic.anchor = Some(format!("check:ub:lifecycle:{}", func.name));
    diagnostic
}
