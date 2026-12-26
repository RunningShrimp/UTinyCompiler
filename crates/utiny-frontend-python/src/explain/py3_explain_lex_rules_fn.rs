use super::*;

pub(super) fn py3_explain_lex_rules() -> Vec<ExplainRule> {
    let profile = vec![utiny_frontend_spi::profiles::LANG_PYTHON.to_owned()];
    vec![
        ExplainRule {
            explain_id: "E-PY-LEX".to_owned(),
            code: "E-PY-LEX".to_owned(),
            category: "user_source".to_owned(),
            stage: "lex".to_owned(),
            summary: "Python lexical error (invalid literal, escape sequence, or character)".to_owned(),
            rule: "Python string, bytes, f-string, and numeric literals must be properly terminated and use valid escape sequences and digit separators.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "msg = \"unterminated string\n".to_owned(),
                good: "msg = \"properly terminated string\"\n".to_owned(),
                note: Some("Close every string or triple-quoted literal and check numeric prefixes (0x, 0b, 0o).".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-INDENT".to_owned(),
            code: "E-PY-INDENT".to_owned(),
            category: "user_source".to_owned(),
            stage: "lex".to_owned(),
            summary: "Inconsistent or unexpected Python indentation".to_owned(),
            rule: "Blocks must indent consistently using either spaces or tabs (never mixed in the same file), and every dedent must align with an enclosing block level.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "def f():\n    x = 1\n  return x".to_owned(),
                good: "def f():\n    x = 1\n    return x".to_owned(),
                note: Some("Use consistent 4-space indentation across every block in the module.".to_owned()),
            }],
        },
    ]
}
