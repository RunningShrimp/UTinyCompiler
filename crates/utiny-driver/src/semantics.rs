use std::collections::{BTreeMap, BTreeSet};

use crate::{Response, Session, Status, analyze_snapshot_any};
use serde_json::{Value, json};
use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::project::ProjectInput;
use utiny_core::source::{Snapshot, digest_bytes};
use utiny_frontends::facts::{AnalysisFacts, Entity, EntityKind, ReferenceTarget};

pub(crate) const QUERY_KINDS: &[&str] = &["symbol", "type", "references", "calls", "dependencies"];

#[derive(Debug, Clone)]
pub struct QueryRequest {
    pub input: ProjectInput,
    pub kind: String,
    pub at: Option<SourceSelector>,
    pub symbol: Option<SymbolSelector>,
}

#[derive(Debug, Clone)]
pub struct SourceSelector {
    pub file: String,
    pub byte: usize,
}

#[derive(Debug, Clone)]
pub struct SymbolSelector {
    pub snapshot_id: String,
    pub symbol_id: String,
}

#[derive(Debug, Clone)]
pub struct ImpactRequest {
    pub baseline: ProjectInput,
    pub current: ProjectInput,
    pub expected_baseline: Option<String>,
}

fn key(source: &SourceSpan) -> (&str, usize, usize) {
    (&source.file, source.start, source.end)
}

fn analyze(
    session: &Session,
    project: &ProjectInput,
    snapshot: &Snapshot,
) -> (AnalysisFacts, Vec<Diagnostic>) {
    let mut facts = AnalysisFacts::default();
    let diagnostics = analyze_snapshot_any(
        project,
        snapshot,
        false,
        Some(&mut facts),
        &mut session.cache_access(project),
    )
    .err()
    .map(|diagnostic| vec![*diagnostic])
    .unwrap_or_default();
    facts
        .entities
        .sort_by(|a, b| key(&a.source).cmp(&key(&b.source)));
    facts
        .references
        .sort_by(|a, b| key(&a.source).cmp(&key(&b.source)));
    (facts, diagnostics)
}

fn function_index(facts: &AnalysisFacts) -> BTreeMap<&str, &Entity> {
    let mut functions = BTreeMap::new();
    for entity in &facts.entities {
        let def_digest = match &entity.kind {
            EntityKind::Function {
                definition_digest, ..
            }
            | EntityKind::FunctionV2 {
                definition_digest, ..
            } => Some(definition_digest),
            _ => None,
        };
        if let Some(definition_digest) = def_digest {
            if definition_digest.is_some() || !functions.contains_key(entity.name.as_str()) {
                functions.insert(entity.name.as_str(), entity);
            }
        }
    }
    functions
}

fn symbol_id(snapshot: &Snapshot, entity: &Entity) -> String {
    let bytes = serde_json::to_vec(&(&snapshot.id, &entity.source))
        .expect("symbol identity is serializable");
    digest_bytes(&bytes)
}

fn entity_type(entity: &Entity) -> Value {
    match &entity.kind {
        EntityKind::Function { params, result, .. } => json!({"params": params, "result": result}),
        EntityKind::Parameter(ty) | EntityKind::Local(ty) => json!(ty),
        EntityKind::FunctionV2 {
            params, results, ..
        } => json!({"params": params, "results": results}),
        EntityKind::ParameterV2(ty) | EntityKind::LocalV2(ty) | EntityKind::ConstantV2(ty) => {
            json!(ty)
        }
    }
}

fn entity_value(snapshot: &Snapshot, entity: &Entity) -> Value {
    let kind = match entity.kind {
        EntityKind::Function { .. } | EntityKind::FunctionV2 { .. } => "function",
        EntityKind::Parameter(_) | EntityKind::ParameterV2(_) => "parameter",
        EntityKind::Local(_) | EntityKind::LocalV2(_) => "local",
        EntityKind::ConstantV2(_) => "constant",
    };
    json!({
        "id": symbol_id(snapshot, entity),
        "name": entity.name,
        "source": entity.source,
        "kind": kind,
        "type": entity_type(entity)
    })
}

