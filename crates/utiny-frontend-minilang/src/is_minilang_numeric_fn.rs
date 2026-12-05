pub(crate) fn is_minilang_numeric(name: &str) -> bool {
    matches!(name, "i32" | "i64" | "f64")
}
