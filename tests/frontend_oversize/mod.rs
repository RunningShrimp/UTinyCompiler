//! TEST-LAYOUT-05: every file of the frontend crates stays within 300 lines.
//!
//! `docs/coding/style-and-naming.md` (L6) asks for a split past 300 lines. The
//! split is mechanical and changes no statement, so it stops where one item is
//! longer than the limit: a function body, or a trait impl, which rustc does
//! not let continue in a second block (E0119). Each such file is registered
//! below with the line count it had when it was registered (`ADR-019`,
//! INSTANCE.md 第三十七节). A registered file may get shorter, never longer;
//! an entry goes once its file fits or is gone. Splitting the functions
//! themselves is a round of its own.

use std::fs;
use std::path::Path;

use super::{FACADE_CRATE, FRONTEND_CRATES, workspace_root};

const LIMIT: usize = 300;

/// Files that hold one function longer than the limit: (path, line cap).
const OVERSIZE_FUNCTIONS: [(&str, usize); 44] = [
    (
        "crates/utiny-stdlib/src/cpp20_stdlib/build_cpp20_builtins_module_fn.rs",
        2146,
    ),
    ("crates/utiny-frontend-c/src/c11/body/lower_expr.rs", 830),
    (
        "crates/utiny-frontend-c/src/c11/body/parse_statement.rs",
        622,
    ),
    (
        "crates/utiny-frontend-c/src/c11/parse_struct_specifier_fn.rs",
        556,
    ),
    (
        "crates/utiny-frontend-c/src/c11/body/parse_local_decl_with_attrs.rs",
        540,
    ),
    ("crates/utiny-frontend-c/src/c11/body/lower_binary.rs", 490),
    (
        "crates/utiny-frontend-c/src/c11/parse_type_specifier_with_quals_fn.rs",
        433,
    ),
    ("crates/utiny-frontend-c/src/c11/parse_top_level.rs", 387),
    (
        "crates/utiny-frontend-c/src/c11/body/lower_assignment.rs",
        369,
    ),
    (
        "crates/utiny-frontend-c/src/c11/body/emit_implicit_convert.rs",
        321,
    ),
    (
        "crates/utiny-frontend-c/src/c11/compile_tu_module_with_mode_bag_fn.rs",
        306,
    ),
    ("crates/utiny-frontend-go/src/go1/body/emit_expr.rs", 1333),
    (
        "crates/utiny-frontend-go/src/go1/body/parse_for_range.rs",
        1221,
    ),
    (
        "crates/utiny-frontend-go/src/go1/body/parse_primary_non_paren.rs",
        705,
    ),
    (
        "crates/utiny-frontend-go/src/go1/body/parse_named_statement.rs",
        702,
    ),
    (
        "crates/utiny-frontend-go/src/go1/compile_with_cache_bag_inner_fn.rs",
        506,
    ),
    (
        "crates/utiny-frontend-go/src/go1/body/parse_postfix_step.rs",
        481,
    ),
    (
        "crates/utiny-frontend-go/src/go1/body/parse_defer_stmt.rs",
        367,
    ),
    (
        "crates/utiny-frontend-go/src/go1/body/parse_closure_literal.rs",
        343,
    ),
    ("crates/utiny-frontend-go/src/go1/body/parse_select.rs", 333),
    ("crates/utiny-frontend-go/src/go1/body/store_lvalue.rs", 309),
    (
        "crates/utiny-frontend-minilang/src/check_lower/lower_expr.rs",
        395,
    ),
    (
        "crates/utiny-frontend-minilang/src/check_lower/compile_module_fn.rs",
        368,
    ),
    (
        "crates/utiny-frontend-minilang/src/check_lower/lower_stmt.rs",
        318,
    ),
    (
        "crates/utiny-frontend-python/src/runtime/emit_all_intrinsics_fn.rs",
        2846,
    ),
    (
        "crates/utiny-frontend-python/src/checker/check_stmt.rs",
        423,
    ),
    (
        "crates/utiny-frontend-python/src/checker/check_expr.rs",
        400,
    ),
    ("crates/utiny-frontend-python/src/lower/emit_expr.rs", 398),
    ("crates/utiny-frontend-python/src/lower/emit_stmt.rs", 394),
    (
        "crates/utiny-frontend-python/src/lower/emit_main_fn.rs",
        309,
    ),
    (
        "crates/utiny-frontend-python/src/explain/py3_explain_rules_fn.rs",
        302,
    ),
    ("crates/utiny-frontend-cpp/src/lower/lower_stl_op.rs", 2074),
    (
        "crates/utiny-frontend-cpp/src/sema/register_concrete_class.rs",
        738,
    ),
    ("crates/utiny-frontend-cpp/src/lower/lower_stmt.rs", 667),
    ("crates/utiny-frontend-cpp/src/lower/lower_expr.rs", 503),
    (
        "crates/utiny-frontend-cpp/src/check_expr/stl_member_call.rs",
        443,
    ),
    ("crates/utiny-frontend-cpp/src/check_expr/ident.rs", 429),
    ("crates/utiny-frontend-cpp/src/check/range_for.rs", 361),
    ("crates/utiny-frontend-cpp/src/check_expr/convert.rs", 342),
    (
        "crates/utiny-frontend-rust/src/lower/lower_builtin_call.rs",
        809,
    ),
    (
        "crates/utiny-frontend-rust/src/sema/try_builtin_method.rs",
        655,
    ),
    (
        "crates/utiny-frontend-rust/src/sema/check_expr_inner.rs",
        431,
    ),
    (
        "crates/utiny-frontend-rust/src/parser/parse_prefix_expr.rs",
        412,
    ),
    ("crates/utiny-frontend-rust/src/lexer/lex_file_fn.rs", 379),
];

