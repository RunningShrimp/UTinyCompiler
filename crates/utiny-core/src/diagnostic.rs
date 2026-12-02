use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceSpan {
    pub file: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelatedSpan {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Diagnostic {
    pub code: String,
    pub category: String,
    pub severity: String,
    pub stage: String,
    pub message: String,
    pub primary: Option<Box<SourceSpan>>,
    pub related: Box<Vec<RelatedSpan>>,
    pub expected: Option<Box<Value>>,
    pub actual: Option<Box<Value>>,
    pub constraint_id: Option<String>,
    pub help: Box<Vec<String>>,
    pub note: Box<Vec<String>>,
    pub suggestions: Box<Vec<Value>>,
    pub alternatives: Box<Vec<Value>>,
    pub explain_id: Option<String>,
    pub next_actions: Box<Vec<Value>>,
}

pub type DiagnosticResult<T> = Result<T, Box<Diagnostic>>;

impl Diagnostic {
    pub fn runtime_fault(
        code: &str,
        message: impl Into<String>,
        help: impl Into<String>,
        primary: Option<&SourceSpan>,
    ) -> Box<Self> {
        let mut diagnostic = Self::new(code, "runtime_fault", "runtime", message, help);
        diagnostic.primary = primary.map(|span| Box::new(span.clone()));
        Box::new(diagnostic)
    }

    pub fn project_config(
        code: &str,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Box<Self> {
        Box::new(Self::new(
            code,
            "project_config",
            "project_input",
            message,
            help,
        ))
    }

    pub fn target_limitation(
        code: &str,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Box<Self> {
        Box::new(Self::new(
            code,
            "target_limitation",
            "project_input",
            message,
            help,
        ))
    }

    fn new(
        code: &str,
        category: &str,
        stage: &str,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Self {
        Self {
            code: code.to_owned(),
            category: category.to_owned(),
            severity: "error".to_owned(),
            stage: stage.to_owned(),
            message: message.into(),
            primary: None,
            related: Box::new(Vec::new()),
            expected: None,
            actual: None,
            constraint_id: None,
            help: Box::new(vec![help.into()]),
            note: Box::new(Vec::new()),
            suggestions: Box::new(Vec::new()),
            alternatives: Box::new(Vec::new()),
            explain_id: None,
            next_actions: Box::new(Vec::new()),
        }
    }
}
