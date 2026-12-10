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

pub(super) fn leaked_allocation(
    func: &FunctionIrV2,
    site: u32,
    span: Option<&SourceSpan>,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-UB-LEAK",
        format!(
            "function {:?} allocates heap memory that is released on no path and never escapes (allocation site {site}; memory leak)",
            func.name
        ),
        format!(
            "release the allocation with a matching free on every path, or return it to the caller so ownership leaves {:?} (check --miri)",
            func.name
        ),
    );
    diagnostic.primary = span.map(|span| Box::new(span.clone()));
    diagnostic.anchor = Some(format!("check:ub:lifecycle:{}", func.name));
    diagnostic
}

pub(super) fn null_deref(func: &FunctionIrV2, span: Option<&SourceSpan>) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-UB-NULL-DEREF",
        format!(
            "function {:?} dereferences the proven-null constant `null` (null-pointer dereference)",
            func.name
        ),
        format!(
            "guard the pointer before the load or store in {:?}, or pass a real allocation (check --miri)",
            func.name
        ),
    );
    diagnostic.primary = span.map(|span| Box::new(span.clone()));
    diagnostic.anchor = Some(format!("check:ub:lifecycle:{}", func.name));
    diagnostic
}

pub(super) fn null_arg(
    func: &FunctionIrV2,
    callee: usize,
    param: usize,
    span: Option<&SourceSpan>,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-UB-NULL-ARG",
        format!(
            "function {:?} passes the proven-null constant `null` to parameter {param} of function #{callee}, which dereferences it on every path (null-pointer dereference at the call site)",
            func.name
        ),
        format!(
            "check the pointer for `null` before the call in {:?}, or make the callee tolerate missing data (check --miri)",
            func.name
        ),
    );
    diagnostic.primary = span.map(|span| Box::new(span.clone()));
    diagnostic.anchor = Some(format!("check:ub:lifecycle:{}", func.name));
    diagnostic
}

pub(super) fn uninitialized_read(
    func: &FunctionIrV2,
    site: u32,
    span: Option<&SourceSpan>,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-UB-UNINITIALIZED-READ",
        format!(
            "function {:?} reads heap memory before it was initialized (allocation site {site}; uninitialized read)",
            func.name
        ),
        format!(
            "initialize heap memory through a store before loading from it, or use a zero-initializing allocator such as calloc in {:?} (check --miri)",
            func.name
        ),
    );
    diagnostic.primary = span.map(|span| Box::new(span.clone()));
    diagnostic.anchor = Some(format!("check:ub:lifecycle:{}", func.name));
    diagnostic
}

pub(super) fn out_of_bounds(
    func: &FunctionIrV2,
    site: u32,
    offset: i64,
    len: u64,
    span: Option<&SourceSpan>,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-UB-PTR-OUT-OF-BOUNDS",
        format!(
            "function {:?} computes a pointer {offset} bytes into allocation site {site} of {len} bytes (static out-of-bounds)",
            func.name
        ),
        format!(
            "keep pointer arithmetic within the allocation's bounds in {:?}, or grow the allocation (check --miri)",
            func.name
        ),
    );
    diagnostic.primary = span.map(|span| Box::new(span.clone()));
    diagnostic.anchor = Some(format!("check:ub:lifecycle:{}", func.name));
    diagnostic
}