fn covers(span: &SourceSpan, selector: &SourceSelector) -> bool {
    span.file == selector.file && (span.start..span.end).contains(&selector.byte)
}

fn coverage(snapshot: &Snapshot, complete: bool) -> Value {
    json!({
        "level": "semantic_facts",
        "complete": complete,
        "files": snapshot.files.iter().map(|file| &file.logical_path).collect::<Vec<_>>(),
        "stages": ["parse", "bind", "type_check"],
        "language_rules": ["functions", "direct_call", "locals", "parameters"]
    })
}

fn unknown(reason: &str, scope: Value) -> Value {
    json!({"reason": reason, "scope": scope})
}

pub(crate) fn query(session: &Session, request: QueryRequest) -> Response {
    let kind = &request.kind;
    if !QUERY_KINDS.contains(&kind.as_str()) || (request.at.is_some() && request.symbol.is_some()) {
        let diagnostic = Diagnostic::project_config(
            "E-QUERY-REQUEST",
            "invalid query kind or conflicting selectors",
            "use symbol, type, references, calls or dependencies with at most one selector",
        );
        return session.response(kind, Status::Error, None, vec![*diagnostic], json!({}));
    }
    let snapshot = match request.input.capture() {
        Ok(snapshot) => snapshot,
        Err(diagnostic) => {
            return session.response(kind, Status::Error, None, vec![*diagnostic], json!({}));
        }
    };
    let (facts, diagnostics) = analyze(session, &request.input, &snapshot);
    let functions = function_index(&facts);
    let entities = facts
        .entities
        .iter()
        .map(|entity| (key(&entity.source), entity))
        .collect::<BTreeMap<_, _>>();
    let resolve = |target: &ReferenceTarget| match target {
        ReferenceTarget::Call { callee, .. } => functions.get(callee.as_str()).copied(),
        ReferenceTarget::Local(source) => entities.get(&key(source)).copied(),
    };
    let mut gaps = Vec::new();
    let selected = if let Some(selector) = &request.symbol {
        let selected = (selector.snapshot_id == snapshot.id)
            .then(|| {
                facts
                    .entities
                    .iter()
                    .find(|entity| symbol_id(&snapshot, entity) == selector.symbol_id)
            })
            .flatten();
        if selected.is_none() {
            gaps.push(unknown(
                "id_mismatch",
                json!({"snapshot_id": selector.snapshot_id, "symbol_id": selector.symbol_id}),
            ));
        }
        selected
    } else if let Some(selector) = &request.at {
        let selected = facts
            .entities
            .iter()
            .find(|entity| covers(&entity.source, selector))
            .or_else(|| {
                facts
                    .references
                    .iter()
                    .find(|reference| covers(&reference.source, selector))
                    .and_then(|reference| resolve(&reference.target))
            });
        if selected.is_none() {
            let reason = match snapshot
                .files
                .iter()
                .find(|file| file.logical_path == selector.file)
            {
                Some(file) if selector.byte < file.bytes.len() => match diagnostics.first() {
                    None => "not_found",
                    Some(diagnostic)
                        if diagnostic
                            .primary
                            .as_deref()
                            .is_some_and(|span| covers(span, selector))
                            && (diagnostic.stage == "bind"
                                || matches!(
                                    diagnostic.code.as_str(),
                                    "E-C0-DECLARATION" | "E-C0-UNDEFINED-FUNCTION"
                                )) =>
                    {
                        "unresolved"
                    }
                    Some(_) => "not_computed",
                },
                _ => "out_of_scope",
            };
            gaps.push(unknown(
                reason,
                json!({"file": selector.file, "byte": selector.byte}),
            ));
        }
        selected
    } else {
        None
    };
    if gaps.is_empty() && !diagnostics.is_empty() {
        gaps.push(unknown("not_computed", json!("project")));
    }
    let project_wide = request.at.is_none() && request.symbol.is_none();
    let items = match kind.as_str() {
        "symbol" | "type" => facts.entities.iter()
            .filter(|entity| project_wide || selected.is_some_and(|item| key(&entity.source) == key(&item.source)))
            .map(|entity| entity_value(&snapshot, entity))
            .collect::<Vec<_>>(),
        _ => facts.references.iter().filter_map(|reference| {
            let target = resolve(&reference.target)?;
            match &reference.target {
                ReferenceTarget::Call { caller, callee } if matches!(kind.as_str(), "calls" | "dependencies") => {
                    let caller = functions.get(caller.as_str())?;
                    if !project_wide && !selected.is_some_and(|entity| {
                        matches!(entity.kind, EntityKind::Function { .. } | EntityKind::FunctionV2 { .. })
                            && (entity.name == *callee || entity.name == caller.name)
                    }) {
                        return None;
                    }
                    if kind == "dependencies" && caller.source.file == target.source.file {
                        return None;
                    }
                    Some(json!({
                        "kind": if kind == "calls" {"direct_call"} else {"source_dependency"},
                        "source": reference.source,
                        "caller": entity_value(&snapshot, caller),
                        "callee": entity_value(&snapshot, target)
                    }))
                }
                _ if kind == "references" && (project_wide || selected.is_some_and(|entity| match &reference.target {
                    ReferenceTarget::Call { callee, .. } => matches!(entity.kind, EntityKind::Function { .. } | EntityKind::FunctionV2 { .. }) && entity.name == *callee,
                    ReferenceTarget::Local(_) => key(&entity.source) == key(&target.source),
                })) => Some(json!({"source": reference.source, "entity": entity_value(&snapshot, target)})),
                _ => None,
            }
        }).collect(),
    };
    let status = if gaps.is_empty() {
        Status::Ok
    } else {
        Status::Partial
    };
    let mut response = session.response(
        kind,
        status,
        Some(snapshot.id.clone()),
        diagnostics,
        json!({"items": items, "unknown": gaps}),
    );
    response.coverage = coverage(&snapshot, status == Status::Ok);
    response
}

