use super::*;

// 11. Worked examples for common rules
pub(super) fn add_worked_examples(reg: &mut ExplainRegistry) {
    reg.register(ExplainRule {
        explain_id: "syntax.return_semicolon".to_owned(),
        code: "E-C11-SYNTAX".to_owned(),
        category: "user_source".to_owned(),
        stage: "parse".to_owned(),
        summary: "missing semicolon at the end of a C return statement".to_owned(),
        rule: "C requires a semicolon at the end of a return statement".to_owned(),
        applicable_profiles: vec![
            "c11/0.2".to_owned(),
            "c11/0.3".to_owned(),
            "c23/0.4".to_owned(),
            "c11-native/0.5".to_owned(),
        ],
        examples: vec![ExplainExample {
            bad: "int answer(void) { return 6 }".to_owned(),
            good: "int answer(void) { return 6; }".to_owned(),
            note: None,
        }],
    });

    reg.register(ExplainRule {
        explain_id: "E-TYPE-ASSIGN".to_owned(),
        code: "E-TYPE-ASSIGN".to_owned(),
        category: "user_source".to_owned(),
        stage: "type_check".to_owned(),
        summary: "incompatible types in assignment or variable initialization".to_owned(),
        rule: "go1 requires exact type equality on assignment and performs no implicit numeric conversion".to_owned(),
        applicable_profiles: vec![
            "go1/0.2".to_owned(),
            "go1/0.3".to_owned(),
            "c11/0.2".to_owned(),
            "c11/0.3".to_owned(),
        ],
        examples: vec![ExplainExample {
            bad: "var a int32 = 1; var b float32 = a".to_owned(),
            good: "var a int32 = 1; var b float32 = float32(a)".to_owned(),
            note: Some("use an explicit conversion T(x) between Go numeric types".to_owned()),
        }],
    });

    reg.register(ExplainRule {
        explain_id: "type.conversion.go_explicit".to_owned(),
        code: "E-TYPE-CONVERSION".to_owned(),
        category: "user_source".to_owned(),
        stage: "type_check".to_owned(),
        summary: "explicit Go numeric and complex conversion rules".to_owned(),
        rule: "explicit Go conversions T(x) are supported between numeric types and complex widths; bool cannot convert to numeric".to_owned(),
        applicable_profiles: vec!["go1/0.2".to_owned(), "go1/0.3".to_owned()],
        examples: vec![ExplainExample {
            bad: "var x float32 = a".to_owned(),
            good: "var x float32 = float32(a)".to_owned(),
            note: None,
        }],
    });
}
