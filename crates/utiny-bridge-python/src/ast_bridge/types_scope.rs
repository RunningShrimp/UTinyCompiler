use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use utiny_base::diagnostic::SourceSpan;

use super::node_tag;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PyType {
    Unknown,
    Int,
    Float,
    Bool,
    Str,
    Bytes,
    None,
    List,
    Dict,
    Set,
    Tuple,
    Union(Vec<PyType>),
}

impl PyType {
    pub(super) fn is_compatible_with(&self, expected: &PyType) -> bool {
        if matches!(self, PyType::Unknown) || matches!(expected, PyType::Unknown) {
            return true;
        }
        if let PyType::Union(actuals) = self {
            return actuals.iter().all(|a| a.is_compatible_with(expected));
        }
        if let PyType::Union(opts) = expected {
            return opts.iter().any(|o| self.is_compatible_with(o));
        }
        match (self, expected) {
            (a, b) if a == b => true,
            // PEP 484 numeric tower: bool <: int <: float
            (PyType::Bool, PyType::Int | PyType::Float) => true,
            (PyType::Int, PyType::Float) => true,
            _ => false,
        }
    }

    pub(super) fn display(&self) -> String {
        match self {
            PyType::Unknown => "Any".to_owned(),
            PyType::Int => "int".to_owned(),
            PyType::Float => "float".to_owned(),
            PyType::Bool => "bool".to_owned(),
            PyType::Str => "str".to_owned(),
            PyType::Bytes => "bytes".to_owned(),
            PyType::None => "None".to_owned(),
            PyType::List => "list".to_owned(),
            PyType::Dict => "dict".to_owned(),
            PyType::Set => "set".to_owned(),
            PyType::Tuple => "tuple".to_owned(),
            PyType::Union(vs) => vs
                .iter()
                .map(PyType::display)
                .collect::<Vec<_>>()
                .join(" | "),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct FuncSig {
    pub(super) posonly_count: usize,
    pub(super) pos_names: Vec<String>,
    pub(super) kwonly_names: Vec<String>,
    pub(super) kwonly_required: BTreeSet<String>,
    pub(super) min_pos: usize,
    pub(super) has_vararg: bool,
    pub(super) has_kwarg: bool,
    pub(super) param_types: BTreeMap<String, PyType>,
    pub(super) is_overloaded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScopeKind {
    Module,
    Function,
    Class,
    Comp,
}

#[derive(Debug, Clone)]
pub(super) struct Scope {
    pub(super) kind: ScopeKind,
    pub(super) bound: BTreeSet<String>,
    pub(super) globals: BTreeSet<String>,
    pub(super) nonlocals: BTreeSet<String>,
    pub(super) params: BTreeSet<String>,
    pub(super) assigned_locals: Vec<(String, SourceSpan)>,
    pub(super) used_names: BTreeSet<String>,
    pub(super) funcs: BTreeMap<String, FuncSig>,
    pub(super) overloaded_names: BTreeSet<String>,
}

impl Scope {
    pub(super) fn new(kind: ScopeKind) -> Self {
        Self {
            kind,
            bound: BTreeSet::new(),
            globals: BTreeSet::new(),
            nonlocals: BTreeSet::new(),
            params: BTreeSet::new(),
            assigned_locals: Vec::new(),
            used_names: BTreeSet::new(),
            funcs: BTreeMap::new(),
            overloaded_names: BTreeSet::new(),
        }
    }
}

pub(super) fn add_type_params(tp: Option<&Value>, scope: &mut Scope) {
    if let Some(arr) = tp.and_then(Value::as_array) {
        for p in arr {
            if let Some(nm) = p.get("name").and_then(Value::as_str) {
                scope.bound.insert(nm.to_owned());
            }
        }
    }
}

pub(super) fn is_type_checking_if(stmt: &Value) -> bool {
    if node_tag(stmt) != "If" {
        return false;
    }
    let Some(test) = stmt.get("test") else {
        return false;
    };
    match node_tag(test) {
        "Name" => test.get("id").and_then(Value::as_str) == Some("TYPE_CHECKING"),
        "Attribute" => test.get("attr").and_then(Value::as_str) == Some("TYPE_CHECKING"),
        _ => false,
    }
}

pub(super) fn is_name_eq_main(test: &Value) -> bool {
    if node_tag(test) != "Compare" {
        return false;
    }
    let left_ok = test.get("left").is_some_and(|l| {
        node_tag(l) == "Name" && l.get("id").and_then(Value::as_str) == Some("__name__")
    });
    let ops_ok = test
        .get("ops")
        .and_then(Value::as_array)
        .is_some_and(|ops| ops.len() == 1 && node_tag(&ops[0]) == "Eq");
    let right_ok = test
        .get("comparators")
        .and_then(Value::as_array)
        .is_some_and(|cs| {
            cs.len() == 1
                && node_tag(&cs[0]) == "Constant"
                && cs[0].pointer("/value/_c").and_then(Value::as_str) == Some("str")
                && cs[0].pointer("/value/v").and_then(Value::as_str) == Some("__main__")
        });
    left_ok && ops_ok && right_ok
}

pub(super) fn handler_catches_zero_div(h: &Value) -> bool {
    let Some(ty) = h.get("type").filter(|v| !v.is_null()) else {
        // Bare `except:` catches everything including ZeroDivisionError.
        return true;
    };
    fn matches_zd(node: &Value) -> bool {
        match node_tag(node) {
            "Name" => matches!(
                node.get("id").and_then(Value::as_str),
                Some("ZeroDivisionError" | "ArithmeticError" | "Exception" | "BaseException")
            ),
            "Tuple" => node
                .get("elts")
                .and_then(Value::as_array)
                .is_some_and(|es| es.iter().any(matches_zd)),
            _ => false,
        }
    }
    matches_zd(ty)
}

pub(super) fn stmt_always_terminates(stmt: &Value) -> bool {
    match node_tag(stmt) {
        "Return" | "Raise" | "Break" | "Continue" => true,
        "If" => {
            let body_term = stmt
                .get("body")
                .and_then(Value::as_array)
                .is_some_and(|b| b.iter().any(stmt_always_terminates));
            let cond_val = stmt.get("test").and_then(is_bool_literal);
            if cond_val == Some(true) {
                return body_term;
            }
            let else_term = stmt
                .get("orelse")
                .and_then(Value::as_array)
                .is_some_and(|e| !e.is_empty() && e.iter().any(stmt_always_terminates));
            body_term && else_term
        }
        _ => false,
    }
}

pub(super) fn is_bool_literal(v: &Value) -> Option<bool> {
    if node_tag(v) == "Constant" && v.pointer("/value/_c").and_then(Value::as_str) == Some("bool") {
        return v.pointer("/value/v").and_then(Value::as_bool);
    }
    None
}

pub(super) fn is_const_zero(v: &Value) -> bool {
    if node_tag(v) != "Constant" {
        return false;
    }
    match v.pointer("/value/_c").and_then(Value::as_str) {
        Some("int") => v.pointer("/value/v").and_then(Value::as_str) == Some("0"),
        Some("bool") => v.pointer("/value/v").and_then(Value::as_bool) == Some(false),
        Some("float") => v
            .pointer("/value/v")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<f64>().ok())
            .is_some_and(|f| f == 0.0),
        _ => false,
    }
}

pub(super) fn is_mutable_default(v: &Value) -> bool {
    match node_tag(v) {
        "List" | "Dict" | "Set" => true,
        "Call" => v.get("func").is_some_and(|f| {
            node_tag(f) == "Name"
                && matches!(
                    f.get("id").and_then(Value::as_str),
                    Some("list" | "dict" | "set")
                )
        }),
        _ => false,
    }
}

pub(super) fn is_decorated_with(stmt: &Value, target: &str) -> bool {
    stmt.get("decorator_list")
        .and_then(Value::as_array)
        .is_some_and(|decs| {
            decs.iter().any(|d| match node_tag(d) {
                "Name" => d.get("id").and_then(Value::as_str) == Some(target),
                "Attribute" => d.get("attr").and_then(Value::as_str) == Some(target),
                _ => false,
            })
        })
}

pub(super) fn is_stub_body(body: &[Value]) -> bool {
    let mut non_doc = body.iter().peekable();
    if let Some(first) = non_doc.peek() {
        if node_tag(first) == "Expr"
            && first.get("value").is_some_and(|v| {
                node_tag(v) == "Constant"
                    && v.pointer("/value/_c").and_then(Value::as_str) == Some("str")
            })
        {
            non_doc.next();
        }
    }
    let rest: Vec<&Value> = non_doc.collect();
    if rest.is_empty() {
        return true;
    }
    if rest.len() == 1 {
        let s = rest[0];
        if node_tag(s) == "Pass" {
            return true;
        }
        if node_tag(s) == "Expr"
            && s.get("value").is_some_and(|v| {
                node_tag(v) == "Constant"
                    && v.pointer("/value/_c").and_then(Value::as_str) == Some("ellipsis")
            })
        {
            return true;
        }
        if node_tag(s) == "Raise" {
            return s.get("exc").is_some_and(|e| {
                let id = match node_tag(e) {
                    "Name" => e.get("id").and_then(Value::as_str),
                    "Call" => e
                        .get("func")
                        .and_then(|f| f.get("id"))
                        .and_then(Value::as_str),
                    _ => None,
                };
                id == Some("NotImplementedError")
            });
        }
    }
    false
}

pub(super) fn body_contains_yield(body: &[Value]) -> bool {
    fn walk(v: &Value) -> bool {
        match node_tag(v) {
            "Yield" | "YieldFrom" => return true,
            "FunctionDef" | "AsyncFunctionDef" | "ClassDef" | "Lambda" => return false,
            _ => {}
        }
        if let Some(obj) = v.as_object() {
            for (k, val) in obj {
                if k == "_t" {
                    continue;
                }
                if val.is_object() && walk(val) {
                    return true;
                }
                if let Some(arr) = val.as_array() {
                    if arr.iter().any(walk) {
                        return true;
                    }
                }
            }
        }
        false
    }
    body.iter().any(walk)
}

pub(super) fn extract_dunder_all(stmt: &Value) -> Option<Vec<String>> {
    if node_tag(stmt) != "Assign" {
        return None;
    }
    let is_all = stmt
        .get("targets")
        .and_then(Value::as_array)
        .is_some_and(|ts| {
            ts.iter().any(|t| {
                node_tag(t) == "Name" && t.get("id").and_then(Value::as_str) == Some("__all__")
            })
        });
    if !is_all {
        return None;
    }
    let elts = stmt.get("value")?.get("elts")?.as_array()?;
    Some(
        elts.iter()
            .filter_map(|e| {
                if node_tag(e) == "Constant"
                    && e.pointer("/value/_c").and_then(Value::as_str) == Some("str")
                {
                    e.pointer("/value/v")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                } else {
                    None
                }
            })
            .collect(),
    )
}

pub(super) fn parse_type_annotation(ann: &Value) -> PyType {
    match node_tag(ann) {
        "Name" => match ann.get("id").and_then(Value::as_str) {
            Some("int") => PyType::Int,
            Some("float") => PyType::Float,
            Some("bool") => PyType::Bool,
            Some("str") => PyType::Str,
            Some("bytes") => PyType::Bytes,
            Some("list") => PyType::List,
            Some("dict") => PyType::Dict,
            Some("set") => PyType::Set,
            Some("tuple") => PyType::Tuple,
            _ => PyType::Unknown,
        },
        "Constant" => match ann.pointer("/value/_c").and_then(Value::as_str) {
            Some("none") => PyType::None,
            _ => PyType::Unknown,
        },
        "BinOp" if ann.get("op").map(node_tag) == Some("BitOr") => {
            let l = ann
                .get("left")
                .map(parse_type_annotation)
                .unwrap_or(PyType::Unknown);
            let r = ann
                .get("right")
                .map(parse_type_annotation)
                .unwrap_or(PyType::Unknown);
            if matches!(l, PyType::Unknown) || matches!(r, PyType::Unknown) {
                PyType::Unknown
            } else {
                let mut opts = Vec::new();
                for side in [l, r] {
                    if let PyType::Union(vs) = side {
                        opts.extend(vs);
                    } else {
                        opts.push(side);
                    }
                }
                PyType::Union(opts)
            }
        }
        "Subscript" => {
            let base = ann
                .get("value")
                .and_then(|v| v.get("id"))
                .and_then(Value::as_str);
            match base {
                Some("list" | "List") => PyType::List,
                Some("dict" | "Dict") => PyType::Dict,
                Some("set" | "Set") => PyType::Set,
                Some("tuple" | "Tuple") => PyType::Tuple,
                Some("Optional") => {
                    let inner = ann
                        .get("slice")
                        .map(parse_type_annotation)
                        .unwrap_or(PyType::Unknown);
                    if matches!(inner, PyType::Unknown) {
                        PyType::Unknown
                    } else {
                        PyType::Union(vec![inner, PyType::None])
                    }
                }
                Some("Union") => {
                    let elts = ann
                        .get("slice")
                        .and_then(|s| s.get("elts"))
                        .and_then(Value::as_array);
                    if let Some(es) = elts {
                        let parsed: Vec<PyType> = es.iter().map(parse_type_annotation).collect();
                        if parsed.iter().any(|t| matches!(t, PyType::Unknown)) {
                            PyType::Unknown
                        } else {
                            PyType::Union(parsed)
                        }
                    } else {
                        PyType::Unknown
                    }
                }
                _ => PyType::Unknown,
            }
        }
        _ => PyType::Unknown,
    }
}

pub(super) fn infer_expr_type(expr: &Value) -> PyType {
    match node_tag(expr) {
        "Constant" => match expr.pointer("/value/_c").and_then(Value::as_str) {
            Some("int" | "bigint") => PyType::Int,
            Some("float") => PyType::Float,
            Some("bool") => PyType::Bool,
            Some("str") => PyType::Str,
            Some("bytes") => PyType::Bytes,
            Some("none") => PyType::None,
            _ => PyType::Unknown,
        },
        "List" | "ListComp" => PyType::List,
        "Dict" | "DictComp" => PyType::Dict,
        "Set" | "SetComp" => PyType::Set,
        "Tuple" => PyType::Tuple,
        "JoinedStr" => PyType::Str,
        "Compare" => PyType::Bool,
        "UnaryOp" => match expr.get("op").map(node_tag) {
            Some("Not") => PyType::Bool,
            Some("USub" | "UAdd" | "Invert") => expr
                .get("operand")
                .map(infer_expr_type)
                .unwrap_or(PyType::Unknown),
            _ => PyType::Unknown,
        },
        _ => PyType::Unknown,
    }
}