/// Files that hold one trait impl longer than the limit: (path, line cap).
const OVERSIZE_TRAIT_IMPLS: [(&str, usize); 1] = [(
    "crates/utiny-frontend-minilang/src/mini_lang_frontend.rs",
    364,
)];

/// (path from the workspace root, lines) of every `.rs` file below `dir`.
fn rust_files(dir: &Path, root: &Path, out: &mut Vec<(String, usize)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, root, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let lines = fs::read_to_string(&path)
                .map(|text| text.lines().count())
                .unwrap_or(0);
            let shown = path.strip_prefix(root).unwrap_or(&path);
            out.push((shown.to_string_lossy().into_owned(), lines));
        }
    }
}

#[test]
fn test_layout_05_frontend_files_stay_within_300_lines() {
    let root = workspace_root();
    let mut sources: Vec<_> = FRONTEND_CRATES
        .iter()
        .map(|(name, _)| root.join("crates").join(name).join("src"))
        .collect();
    sources.push(root.join("crates").join(FACADE_CRATE).join("src"));
    let mut files = Vec::new();
    for dir in &sources {
        rust_files(dir, root, &mut files);
    }
    let registered = OVERSIZE_FUNCTIONS.iter().chain(OVERSIZE_TRAIT_IMPLS.iter());
    let mut violations = Vec::new();
    for (path, lines) in &files {
        match registered.clone().find(|(exempt, _)| exempt == path) {
            None if *lines > LIMIT => violations.push(format!("{path}: {lines} lines")),
            Some((_, cap)) if *lines > *cap => {
                violations.push(format!("{path}: {lines} lines, registered for {cap}"));
            }
            Some(_) if *lines <= LIMIT => {
                violations.push(format!("{path}: {lines} lines, so it fits; drop the entry"));
            }
            _ => {}
        }
    }
    for (exempt, _) in registered.clone() {
        if !files.iter().any(|(path, _)| path == exempt) {
            violations.push(format!("{exempt}: registered, but there is no such file"));
        }
    }
    assert!(
        violations.is_empty(),
        "TEST-LAYOUT-05: frontend files stay within {LIMIT} lines unless registered:\n  {}",
        violations.join("\n  ")
    );
}
