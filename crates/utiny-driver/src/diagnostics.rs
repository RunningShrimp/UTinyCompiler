use serde_json::{Value, json};

use crate::{Response, Session, Status};
use utiny_core::diagnostic::Diagnostic;
use utiny_core::source::{Snapshot, digest_bytes};

pub(crate) fn bind_to_snapshot(diagnostic: &mut Diagnostic, snapshot: &Snapshot) {
    if diagnostic.constraint_id.as_deref() != Some("syntax.return_semicolon") {
        return;
    }
    let Some(span) = &diagnostic.primary else {
        return;
    };
    let Some(original) = snapshot
        .files
        .iter()
        .find(|file| file.logical_path == span.file)
        .and_then(|file| file.bytes.get(span.start..span.end))
    else {
        return;
    };
    if original != b"}" {
        return;
    }
    diagnostic.suggestions.push(json!({
        "applicability": "machine_applicable",
        "snapshot_id": snapshot.id,
        "edits": [{
            "file": span.file,
            "start": span.start,
            "end": span.start,
            "original_digest": digest_bytes(&original[..0]),
            "replacement": ";",
        }],
        "preconditions": ["snapshot_matches", "original_digest_matches"],
    }));
}

#[derive(Debug, Clone)]
pub struct DiagnosticExplainQuery {
    pub id: String,
    pub language_profile: Option<String>,
}

pub(crate) fn explain(session: &Session, query: DiagnosticExplainQuery) -> Response {
    let Some(rule) = rule_for(&query.id, query.language_profile.as_deref()) else {
        let diagnostic = Diagnostic::project_config(
            "E-DIAGNOSTIC-UNKNOWN",
            format!("unknown diagnostic explanation id: {}", query.id),
            "request a known diagnostic explanation ID",
        );
        return session.response(
            "diagnostic.explain",
            Status::Failed,
            None,
            vec![*diagnostic],
            json!({
                "available_operations": ["diagnostic.explain"],
                "explain_id": query.id,
                "rule": Value::Null,
            }),
        );
    };
    session.response(
        "diagnostic.explain",
        Status::Ok,
        None,
        Vec::new(),
        serde_json::to_value(rule).expect("diagnostic rule is serializable"),
    )
}

#[derive(Debug, serde::Serialize)]
struct Rule {
    explain_id: String,
    rule: String,
    applicable_profiles: Vec<String>,
    next_actions: Vec<Value>,
    examples: Vec<Value>,
}

fn rule_for(id: &str, profile: Option<&str>) -> Option<Rule> {
    let rule = match id {
        "syntax.return_semicolon" => Rule {
            explain_id: id.to_owned(),
            rule: "C0 requires a semicolon at the end of a return statement".to_owned(),
            applicable_profiles: vec!["c0-safe/0.1".to_owned()],
            next_actions: vec![json!({"kind": "inspect", "target": "suggestion"})],
            examples: vec![json!({
                "bad": "int answer(void) { return 6 }",
                "good": "int answer(void) { return 6; }",
            })],
        },
        "type.argument" => Rule {
            explain_id: id.to_owned(),
            rule: "argument types must match the parameter type".to_owned(),
            applicable_profiles: vec!["go0/0.1".to_owned(), "c0-safe/0.1".to_owned()],
            next_actions: vec![json!({"kind": "inspect", "target": "parameter"})],
            examples: vec![json!({
                "bad": "take(true)",
                "good": "take(1)",
            })],
        },
        "E-GO0-CALL-TYPE" => Rule {
            explain_id: id.to_owned(),
            rule: "argument types must match the parameter type".to_owned(),
            applicable_profiles: vec!["go0/0.1".to_owned()],
            next_actions: vec![json!({"kind": "inspect", "target": "parameter"})],
            examples: Vec::new(),
        },
        "E-C0-CALL-TYPE" => Rule {
            explain_id: id.to_owned(),
            rule: "argument count and types must match the function declaration".to_owned(),
            applicable_profiles: vec!["c0-safe/0.1".to_owned()],
            next_actions: vec![json!({"kind": "inspect", "target": "declaration"})],
            examples: Vec::new(),
        },
        "E-C0-DECLARATION" => Rule {
            explain_id: id.to_owned(),
            rule: "a function call must use a declaration visible in the current translation unit"
                .to_owned(),
            applicable_profiles: vec!["c0-safe/0.1".to_owned()],
            next_actions: vec![json!({"kind": "inspect", "target": "declaration"})],
            examples: vec![json!({
                "bad": "int main(void) { return answer(); }",
                "good": "int answer(void); int main(void) { return answer(); }",
            })],
        },
        "type.assign.exact" | "E-TYPE-ASSIGN" => Rule {
            explain_id: id.to_owned(),
            rule: "go1/0.2 requires exact type equality on assignment and performs no implicit numeric conversion".to_owned(),
            applicable_profiles: vec!["go1/0.2".to_owned()],
            next_actions: vec![
                json!({"kind": "capabilities", "target": "type.conversion.go_explicit"}),
                json!({"kind": "check", "target": "new_snapshot"}),
            ],
            examples: vec![json!({
                "bad": "var a int32 = 1; var b float32 = a",
                "good": "var a int32 = 1; var b float32 = float32(a)",
            })],
        },
        "type.argument.exact" | "E-TYPE-ARGUMENT" => Rule {
            explain_id: id.to_owned(),
            rule: "argument types must exactly match parameter types in go1/0.2".to_owned(),
            applicable_profiles: vec!["go1/0.2".to_owned(), "c11/0.2".to_owned()],
            next_actions: vec![json!({"kind": "inspect", "target": "parameter"})],
            examples: Vec::new(),
        },
        "type.conversion.go_explicit" => Rule {
            explain_id: id.to_owned(),
            rule: "explicit Go conversions T(x) are supported between numeric types and complex widths; bool cannot convert to numeric".to_owned(),
            applicable_profiles: vec!["go1/0.2".to_owned()],
            next_actions: vec![json!({"kind": "check", "target": "new_snapshot"})],
            examples: Vec::new(),
        },
        _ => return None,
    };
    if profile.is_some_and(|requested| {
        !rule
            .applicable_profiles
            .iter()
            .any(|item| item == requested)
    }) {
        return None;
    }
    Some(rule)
}
