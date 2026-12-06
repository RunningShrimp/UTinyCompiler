use super::support::*;
use super::*;

// 6. Preprocessor (0.3)
pub(super) fn add_preprocessor_rules(reg: &mut ExplainRegistry) {
    // Preprocessor (0.3)

    register_general(
        reg,
        &[
            (
                "E-PP-BUDGET",
                "compiler_limitation",
                "preprocess",
                "C11 preprocessor token or expansion budget exceeded",
                "macro expansion and preprocessing output must remain within the deterministic preprocessor budget",
                C11_V3_PROFILES,
                "inspect",
                "macro",
            ),
            (
                "E-PP-DEPTH",
                "compiler_limitation",
                "preprocess",
                "C11 preprocessor include or macro depth exceeded",
                "`#include` nesting and recursive macro expansion must stay within the maximum depth limit",
                C11_V3_PROFILES,
                "inspect",
                "macro",
            ),
            (
                "E-PP-DIRECTIVE",
                "user_source",
                "preprocess",
                "malformed or unsupported C11 preprocessor directive",
                "preprocessor directives must be syntactically balanced and valid",
                C11_V3_PROFILES,
                "inspect",
                "directive",
            ),
            (
                "E-PP-EXPR",
                "user_source",
                "preprocess",
                "invalid `#if` / `#elif` constant integer expression",
                "conditional compilation directives require valid constant integer expressions",
                C11_V3_PROFILES,
                "inspect",
                "directive",
            ),
            (
                "E-PP-INCLUDE-NOT-FOUND",
                "user_source",
                "preprocess",
                "included C11 header file not found",
                "`#include` targets must exist in configured include_dirs, workspace headers, or virtual C11 stdlib headers",
                C11_V3_PROFILES,
                "project.inspect",
                "include_dirs",
            ),
        ],
    );
}