pub(crate) fn impact(session: &Session, request: ImpactRequest) -> Response {
    let current = match request.current.capture() {
        Ok(snapshot) => snapshot,
        Err(diagnostic) => {
            return session.response("impact", Status::Error, None, vec![*diagnostic], json!({}));
        }
    };
    let baseline = match request.baseline.capture() {
        Ok(snapshot)
            if request
                .expected_baseline
                .as_ref()
                .is_none_or(|expected| *expected == snapshot.id) =>
        {
            snapshot
        }
        result => {
            let diagnostic = result.err().unwrap_or_else(|| {
                Diagnostic::project_config(
                    "E-IMPACT-BASELINE",
                    "baseline content does not match the expected snapshot",
                    "supply the original baseline input",
                )
            });
            return baseline_unavailable(session, &current, diagnostic);
        }
    };
    let (before, mut diagnostics) = analyze(session, &request.baseline, &baseline);
    let (after, current_diagnostics) = analyze(session, &request.current, &current);
    let complete = diagnostics.is_empty() && current_diagnostics.is_empty();
    let mut gaps = Vec::new();
    if !diagnostics.is_empty() {
        gaps.push(unknown("not_computed", json!({"snapshot_id": baseline.id})));
    }
    if !current_diagnostics.is_empty() {
        gaps.push(unknown("not_computed", json!({"snapshot_id": current.id})));
    }
    let same_context =
        request.baseline.manifest.language_profile == request.current.manifest.language_profile;
    if !same_context {
        gaps.push(unknown("context_mismatch", json!("language_profile")));
    }
    if !baseline
        .files
        .iter()
        .map(|file| &file.logical_path)
        .eq(current.files.iter().map(|file| &file.logical_path))
    {
        gaps.push(unknown("manifest_changed", json!("project")));
    }
    diagnostics.extend(current_diagnostics);
    let before_functions = function_index(&before);
    let after_functions = function_index(&after);
    let before_keyed = before_functions
        .values()
        .map(|entity| (function_key(entity), *entity))
        .collect::<BTreeMap<_, _>>();
    let after_keyed = after_functions
        .values()
        .map(|entity| (function_key(entity), *entity))
        .collect::<BTreeMap<_, _>>();
    let keys = before_keyed
        .keys()
        .chain(after_keyed.keys())
        .collect::<BTreeSet<_>>();
    let mut changed = Vec::new();
    let mut changed_keys = BTreeSet::new();
    for key in keys {
        if !same_context {
            break;
        }
        let previous = before_keyed.get(key);
        let latest = after_keyed.get(key);
        let state = match (previous, latest) {
            (Some(a), Some(b))
                if entity_type(a) != entity_type(b)
                    || definition_digest(a) != definition_digest(b) =>
            {
                "changed"
            }
            (None, Some(_)) if complete => "added",
            (Some(_), None) if complete => "removed",
            _ => continue,
        };
        changed_keys.insert(key);
        changed.push(json!({
            "name": key.1,
            "kind": "function",
            "status": state,
            "before": previous.map(|entity| entity_value(&baseline, entity)),
            "after": latest.map(|entity| entity_value(&current, entity))
        }));
    }
    let mut direct_callers = Vec::new();
    for (snapshot, facts, functions) in [
        (&baseline, &before, &before_functions),
        (&current, &after, &after_functions),
    ] {
        for reference in &facts.references {
            let ReferenceTarget::Call { caller, callee } = &reference.target else {
                continue;
            };
            if functions
                .get(callee.as_str())
                .is_some_and(|entity| changed_keys.contains(&function_key(entity)))
            {
                direct_callers.push(json!({
                    "name": caller,
                    "kind": "function",
                    "callee": callee,
                    "entity": functions.get(caller.as_str()).map(|entity| entity_value(snapshot, entity)),
                    "source": reference.source,
                    "snapshot_id": snapshot.id
                }));
            }
        }
    }
    let status = if gaps.is_empty() {
        Status::Ok
    } else {
        Status::Partial
    };
    let mut response = session.response(
        "impact",
        status,
        Some(current.id.clone()),
        diagnostics,
        json!({
            "baseline_snapshot_id": baseline.id,
            "current_snapshot_id": current.id,
            "changed": changed,
            "direct_callers": direct_callers,
            "unknown": gaps
        }),
    );
    response.coverage = coverage(&current, status == Status::Ok);
    response
}

