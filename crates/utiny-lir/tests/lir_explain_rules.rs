//! ADR audit fixes F+G: the `E-LIR-*` explain rules must describe the current
//! HIR→LIR lowering coverage (F) and must carry the midend stage/category, not
//! the project-input stage (G).

use utiny_lir::explain_rules;

/// The stale coverage claim the audit flagged: string/slice/map/interface/
/// channel/closure/dynamic/tagged-enum values all lower today, so no rule may
/// still say they "land with the Go and polyglot lowering".
const STALE_COVERAGE_PHRASE: &str = "land with the Go and polyglot lowering";

fn rule(code: &str) -> utiny_core::ExplainRule {
    explain_rules()
        .into_iter()
        .find(|r| r.code == code)
        .unwrap_or_else(|| panic!("{code} explain rule must exist"))
}

/// G: every `E-LIR-*` rule names the midend lowering stage and the
/// `ir_invalid` category -- these are IR-structure violations, not project
/// input errors.
#[test]
fn test_g_lir_explain_rules_use_midend_stage_and_category() {
    let rules = explain_rules();
    assert!(!rules.is_empty(), "utiny-lir must ship explain rules");
    for rule in &rules {
        assert!(
            rule.code.starts_with("E-LIR-"),
            "utiny-lir only ships E-LIR rules, found {}",
            rule.code
        );
        assert_eq!(
            rule.stage, "lower",
            "rule {} must carry the midend lowering stage",
            rule.code
        );
        assert_eq!(
            rule.category, "ir_invalid",
            "rule {} must carry the ir_invalid category",
            rule.code
        );
    }
}

/// F: the unsupported-type rule must stop claiming that string/slice/map/
/// interface/channel/dynamic/tagged-enum land later -- lower/types.rs lowers
/// them today. The real remaining type gaps are enum, Rc and RefCell.
#[test]
fn test_f_unsupported_type_rule_reports_real_gaps() {
    let rule = rule("E-LIR-UNSUPPORTED-TYPE");
    assert!(
        !rule.rule.contains(STALE_COVERAGE_PHRASE),
        "stale coverage claim: {}",
        rule.rule
    );
    for covered in ["string", "slice", "map", "interface", "channel"] {
        assert!(
            rule.rule.contains(covered),
            "rule must acknowledge {covered} is lowerable today: {}",
            rule.rule
        );
    }
    for gap in ["enum", "Rc", "RefCell"] {
        assert!(
            rule.rule.contains(gap),
            "rule must name the real gap {gap}: {}",
            rule.rule
        );
    }
}

/// F: the unsupported-inst rule must stop claiming that slices/strings/maps/
/// closures/interfaces/channels/goroutines/defer land later -- lower/inst.rs
/// dispatches every one of those instructions today.
#[test]
fn test_f_unsupported_inst_rule_reports_real_gaps() {
    let rule = rule("E-LIR-UNSUPPORTED-INST");
    assert!(
        !rule.rule.contains(STALE_COVERAGE_PHRASE),
        "stale coverage claim: {}",
        rule.rule
    );
    for covered in ["slice", "map", "closure", "interface", "channel", "defer"] {
        assert!(
            rule.rule.contains(covered),
            "rule must acknowledge {covered} instructions are lowerable today: {}",
            rule.rule
        );
    }
    assert!(
        rule.rule.contains("Rc") && rule.rule.contains("RefCell"),
        "rule must name the real instruction gaps (Rc/RefCell family): {}",
        rule.rule
    );
}
