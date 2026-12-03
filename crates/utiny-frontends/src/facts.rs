use std::ops::Range;

use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::SourceSpan;
use utiny_ir::ValueType;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct AnalysisFacts {
    pub entities: Vec<Entity>,
    pub references: Vec<Reference>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entity {
    pub name: String,
    pub source: SourceSpan,
    pub kind: EntityKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EntityKind {
    Function {
        params: Vec<ValueType>,
        result: ValueType,
        definition_digest: Option<String>,
    },
    Parameter(ValueType),
    Local(ValueType),
    FunctionV2 {
        params: Vec<String>,
        results: Vec<String>,
        definition_digest: Option<String>,
    },
    ParameterV2(String),
    LocalV2(String),
    ConstantV2(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reference {
    pub source: SourceSpan,
    pub target: ReferenceTarget,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ReferenceTarget {
    Call { caller: String, callee: String },
    Local(SourceSpan),
}

impl AnalysisFacts {
    pub(crate) fn declare(
        &mut self,
        name: &str,
        file: &str,
        range: &Range<usize>,
        kind: EntityKind,
    ) {
        self.entities.push(Entity {
            name: name.to_owned(),
            source: span(file, range),
            kind,
        });
    }

    pub(crate) fn call(&mut self, file: &str, range: &Range<usize>, caller: &str, callee: &str) {
        self.references.push(Reference {
            source: span(file, range),
            target: ReferenceTarget::Call {
                caller: caller.to_owned(),
                callee: callee.to_owned(),
            },
        });
    }

    pub(crate) fn local(&mut self, file: &str, range: &Range<usize>, declaration: &Range<usize>) {
        self.references.push(Reference {
            source: span(file, range),
            target: ReferenceTarget::Local(span(file, declaration)),
        });
    }
}

fn span(file: &str, range: &Range<usize>) -> SourceSpan {
    SourceSpan {
        file: file.to_owned(),
        start: range.start,
        end: range.end,
    }
}
