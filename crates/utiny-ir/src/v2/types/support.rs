use utiny_core::diagnostic::Diagnostic;

pub(super) fn align_up_8(n: u64) -> u64 {
    (n.saturating_add(7)) & !7
}

pub(super) fn type_table_err(code: &str, message: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(code, message, "rebuild with a valid IR v2 type table")
}
