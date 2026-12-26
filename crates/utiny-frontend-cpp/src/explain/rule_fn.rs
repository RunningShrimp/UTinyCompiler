use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn rule(
    code: &str,
    category: &str,
    stage: &str,
    summary: &str,
    rule_text: &str,
    bad: &str,
    good: &str,
    note: &str,
) -> ExplainRule {
    ExplainRule {
        explain_id: code.to_owned(),
        code: code.to_owned(),
        category: category.to_owned(),
        stage: stage.to_owned(),
        summary: summary.to_owned(),
        rule: rule_text.to_owned(),
        applicable_profiles: vec![utiny_frontend_spi::profiles::LANG_CPP.to_owned()],
        examples: vec![ExplainExample {
            bad: bad.to_owned(),
            good: good.to_owned(),
            note: Some(note.to_owned()),
        }],
    }
}