impl Session {
    pub fn impact_baseline_unavailable(
        &self,
        input: &ProjectInput,
        diagnostic: Box<Diagnostic>,
    ) -> Response {
        match input.capture() {
            Ok(current) => baseline_unavailable(self, &current, diagnostic),
            Err(diagnostic) => {
                self.response("impact", Status::Error, None, vec![*diagnostic], json!({}))
            }
        }
    }
}

fn baseline_unavailable(
    session: &Session,
    current: &Snapshot,
    diagnostic: Box<Diagnostic>,
) -> Response {
    let mut response = session.response(
        "impact",
        Status::Partial,
        Some(current.id.clone()),
        vec![*diagnostic],
        json!({
            "baseline_snapshot_id": null,
            "current_snapshot_id": current.id,
            "changed": [],
            "direct_callers": [],
            "unknown": [unknown("baseline_unavailable", json!("project"))]
        }),
    );
    response.coverage = coverage(current, false);
    response
}

fn definition_digest(entity: &Entity) -> Option<&str> {
    match &entity.kind {
        EntityKind::Function {
            definition_digest, ..
        }
        | EntityKind::FunctionV2 {
            definition_digest, ..
        } => definition_digest.as_deref(),
        _ => None,
    }
}

fn function_key(entity: &Entity) -> (&str, &str) {
    (&entity.source.file, &entity.name)
}
