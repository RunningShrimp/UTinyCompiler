//! Offline host CPython 3.12+ AST bridge (`python3 -B -c ...`), pure-Rust
//! static scope/type/import/warning analyzer, and allowlisted
//! `python3-config --ldflags --embed` flag parser. Zero user-code execution.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::process::Stdio;
use utiny_bridge_kit::sanitized_command;

use serde_json::Value;
use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::diagnostics::{ast_node_span, suggest_name, syntax_error_span};
use crate::{ScannedImport, normalize_slash, resolve_workspace_import};

const AST_DUMPER_SCRIPT: &str = r#"
import ast, builtins, importlib.util, json, sys

payload = json.load(sys.stdin)
files = payload.get("files", [])
ws_extra = payload.get("ws_extra", [])
builtin_mods = set(sys.builtin_module_names)
ext_roots = set()

def conv_const(v):
    if isinstance(v, bool):
        return {"_c": "bool", "v": v}
    if v is None:
        return {"_c": "none"}
    if v is Ellipsis:
        return {"_c": "ellipsis"}
    if isinstance(v, int):
        try:
            return {"_c": "int", "v": str(v)}
        except ValueError:
            return {"_c": "bigint", "bits": v.bit_length()}
    if isinstance(v, float):
        return {"_c": "float", "v": repr(v)}
    if isinstance(v, str):
        return {"_c": "str", "v": v}
    if isinstance(v, (bytes, bytearray)):
        return {"_c": "bytes", "len": len(v)}
    return {"_c": "other", "v": repr(v)}

def conv(node):
    if isinstance(node, ast.AST):
        d = {"_t": type(node).__name__}
        for attr in ("lineno", "col_offset", "end_lineno", "end_col_offset"):
            val = getattr(node, attr, None)
            if val is not None:
                d[attr] = val
        if isinstance(node, ast.Constant):
            d["value"] = conv_const(node.value)
            return d
        if isinstance(node, ast.Import):
            for a in node.names:
                root = a.name.split(".", 1)[0]
                if root and root != "__future__":
                    ext_roots.add(root)
        elif isinstance(node, ast.ImportFrom):
            if node.level == 0 and node.module:
                root = node.module.split(".", 1)[0]
                if root and root != "__future__":
                    ext_roots.add(root)
        for field in node._fields:
            if field == "ctx":
                continue
            d[field] = conv(getattr(node, field))
        return d
    if isinstance(node, list):
        return [conv(x) for x in node]
    if isinstance(node, (str, int, float, bool)) or node is None:
        return node
    return str(node)

def collect_top_imports(tree):
    out = []
    for stmt in tree.body:
        if isinstance(stmt, ast.Import):
            for a in stmt.names:
                out.append({"level": 0, "module": a.name, "names": [], "lineno": stmt.lineno, "col_offset": stmt.col_offset})
        elif isinstance(stmt, ast.ImportFrom):
            out.append({
                "level": stmt.level,
                "module": stmt.module,
                "names": [a.name for a in stmt.names],
                "lineno": stmt.lineno,
                "col_offset": stmt.col_offset,
            })
    return out

out_files = {}
for item in files:
    path = item["path"]
    src = item["source"]
    try:
        tree = ast.parse(src, filename=path, type_comments=False)
        out_files[path] = {"ast": conv(tree), "error": None}
    except TabError as e:
        out_files[path] = {"ast": None, "error": {
            "kind": "tab", "msg": e.msg or "inconsistent use of tabs and spaces",
            "lineno": e.lineno, "offset": e.offset,
            "end_lineno": getattr(e, "end_lineno", None), "end_offset": getattr(e, "end_offset", None),
        }}
    except IndentationError as e:
        out_files[path] = {"ast": None, "error": {
            "kind": "indent", "msg": e.msg or "indentation error",
            "lineno": e.lineno, "offset": e.offset,
            "end_lineno": getattr(e, "end_lineno", None), "end_offset": getattr(e, "end_offset", None),
        }}
    except SyntaxError as e:
        out_files[path] = {"ast": None, "error": {
            "kind": "syntax", "msg": e.msg or "invalid syntax",
            "lineno": e.lineno, "offset": e.offset,
            "end_lineno": getattr(e, "end_lineno", None), "end_offset": getattr(e, "end_offset", None),
        }}
    except ValueError as e:
        out_files[path] = {"ast": None, "error": {
            "kind": "lex", "msg": str(e),
            "lineno": 1, "offset": 1, "end_lineno": 1, "end_offset": 1,
        }}

extra_imports = {}
for item in ws_extra:
    path = item["path"]
    src = item["source"]
    try:
        tree = ast.parse(src, filename=path, type_comments=False)
        extra_imports[path] = collect_top_imports(tree)
    except Exception:
        extra_imports[path] = []

specs = {}
for root in sorted(ext_roots):
    if root in builtin_mods:
        specs[root] = True
        continue
    try:
        specs[root] = importlib.util.find_spec(root) is not None
    except (ImportError, ModuleNotFoundError, ValueError, OSError):
        specs[root] = False

builtin_names = sorted(set(dir(builtins)) | {
    "__name__", "__file__", "__doc__", "__package__", "__spec__", "__loader__", "__builtins__", "__annotations__"
})

json.dump({
    "python_version": list(sys.version_info[:3]),
    "builtins": builtin_names,
    "files": out_files,
    "extra_imports": extra_imports,
    "specs": specs,
}, sys.stdout)
"#;

/// Parsed AST bundle returned by the host `python3` process.
#[derive(Debug, Clone)]
pub struct ParsedPyModule {
    pub python_version: (u32, u32, u32),
    pub file_asts: BTreeMap<String, Value>,
    pub builtins: BTreeSet<String>,
}

/// Invokes `python3 -B -c <AST_DUMPER_SCRIPT>` (without `-I` so installed
/// `site-packages` remain discoverable) and runs static checks.
pub fn parse_and_analyze_module(
    py_files: &[(String, String)],
    all_ws_py: &[(String, String)],
    bag: &mut DiagnosticBag,
) -> Option<ParsedPyModule> {
    if py_files.is_empty() {
        return Some(ParsedPyModule {
            python_version: (3, 12, 0),
            file_asts: BTreeMap::new(),
            builtins: BTreeSet::new(),
        });
    }

    let mod_paths: BTreeSet<&str> = py_files.iter().map(|(p, _)| p.as_str()).collect();
    let files_json: Vec<Value> = py_files
        .iter()
        .map(|(p, s)| serde_json::json!({ "path": p, "source": s }))
        .collect();
    let ws_extra_json: Vec<Value> = all_ws_py
        .iter()
        .filter(|(p, _)| !mod_paths.contains(p.as_str()))
        .map(|(p, s)| serde_json::json!({ "path": p, "source": s }))
        .collect();
    let payload = serde_json::json!({ "files": files_json, "ws_extra": ws_extra_json });
    let payload_bytes = serde_json::to_vec(&payload).expect("serialize AST payload");

    let mut child = match sanitized_command("python3")
        .args(["-B", "-c", AST_DUMPER_SCRIPT])
        .stdin(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            bag.push_boxed(Diagnostic::project_config(
                "E-PY-TOOLCHAIN",
                format!("failed to invoke host `python3`: {e}"),
                "install Python 3.12+ and ensure `python3` is available on PATH",
            ));
            return None;
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&payload_bytes);
    }
    let output = match child.wait_with_output() {
        Ok(o) => o,
        Err(e) => {
            bag.push_boxed(Diagnostic::project_config(
                "E-PY-TOOLCHAIN",
                format!("failed waiting for host `python3`: {e}"),
                "verify host `python3` executes cleanly",
            ));
            return None;
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bag.push_boxed(Diagnostic::project_config(
            "E-PY-TOOLCHAIN",
            format!("host `python3` AST bridge failed: {}", stderr.trim()),
            "ensure host `python3` is version 3.12+ and functioning",
        ));
        return None;
    }

    let root: Value = match serde_json::from_slice(&output.stdout) {
        Ok(v) => v,
        Err(e) => {
            bag.push_boxed(Diagnostic::project_config(
                "E-PY-TOOLCHAIN",
                format!("malformed JSON from host `python3` AST bridge: {e}"),
                "verify host `python3` version and environment",
            ));
            return None;
        }
    };

    let py_ver = root
        .get("python_version")
        .and_then(Value::as_array)
        .map(|a| {
            (
                a.first().and_then(Value::as_u64).unwrap_or(3) as u32,
                a.get(1).and_then(Value::as_u64).unwrap_or(12) as u32,
                a.get(2).and_then(Value::as_u64).unwrap_or(0) as u32,
            )
        })
        .unwrap_or((3, 12, 0));

    let builtins: BTreeSet<String> = root
        .get("builtins")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let specs: BTreeMap<String, bool> = root
        .get("specs")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_bool().unwrap_or(false)))
                .collect()
        })
        .unwrap_or_default();

    let files_map = root.get("files").and_then(Value::as_object);
    let mut file_asts = BTreeMap::new();
    let mut src_by_path: BTreeMap<String, &str> = BTreeMap::new();
    for (p, s) in py_files {
        src_by_path.insert(p.clone(), s.as_str());
        let Some(entry) = files_map.and_then(|m| m.get(p)) else {
            continue;
        };
        if let Some(err) = entry.get("error").filter(|v| !v.is_null()) {
            let kind = err.get("kind").and_then(Value::as_str).unwrap_or("syntax");
            let msg = err
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("invalid syntax");
            let code = classify_syntax_error(kind, msg);
            let span = syntax_error_span(
                p,
                s,
                err.get("lineno").and_then(Value::as_u64),
                err.get("offset").and_then(Value::as_u64),
                err.get("end_lineno").and_then(Value::as_u64),
                err.get("end_offset").and_then(Value::as_u64),
            );
            let stage = if code == "E-PY-SYNTAX" {
                "parse"
            } else {
                "lex"
            };
            bag.push_boxed(Diagnostic::user_source_with_span(
                code,
                stage,
                format!("Python syntax error: {msg}"),
                span,
                format!("run `utiny --explain {code}` for details"),
            ));
            continue;
        }
        if let Some(ast_val) = entry.get("ast").filter(|v| !v.is_null()) {
            file_asts.insert(p.clone(), ast_val.clone());
        }
    }

    let known_ws_files: BTreeSet<String> =
        all_ws_py.iter().map(|(p, _)| normalize_slash(p)).collect();

    // Build top-level workspace import graph for cycle detection.
    let mut import_edges: BTreeMap<String, Vec<(String, SourceSpan)>> = BTreeMap::new();
    for (p, tree) in &file_asts {
        let src = src_by_path.get(p).copied().unwrap_or("");
        let mut edges = Vec::new();
        if let Some(body) = tree.get("body").and_then(Value::as_array) {
            for stmt in body {
                if is_type_checking_if(stmt) {
                    continue;
                }
                match node_tag(stmt) {
                    "Import" => {
                        if let Some(names) = stmt.get("names").and_then(Value::as_array) {
                            for alias in names {
                                if let Some(nm) = alias.get("name").and_then(Value::as_str) {
                                    let imp = ScannedImport {
                                        level: 0,
                                        module: Some(nm.to_owned()),
                                        names: Vec::new(),
                                    };
                                    if let Some(target) =
                                        resolve_workspace_import(p, &imp, &known_ws_files)
                                    {
                                        if target != *p {
                                            edges.push((target, ast_node_span(p, src, stmt)));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    "ImportFrom" => {
                        let level = stmt.get("level").and_then(Value::as_u64).unwrap_or(0) as usize;
                        let module = stmt
                            .get("module")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        let names = stmt
                            .get("names")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|a| a.get("name").and_then(Value::as_str))
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let imp = ScannedImport {
                            level,
                            module,
                            names,
                        };
                        if let Some(target) = resolve_workspace_import(p, &imp, &known_ws_files) {
                            if target != *p {
                                edges.push((target, ast_node_span(p, src, stmt)));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        edges.sort_by(|a, b| a.0.cmp(&b.0));
        import_edges.insert(p.clone(), edges);
    }
    if let Some(extra_map) = root.get("extra_imports").and_then(Value::as_object) {
        for (p, arr_val) in extra_map {
            let mut edges = Vec::new();
            if let Some(arr) = arr_val.as_array() {
                for item in arr {
                    let level = item.get("level").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let module = item
                        .get("module")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let names = item
                        .get("names")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                    let imp = ScannedImport {
                        level,
                        module,
                        names,
                    };
                    if let Some(target) = resolve_workspace_import(p, &imp, &known_ws_files) {
                        if target != *p {
                            edges.push((
                                target,
                                SourceSpan {
                                    file: p.clone(),
                                    start: 0,
                                    end: 0,
                                },
                            ));
                        }
                    }
                }
            }
            edges.sort_by(|a, b| a.0.cmp(&b.0));
            import_edges.entry(p.clone()).or_insert(edges);
        }
    }
    detect_import_cycles(&mod_paths, &import_edges, bag);

    for (p, tree) in &file_asts {
        let src = src_by_path.get(p).copied().unwrap_or("");
        let mut analyzer = FileAnalyzer::new(p, src, &builtins, &known_ws_files, &specs);
        analyzer.analyze_module(tree, bag);
    }

    Some(ParsedPyModule {
        python_version: py_ver,
        file_asts,
        builtins,
    })
}

fn classify_syntax_error(kind: &str, msg: &str) -> &'static str {
    if kind == "tab" || kind == "indent" {
        return "E-PY-INDENT";
    }
    if kind == "lex" {
        return "E-PY-LEX";
    }
    let lower = msg.to_ascii_lowercase();
    for needle in [
        "unterminated string",
        "unterminated triple-quoted",
        "unterminated f-string",
        "eol while scanning",
        "eof while scanning",
        "invalid character",
        "invalid escape",
        "unicode error",
        "invalid decimal literal",
        "invalid hexadecimal literal",
        "invalid binary literal",
        "invalid octal literal",
        "leading zeros in decimal",
        "source code string cannot contain null bytes",
    ] {
        if lower.contains(needle) {
            return "E-PY-LEX";
        }
    }
    "E-PY-SYNTAX"
}

fn detect_import_cycles(
    mod_paths: &BTreeSet<&str>,
    edges: &BTreeMap<String, Vec<(String, SourceSpan)>>,
    bag: &mut DiagnosticBag,
) {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Color {
        Unvisited,
        Visiting,
        Done,
    }
    fn dfs(
        node: &str,
        edges: &BTreeMap<String, Vec<(String, SourceSpan)>>,
        color: &mut BTreeMap<String, Color>,
        stack: &mut Vec<String>,
        reported: &mut BTreeSet<String>,
        bag: &mut DiagnosticBag,
    ) {
        color.insert(node.to_owned(), Color::Visiting);
        stack.push(node.to_owned());
        if let Some(nexts) = edges.get(node) {
            for (dst, span) in nexts {
                match color.get(dst).copied().unwrap_or(Color::Unvisited) {
                    Color::Unvisited => dfs(dst, edges, color, stack, reported, bag),
                    Color::Visiting => {
                        let start = stack.iter().position(|x| x == dst).unwrap_or(0);
                        let mut cycle: Vec<String> = stack[start..].to_vec();
                        cycle.push(dst.clone());
                        let key = cycle.join("->");
                        if reported.insert(key) {
                            bag.push_boxed(Diagnostic::user_source_with_span(
                                "E-PY-IMPORT-CYCLE",
                                "import",
                                format!("cyclic top-level import detected: {}", cycle.join(" -> ")),
                                span.clone(),
                                "extract shared definitions into another module or move one import into a function body",
                            ));
                        }
                    }
                    Color::Done => {}
                }
            }
        }
        stack.pop();
        color.insert(node.to_owned(), Color::Done);
    }

    let mut color = BTreeMap::new();
    let mut stack = Vec::new();
    let mut reported = BTreeSet::new();
    let mut starts: Vec<&str> = mod_paths.iter().copied().collect();
    starts.sort();
    for s in starts {
        if color.get(s).copied().unwrap_or(Color::Unvisited) == Color::Unvisited {
            dfs(s, edges, &mut color, &mut stack, &mut reported, bag);
        }
    }
}

/// Safely queries and allowlists `python3-config --ldflags --embed` flags for
/// standalone non-mixed executables. Returns `(extra_link_libs, extra_link_args)`.
pub fn query_embed_ldflags(bag: &mut DiagnosticBag) -> Option<(Vec<String>, Vec<String>)> {
    let out = match sanitized_command("python3-config")
        .args(["--ldflags", "--embed"])
        .output()
    {
        Ok(o) => o,
        Err(e) => {
            bag.push_boxed(Diagnostic::project_config(
                "E-PY-TOOLCHAIN",
                format!("failed to invoke `python3-config --ldflags --embed`: {e}"),
                "install Python 3.12+ development headers/libraries providing `python3-config`",
            ));
            return None;
        }
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bag.push_boxed(Diagnostic::project_config(
            "E-PY-TOOLCHAIN",
            format!(
                "`python3-config --ldflags --embed` failed: {}",
                stderr.trim()
            ),
            "verify Python 3.12+ development package is installed",
        ));
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    parse_allowlisted_embed_ldflags(&raw, bag)
}

/// Parses and validates linker flags emitted by `python3-config --ldflags --embed`.
pub fn parse_allowlisted_embed_ldflags(
    raw: &str,
    bag: &mut DiagnosticBag,
) -> Option<(Vec<String>, Vec<String>)> {
    if raw
        .chars()
        .any(|c| c.is_control() && !matches!(c, ' ' | '\t' | '\n' | '\r'))
    {
        bag.push_boxed(Diagnostic::project_config(
            "E-PY-TOOLCHAIN",
            "rejected control character in python3-config output",
            "ensure `python3-config --ldflags --embed` emits clean linker flags",
        ));
        return None;
    }
    let is_unsafe_char = |c: char| {
        c.is_control()
            || matches!(
                c,
                ';' | '|' | '&' | '`' | '$' | '(' | ')' | '<' | '>' | '\'' | '"'
            )
    };
    let is_unsafe_path = |s: &str| {
        s.is_empty()
            || s.starts_with('-')
            || s.chars().any(|c| is_unsafe_char(c) || c == ',' || c == '=')
    };
    let mut libs = Vec::new();
    let mut args = Vec::new();
    for tok in raw.split_whitespace() {
        if tok.chars().any(is_unsafe_char) {
            bag.push_boxed(Diagnostic::project_config(
                "E-PY-TOOLCHAIN",
                format!("rejected unsafe character in python3-config flag `{tok}`"),
                "ensure `python3-config --ldflags --embed` emits clean linker flags",
            ));
            return None;
        }
        if let Some(lib) = tok.strip_prefix("-l") {
            if lib.is_empty()
                || lib.starts_with(['-', '.'])
                || lib.contains("..")
                || !lib
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'.'))
            {
                bag.push_boxed(Diagnostic::project_config(
                    "E-PY-TOOLCHAIN",
                    format!("rejected invalid library flag `{tok}` from python3-config"),
                    "allowlist accepts only `-l<name>` with safe identifier characters",
                ));
                return None;
            }
            if !libs.iter().any(|existing: &String| existing == lib) {
                libs.push(lib.to_owned());
            }
        } else if let Some(dir) = tok.strip_prefix("-L") {
            if is_unsafe_path(dir) {
                bag.push_boxed(Diagnostic::project_config(
                    "E-PY-TOOLCHAIN",
                    format!("rejected invalid `-L` flag `{tok}` from python3-config"),
                    "allowlist accepts only `-L<path>` without leading `-`, `,`, `=`, or control chars",
                ));
                return None;
            }
            if !args.iter().any(|existing: &String| existing == tok) {
                args.push(tok.to_owned());
            }
        } else if let Some(rpath) = tok
            .strip_prefix("-Wl,-rpath,")
            .or_else(|| tok.strip_prefix("-Wl,-rpath="))
        {
            if is_unsafe_path(rpath) {
                bag.push_boxed(Diagnostic::project_config(
                    "E-PY-TOOLCHAIN",
                    format!("rejected invalid rpath flag `{tok}` from python3-config"),
                    "allowlist accepts only `-Wl,-rpath[,=]<path>` without leading `-`, `,`, `=`, or control chars",
                ));
                return None;
            }
            if !args.iter().any(|existing: &String| existing == tok) {
                args.push(tok.to_owned());
            }
        } else {
            bag.push_boxed(Diagnostic::project_config(
                "E-PY-TOOLCHAIN",
                format!("rejected unexpected flag `{tok}` from python3-config"),
                "only `-L<path>`, `-l<name>`, and `-Wl,-rpath[,=]<path>` are allowlisted",
            ));
            return None;
        }
    }
    Some((libs, args))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PyType {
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
    fn is_compatible_with(&self, expected: &PyType) -> bool {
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

    fn display(&self) -> String {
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
struct FuncSig {
    posonly_count: usize,
    pos_names: Vec<String>,
    kwonly_names: Vec<String>,
    kwonly_required: BTreeSet<String>,
    min_pos: usize,
    has_vararg: bool,
    has_kwarg: bool,
    param_types: BTreeMap<String, PyType>,
    is_overloaded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeKind {
    Module,
    Function,
    Class,
    Comp,
}

#[derive(Debug, Clone)]
struct Scope {
    kind: ScopeKind,
    bound: BTreeSet<String>,
    globals: BTreeSet<String>,
    nonlocals: BTreeSet<String>,
    params: BTreeSet<String>,
    assigned_locals: Vec<(String, SourceSpan)>,
    used_names: BTreeSet<String>,
    funcs: BTreeMap<String, FuncSig>,
    overloaded_names: BTreeSet<String>,
}

impl Scope {
    fn new(kind: ScopeKind) -> Self {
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

struct FileAnalyzer<'a> {
    file: &'a str,
    src: &'a str,
    builtins: &'a BTreeSet<String>,
    known_ws_files: &'a BTreeSet<String>,
    specs: &'a BTreeMap<String, bool>,
    scopes: Vec<Scope>,
    future_annotations: bool,
    has_star_import: bool,
    imported_aliases: Vec<(String, SourceSpan)>,
    all_exports: BTreeSet<String>,
    referenced_names: BTreeSet<String>,
    in_type_checking: bool,
    in_zero_div_try: bool,
}

impl<'a> FileAnalyzer<'a> {
    fn new(
        file: &'a str,
        src: &'a str,
        builtins: &'a BTreeSet<String>,
        known_ws_files: &'a BTreeSet<String>,
        specs: &'a BTreeMap<String, bool>,
    ) -> Self {
        Self {
            file,
            src,
            builtins,
            known_ws_files,
            specs,
            scopes: Vec::new(),
            future_annotations: false,
            has_star_import: false,
            imported_aliases: Vec::new(),
            all_exports: BTreeSet::new(),
            referenced_names: BTreeSet::new(),
            in_type_checking: false,
            in_zero_div_try: false,
        }
    }

    fn span(&self, node: &Value) -> SourceSpan {
        ast_node_span(self.file, self.src, node)
    }

    fn analyze_module(&mut self, tree: &Value, bag: &mut DiagnosticBag) {
        let Some(body) = tree.get("body").and_then(Value::as_array) else {
            return;
        };
        let mut mod_scope = Scope::new(ScopeKind::Module);
        for stmt in body {
            if node_tag(stmt) == "ImportFrom"
                && stmt.get("module").and_then(Value::as_str) == Some("__future__")
            {
                if let Some(names) = stmt.get("names").and_then(Value::as_array) {
                    if names
                        .iter()
                        .any(|a| a.get("name").and_then(Value::as_str) == Some("annotations"))
                    {
                        self.future_annotations = true;
                    }
                }
            }
            if node_tag(stmt) == "ImportFrom"
                && stmt
                    .get("names")
                    .and_then(Value::as_array)
                    .is_some_and(|ns| {
                        ns.iter()
                            .any(|a| a.get("name").and_then(Value::as_str) == Some("*"))
                    })
            {
                self.has_star_import = true;
            }
            if let Some(exports) = extract_dunder_all(stmt) {
                self.all_exports.extend(exports);
            }
            self.collect_stmt_bindings(stmt, &mut mod_scope, false);
            self.collect_func_sig(stmt, &mut mod_scope);
        }
        self.scopes.push(mod_scope);

        self.check_block(body, None, bag);

        // Unused imports (skip __init__.py, __all__, TYPE_CHECKING, and `_`-prefixed names).
        if !self.file.ends_with("__init__.py") {
            let mut reported_imports = BTreeSet::new();
            for (alias, span) in &self.imported_aliases {
                if alias.starts_with('_') || self.all_exports.contains(alias) {
                    continue;
                }
                if !self.referenced_names.contains(alias) && reported_imports.insert(alias.clone())
                {
                    bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-UNUSED-IMPORT",
                        "type_check",
                        format!("unused import `{alias}`"),
                        span.clone(),
                        format!("remove the unused import `{alias}` or export it via `__all__`"),
                    ));
                }
            }
        }
        self.scopes.pop();
    }

    fn collect_func_sig(&self, stmt: &Value, scope: &mut Scope) {
        if !matches!(node_tag(stmt), "FunctionDef" | "AsyncFunctionDef") {
            return;
        }
        let Some(name) = stmt.get("name").and_then(Value::as_str) else {
            return;
        };
        let is_overloaded = is_decorated_with(stmt, "overload");
        if is_overloaded {
            scope.overloaded_names.insert(name.to_owned());
        }
        let Some(args) = stmt.get("args") else {
            return;
        };
        let posonly = args
            .get("posonlyargs")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let regular = args
            .get("args")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let defaults_len = args
            .get("defaults")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let kwonly = args
            .get("kwonlyargs")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let kw_defaults = args
            .get("kw_defaults")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let mut pos_names = Vec::new();
        let mut param_types = BTreeMap::new();
        for a in posonly.iter().chain(regular.iter()) {
            if let Some(an) = a.get("arg").and_then(Value::as_str) {
                pos_names.push(an.to_owned());
                let ty = a
                    .get("annotation")
                    .filter(|v| !v.is_null())
                    .map(parse_type_annotation)
                    .unwrap_or(PyType::Unknown);
                param_types.insert(an.to_owned(), ty);
            }
        }
        let mut kwonly_names = Vec::new();
        let mut kwonly_required = BTreeSet::new();
        for (i, a) in kwonly.iter().enumerate() {
            if let Some(an) = a.get("arg").and_then(Value::as_str) {
                kwonly_names.push(an.to_owned());
                let has_default = kw_defaults.get(i).is_some_and(|v| !v.is_null());
                if !has_default {
                    kwonly_required.insert(an.to_owned());
                }
                let ty = a
                    .get("annotation")
                    .filter(|v| !v.is_null())
                    .map(parse_type_annotation)
                    .unwrap_or(PyType::Unknown);
                param_types.insert(an.to_owned(), ty);
            }
        }
        let total_pos = pos_names.len();
        let min_pos = total_pos.saturating_sub(defaults_len);
        // Do not overwrite an earlier non-overloaded sig with an overload stub.
        if !is_overloaded && !scope.overloaded_names.contains(name) {
            scope.funcs.insert(
                name.to_owned(),
                FuncSig {
                    posonly_count: posonly.len(),
                    pos_names,
                    kwonly_names,
                    kwonly_required,
                    min_pos,
                    has_vararg: args.get("vararg").is_some_and(|v| !v.is_null()),
                    has_kwarg: args.get("kwarg").is_some_and(|v| !v.is_null()),
                    param_types,
                    is_overloaded,
                },
            );
        }
    }

    fn collect_stmt_bindings(&self, stmt: &Value, scope: &mut Scope, inside_func_or_class: bool) {
        match node_tag(stmt) {
            "FunctionDef" | "AsyncFunctionDef" | "ClassDef" => {
                if let Some(nm) = stmt.get("name").and_then(Value::as_str) {
                    scope.bound.insert(nm.to_owned());
                    if scope.kind == ScopeKind::Function {
                        scope.assigned_locals.push((nm.to_owned(), self.span(stmt)));
                    }
                }
                // Decorators and defaults are evaluated in the current scope; do not enter body.
            }
            "TypeAlias" => {
                if let Some(nm) = stmt
                    .get("name")
                    .and_then(|n| n.get("id"))
                    .and_then(Value::as_str)
                {
                    scope.bound.insert(nm.to_owned());
                }
            }
            "Import" => {
                if let Some(names) = stmt.get("names").and_then(Value::as_array) {
                    for a in names {
                        let bound = a.get("asname").and_then(Value::as_str).or_else(|| {
                            a.get("name")
                                .and_then(Value::as_str)
                                .and_then(|s| s.split('.').next())
                        });
                        if let Some(nm) = bound {
                            scope.bound.insert(nm.to_owned());
                        }
                    }
                }
            }
            "ImportFrom" => {
                if let Some(names) = stmt.get("names").and_then(Value::as_array) {
                    for a in names {
                        if let Some(nm) = a
                            .get("asname")
                            .and_then(Value::as_str)
                            .or_else(|| a.get("name").and_then(Value::as_str))
                        {
                            if nm != "*" {
                                scope.bound.insert(nm.to_owned());
                            }
                        }
                    }
                }
            }
            "Global" => {
                if let Some(names) = stmt.get("names").and_then(Value::as_array) {
                    for nm in names.iter().filter_map(Value::as_str) {
                        scope.globals.insert(nm.to_owned());
                    }
                }
            }
            "Nonlocal" => {
                if let Some(names) = stmt.get("names").and_then(Value::as_array) {
                    for nm in names.iter().filter_map(Value::as_str) {
                        scope.nonlocals.insert(nm.to_owned());
                    }
                }
            }
            "Assign" => {
                if let Some(targets) = stmt.get("targets").and_then(Value::as_array) {
                    for t in targets {
                        self.collect_target_names(t, scope, true);
                    }
                }
                if let Some(val) = stmt.get("value") {
                    self.collect_walrus(val, scope);
                }
            }
            "AnnAssign" => {
                if let Some(t) = stmt.get("target") {
                    let has_val = stmt.get("value").is_some_and(|v| !v.is_null());
                    if has_val || node_tag(t) == "Name" {
                        self.collect_target_names(t, scope, has_val);
                    }
                }
                if let Some(val) = stmt.get("value").filter(|v| !v.is_null()) {
                    self.collect_walrus(val, scope);
                }
            }
            "AugAssign" => {
                if let Some(t) = stmt.get("target") {
                    self.collect_target_names(t, scope, false);
                }
                if let Some(val) = stmt.get("value") {
                    self.collect_walrus(val, scope);
                }
            }
            "For" | "AsyncFor" => {
                if let Some(t) = stmt.get("target") {
                    self.collect_target_names(t, scope, true);
                }
                if let Some(iter) = stmt.get("iter") {
                    self.collect_walrus(iter, scope);
                }
                self.collect_stmt_list_bindings(stmt.get("body"), scope, inside_func_or_class);
                self.collect_stmt_list_bindings(stmt.get("orelse"), scope, inside_func_or_class);
            }
            "With" | "AsyncWith" => {
                if let Some(items) = stmt.get("items").and_then(Value::as_array) {
                    for it in items {
                        if let Some(ctx) = it.get("context_expr") {
                            self.collect_walrus(ctx, scope);
                        }
                        if let Some(ov) = it.get("optional_vars").filter(|v| !v.is_null()) {
                            self.collect_target_names(ov, scope, true);
                        }
                    }
                }
                self.collect_stmt_list_bindings(stmt.get("body"), scope, inside_func_or_class);
            }
            "If" | "While" => {
                if let Some(test) = stmt.get("test") {
                    self.collect_walrus(test, scope);
                }
                self.collect_stmt_list_bindings(stmt.get("body"), scope, inside_func_or_class);
                self.collect_stmt_list_bindings(stmt.get("orelse"), scope, inside_func_or_class);
            }
            "Try" | "TryStar" => {
                self.collect_stmt_list_bindings(stmt.get("body"), scope, inside_func_or_class);
                if let Some(handlers) = stmt.get("handlers").and_then(Value::as_array) {
                    for h in handlers {
                        if let Some(nm) = h.get("name").and_then(Value::as_str) {
                            scope.bound.insert(nm.to_owned());
                        }
                        self.collect_stmt_list_bindings(h.get("body"), scope, inside_func_or_class);
                    }
                }
                self.collect_stmt_list_bindings(stmt.get("orelse"), scope, inside_func_or_class);
                self.collect_stmt_list_bindings(stmt.get("finalbody"), scope, inside_func_or_class);
            }
            "Match" => {
                if let Some(sub) = stmt.get("subject") {
                    self.collect_walrus(sub, scope);
                }
                if let Some(cases) = stmt.get("cases").and_then(Value::as_array) {
                    for c in cases {
                        if let Some(pat) = c.get("pattern") {
                            self.collect_pattern_names(pat, scope);
                        }
                        if let Some(g) = c.get("guard").filter(|v| !v.is_null()) {
                            self.collect_walrus(g, scope);
                        }
                        self.collect_stmt_list_bindings(c.get("body"), scope, inside_func_or_class);
                    }
                }
            }
            "Expr" => {
                if let Some(val) = stmt.get("value") {
                    self.collect_walrus(val, scope);
                }
            }
            "Return" => {
                if let Some(val) = stmt.get("value").filter(|v| !v.is_null()) {
                    self.collect_walrus(val, scope);
                }
            }
            _ => {}
        }
    }

    fn collect_stmt_list_bindings(
        &self,
        val: Option<&Value>,
        scope: &mut Scope,
        inside_func_or_class: bool,
    ) {
        if let Some(arr) = val.and_then(Value::as_array) {
            for s in arr {
                self.collect_stmt_bindings(s, scope, inside_func_or_class);
            }
        }
    }

    fn collect_target_names(&self, target: &Value, scope: &mut Scope, record_unused: bool) {
        match node_tag(target) {
            "Name" => {
                if let Some(id) = target.get("id").and_then(Value::as_str) {
                    scope.bound.insert(id.to_owned());
                    if record_unused && scope.kind == ScopeKind::Function {
                        scope
                            .assigned_locals
                            .push((id.to_owned(), self.span(target)));
                    }
                }
            }
            "Tuple" | "List" => {
                if let Some(elts) = target.get("elts").and_then(Value::as_array) {
                    for e in elts {
                        self.collect_target_names(e, scope, record_unused);
                    }
                }
            }
            "Starred" => {
                if let Some(v) = target.get("value") {
                    self.collect_target_names(v, scope, record_unused);
                }
            }
            _ => {}
        }
    }

    fn collect_pattern_names(&self, pat: &Value, scope: &mut Scope) {
        match node_tag(pat) {
            "MatchAs" => {
                if let Some(nm) = pat.get("name").and_then(Value::as_str) {
                    scope.bound.insert(nm.to_owned());
                }
                if let Some(sub) = pat.get("pattern").filter(|v| !v.is_null()) {
                    self.collect_pattern_names(sub, scope);
                }
            }
            "MatchStar" => {
                if let Some(nm) = pat.get("name").and_then(Value::as_str) {
                    scope.bound.insert(nm.to_owned());
                }
            }
            "MatchMapping" => {
                if let Some(rest) = pat.get("rest").and_then(Value::as_str) {
                    scope.bound.insert(rest.to_owned());
                }
                if let Some(pats) = pat.get("patterns").and_then(Value::as_array) {
                    for p in pats {
                        self.collect_pattern_names(p, scope);
                    }
                }
            }
            "MatchSequence" => {
                if let Some(pats) = pat.get("patterns").and_then(Value::as_array) {
                    for p in pats {
                        self.collect_pattern_names(p, scope);
                    }
                }
            }
            "MatchClass" => {
                for key in ["patterns", "kwd_patterns"] {
                    if let Some(pats) = pat.get(key).and_then(Value::as_array) {
                        for p in pats {
                            self.collect_pattern_names(p, scope);
                        }
                    }
                }
            }
            "MatchOr" => {
                if let Some(pats) = pat.get("patterns").and_then(Value::as_array) {
                    for p in pats {
                        self.collect_pattern_names(p, scope);
                    }
                }
            }
            _ => {}
        }
    }

    fn collect_walrus(&self, expr: &Value, scope: &mut Scope) {
        match node_tag(expr) {
            "Lambda" => return,
            "NamedExpr" => {
                if let Some(t) = expr.get("target") {
                    self.collect_target_names(t, scope, true);
                }
                if let Some(v) = expr.get("value") {
                    self.collect_walrus(v, scope);
                }
                return;
            }
            _ => {}
        }
        if let Some(obj) = expr.as_object() {
            for (k, v) in obj {
                if matches!(
                    k.as_str(),
                    "_t" | "lineno" | "col_offset" | "end_lineno" | "end_col_offset"
                ) {
                    continue;
                }
                if v.is_object() {
                    self.collect_walrus(v, scope);
                } else if let Some(arr) = v.as_array() {
                    for item in arr {
                        self.collect_walrus(item, scope);
                    }
                }
            }
        }
    }

    fn check_block(
        &mut self,
        stmts: &[Value],
        expected_ret: Option<&PyType>,
        bag: &mut DiagnosticBag,
    ) {
        let mut terminated = false;
        let mut warned_unreach = false;
        for stmt in stmts {
            if terminated && !warned_unreach {
                bag.push_boxed(Diagnostic::warning_with_span(
                    "W-PY-UNREACHABLE",
                    "type_check",
                    "unreachable statement after terminator",
                    self.span(stmt),
                    "remove dead code following `return`, `raise`, `break`, or `continue`",
                ));
                warned_unreach = true;
            }
            self.check_stmt(stmt, expected_ret, bag);
            if stmt_always_terminates(stmt) {
                terminated = true;
            }
        }
    }

    fn check_stmt(&mut self, stmt: &Value, expected_ret: Option<&PyType>, bag: &mut DiagnosticBag) {
        match node_tag(stmt) {
            "Import" => {
                if let Some(names) = stmt.get("names").and_then(Value::as_array) {
                    for a in names {
                        let Some(nm) = a.get("name").and_then(Value::as_str) else {
                            continue;
                        };
                        let bound = a
                            .get("asname")
                            .and_then(Value::as_str)
                            .or_else(|| nm.split('.').next())
                            .unwrap_or(nm);
                        if !self.in_type_checking {
                            self.imported_aliases.push((bound.to_owned(), self.span(a)));
                            let imp = ScannedImport {
                                level: 0,
                                module: Some(nm.to_owned()),
                                names: Vec::new(),
                            };
                            if resolve_workspace_import(self.file, &imp, self.known_ws_files)
                                .is_none()
                            {
                                let root = nm.split('.').next().unwrap_or(nm);
                                if root != "__future__"
                                    && !self.specs.get(root).copied().unwrap_or(false)
                                {
                                    bag.push_boxed(Diagnostic::user_source_with_span(
                                        "E-PY-IMPORT-NOT-FOUND",
                                        "import",
                                        format!("no module named `{nm}` in workspace or host Python"),
                                        self.span(a),
                                        "verify the module name, local path, or installed Python packages",
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            "ImportFrom" => {
                let level = stmt.get("level").and_then(Value::as_u64).unwrap_or(0) as usize;
                let module = stmt.get("module").and_then(Value::as_str);
                let names_arr = stmt
                    .get("names")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let names: Vec<String> = names_arr
                    .iter()
                    .filter_map(|a| a.get("name").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect();
                if !self.in_type_checking && module != Some("__future__") {
                    for a in names_arr {
                        if let Some(bound) = a
                            .get("asname")
                            .and_then(Value::as_str)
                            .or_else(|| a.get("name").and_then(Value::as_str))
                        {
                            if bound != "*" {
                                self.imported_aliases.push((bound.to_owned(), self.span(a)));
                            }
                        }
                    }
                    let imp = ScannedImport {
                        level,
                        module: module.map(str::to_owned),
                        names,
                    };
                    if resolve_workspace_import(self.file, &imp, self.known_ws_files).is_none() {
                        if level > 0 {
                            let label = module.unwrap_or(".");
                            bag.push_boxed(Diagnostic::user_source_with_span(
                                "E-PY-IMPORT-NOT-FOUND",
                                "import",
                                format!("relative import `{label}` not found in workspace"),
                                self.span(stmt),
                                "check the relative import level and module filename",
                            ));
                        } else if let Some(m) = module {
                            let root = m.split('.').next().unwrap_or(m);
                            if !self.specs.get(root).copied().unwrap_or(false) {
                                bag.push_boxed(Diagnostic::user_source_with_span(
                                    "E-PY-IMPORT-NOT-FOUND",
                                    "import",
                                    format!("no module named `{m}` in workspace or host Python"),
                                    self.span(stmt),
                                    "verify the module name, local path, or installed Python packages",
                                ));
                            }
                        }
                    }
                }
            }
            "Nonlocal" => {
                if let Some(names) = stmt.get("names").and_then(Value::as_array) {
                    for nm in names.iter().filter_map(Value::as_str) {
                        let valid = self.validate_nonlocal(nm);
                        if !valid {
                            bag.push_boxed(Diagnostic::user_source_with_span(
                                "E-PY-NONLOCAL",
                                "type_check",
                                format!("no binding for nonlocal `{nm}` found"),
                                self.span(stmt),
                                "declare the variable in an enclosing function scope or use `global`",
                            ));
                        }
                    }
                }
            }
            "FunctionDef" | "AsyncFunctionDef" => self.check_func_def(stmt, bag),
            "ClassDef" => self.check_class_def(stmt, bag),
            "TypeAlias" => {
                let mut tparams = Scope::new(ScopeKind::Comp);
                add_type_params(stmt.get("type_params"), &mut tparams);
                self.scopes.push(tparams);
                if let Some(v) = stmt.get("value") {
                    self.check_expr(v, bag);
                }
                self.scopes.pop();
            }
            "Assign" => {
                if let Some(val) = stmt.get("value") {
                    self.check_expr(val, bag);
                }
                if let Some(targets) = stmt.get("targets").and_then(Value::as_array) {
                    for t in targets {
                        self.check_target_expr(t, bag);
                    }
                }
            }
            "AnnAssign" => {
                if let Some(val) = stmt.get("value").filter(|v| !v.is_null()) {
                    self.check_expr(val, bag);
                    if let Some(ann) = stmt.get("annotation") {
                        let expected = parse_type_annotation(ann);
                        let actual = infer_expr_type(val);
                        if !actual.is_compatible_with(&expected) {
                            bag.push_boxed(Diagnostic::user_source_with_span(
                                "E-PY-TYPE",
                                "type_check",
                                format!(
                                    "cannot assign value of type `{}` to annotation `{}`",
                                    actual.display(),
                                    expected.display()
                                ),
                                self.span(val),
                                format!("provide a value compatible with `{}`", expected.display()),
                            ));
                        }
                    }
                }
                if !self.future_annotations {
                    if let Some(ann) = stmt.get("annotation") {
                        self.check_annotation(ann, bag);
                    }
                }
                if let Some(t) = stmt.get("target") {
                    self.check_target_expr(t, bag);
                }
            }
            "AugAssign" => {
                if let Some(t) = stmt.get("target") {
                    self.check_expr(t, bag);
                }
                if let Some(val) = stmt.get("value") {
                    self.check_expr(val, bag);
                    let op = stmt.get("op").map(node_tag).unwrap_or("");
                    if !self.in_zero_div_try
                        && matches!(op, "Div" | "FloorDiv" | "Mod")
                        && is_const_zero(val)
                    {
                        bag.push_boxed(Diagnostic::user_source_with_span(
                            "E-PY-CONST-DIV-ZERO",
                            "type_check",
                            "division or modulo by constant zero",
                            self.span(val),
                            "replace or guard the zero divisor",
                        ));
                    }
                }
            }
            "Return" => {
                if let Some(val) = stmt.get("value").filter(|v| !v.is_null()) {
                    self.check_expr(val, bag);
                    if let Some(exp) = expected_ret {
                        let actual = infer_expr_type(val);
                        if !actual.is_compatible_with(exp) {
                            bag.push_boxed(Diagnostic::user_source_with_span(
                                "E-PY-RETURN-TYPE",
                                "type_check",
                                format!(
                                    "return expression has type `{}`, expected `{}`",
                                    actual.display(),
                                    exp.display()
                                ),
                                self.span(val),
                                format!("return a value matching `{}`", exp.display()),
                            ));
                        }
                    }
                } else if let Some(exp) = expected_ret {
                    if !PyType::None.is_compatible_with(exp) {
                        bag.push_boxed(Diagnostic::user_source_with_span(
                            "E-PY-RETURN-TYPE",
                            "type_check",
                            format!("bare `return` yields `None`, expected `{}`", exp.display()),
                            self.span(stmt),
                            format!("return a value of type `{}`", exp.display()),
                        ));
                    }
                }
            }
            "If" => {
                let prev_tc = self.in_type_checking;
                if is_type_checking_if(stmt) {
                    self.in_type_checking = true;
                } else if let Some(test) = stmt.get("test") {
                    self.check_expr(test, bag);
                    if !is_name_eq_main(test) && is_bool_literal(test).is_some() {
                        bag.push_boxed(Diagnostic::warning_with_span(
                            "W-PY-CONST-CONDITION",
                            "type_check",
                            "constant condition in `if` statement",
                            self.span(test),
                            "remove the dead branch or replace with a dynamic condition",
                        ));
                    }
                }
                if let Some(body) = stmt.get("body").and_then(Value::as_array) {
                    self.check_block(body, expected_ret, bag);
                }
                self.in_type_checking = prev_tc;
                if let Some(orelse) = stmt.get("orelse").and_then(Value::as_array) {
                    self.check_block(orelse, expected_ret, bag);
                }
            }
            "While" => {
                if let Some(test) = stmt.get("test") {
                    self.check_expr(test, bag);
                    // `while True:` is idiomatic; only warn on `while False:`.
                    if is_bool_literal(test) == Some(false) {
                        bag.push_boxed(Diagnostic::warning_with_span(
                            "W-PY-CONST-CONDITION",
                            "type_check",
                            "loop condition is always `False`",
                            self.span(test),
                            "remove the unreachable loop body",
                        ));
                    }
                }
                if let Some(body) = stmt.get("body").and_then(Value::as_array) {
                    self.check_block(body, expected_ret, bag);
                }
                if let Some(orelse) = stmt.get("orelse").and_then(Value::as_array) {
                    self.check_block(orelse, expected_ret, bag);
                }
            }
            "For" | "AsyncFor" => {
                if let Some(iter) = stmt.get("iter") {
                    self.check_expr(iter, bag);
                }
                if let Some(t) = stmt.get("target") {
                    self.check_target_expr(t, bag);
                }
                if let Some(body) = stmt.get("body").and_then(Value::as_array) {
                    self.check_block(body, expected_ret, bag);
                }
                if let Some(orelse) = stmt.get("orelse").and_then(Value::as_array) {
                    self.check_block(orelse, expected_ret, bag);
                }
            }
            "With" | "AsyncWith" => {
                if let Some(items) = stmt.get("items").and_then(Value::as_array) {
                    for it in items {
                        if let Some(ctx) = it.get("context_expr") {
                            self.check_expr(ctx, bag);
                        }
                        if let Some(ov) = it.get("optional_vars").filter(|v| !v.is_null()) {
                            self.check_target_expr(ov, bag);
                        }
                    }
                }
                if let Some(body) = stmt.get("body").and_then(Value::as_array) {
                    self.check_block(body, expected_ret, bag);
                }
            }
            "Try" | "TryStar" => {
                let prev_zd = self.in_zero_div_try;
                let catches_zd = stmt
                    .get("handlers")
                    .and_then(Value::as_array)
                    .is_some_and(|hs| hs.iter().any(handler_catches_zero_div));
                if catches_zd {
                    self.in_zero_div_try = true;
                }
                if let Some(body) = stmt.get("body").and_then(Value::as_array) {
                    self.check_block(body, expected_ret, bag);
                }
                self.in_zero_div_try = prev_zd;
                if let Some(handlers) = stmt.get("handlers").and_then(Value::as_array) {
                    for h in handlers {
                        if let Some(ty) = h.get("type").filter(|v| !v.is_null()) {
                            self.check_expr(ty, bag);
                        }
                        if let Some(body) = h.get("body").and_then(Value::as_array) {
                            self.check_block(body, expected_ret, bag);
                        }
                    }
                }
                if let Some(orelse) = stmt.get("orelse").and_then(Value::as_array) {
                    self.check_block(orelse, expected_ret, bag);
                }
                if let Some(finalbody) = stmt.get("finalbody").and_then(Value::as_array) {
                    self.check_block(finalbody, expected_ret, bag);
                }
            }
            "Match" => {
                if let Some(sub) = stmt.get("subject") {
                    self.check_expr(sub, bag);
                }
                if let Some(cases) = stmt.get("cases").and_then(Value::as_array) {
                    for c in cases {
                        if let Some(g) = c.get("guard").filter(|v| !v.is_null()) {
                            self.check_expr(g, bag);
                        }
                        if let Some(body) = c.get("body").and_then(Value::as_array) {
                            self.check_block(body, expected_ret, bag);
                        }
                    }
                }
            }
            "Expr" => {
                if let Some(v) = stmt.get("value") {
                    self.check_expr(v, bag);
                }
            }
            "Raise" => {
                if let Some(v) = stmt.get("exc").filter(|v| !v.is_null()) {
                    self.check_expr(v, bag);
                }
                if let Some(c) = stmt.get("cause").filter(|v| !v.is_null()) {
                    self.check_expr(c, bag);
                }
            }
            "Assert" => {
                if let Some(t) = stmt.get("test") {
                    self.check_expr(t, bag);
                }
                if let Some(m) = stmt.get("msg").filter(|v| !v.is_null()) {
                    self.check_expr(m, bag);
                }
            }
            "Delete" => {
                if let Some(targets) = stmt.get("targets").and_then(Value::as_array) {
                    for t in targets {
                        self.check_target_expr(t, bag);
                    }
                }
            }
            _ => {}
        }
    }

    fn check_func_def(&mut self, stmt: &Value, bag: &mut DiagnosticBag) {
        if let Some(decs) = stmt.get("decorator_list").and_then(Value::as_array) {
            for d in decs {
                self.check_expr(d, bag);
            }
        }
        let args = stmt.get("args");
        if let Some(a) = args {
            for key in ["defaults", "kw_defaults"] {
                if let Some(defs) = a.get(key).and_then(Value::as_array) {
                    for d in defs {
                        if d.is_null() {
                            continue;
                        }
                        self.check_expr(d, bag);
                        if is_mutable_default(d) {
                            bag.push_boxed(Diagnostic::warning_with_span(
                                "W-PY-DEFAULT-MUTABLE",
                                "type_check",
                                "mutable literal used as default argument value",
                                self.span(d),
                                "default to `None` and initialize a new container inside the function",
                            ));
                        }
                    }
                }
            }
        }

        let mut fn_scope = Scope::new(ScopeKind::Function);
        add_type_params(stmt.get("type_params"), &mut fn_scope);
        let mut param_list: Vec<(String, SourceSpan)> = Vec::new();
        if let Some(a) = args {
            for key in ["posonlyargs", "args", "kwonlyargs"] {
                if let Some(arr) = a.get(key).and_then(Value::as_array) {
                    for arg in arr {
                        if let Some(nm) = arg.get("arg").and_then(Value::as_str) {
                            fn_scope.bound.insert(nm.to_owned());
                            fn_scope.params.insert(nm.to_owned());
                            param_list.push((nm.to_owned(), self.span(arg)));
                        }
                        if !self.future_annotations {
                            if let Some(ann) = arg.get("annotation").filter(|v| !v.is_null()) {
                                self.check_annotation(ann, bag);
                            }
                        }
                    }
                }
            }
            for key in ["vararg", "kwarg"] {
                if let Some(arg) = a.get(key).filter(|v| !v.is_null()) {
                    if let Some(nm) = arg.get("arg").and_then(Value::as_str) {
                        fn_scope.bound.insert(nm.to_owned());
                        fn_scope.params.insert(nm.to_owned());
                    }
                }
            }
        }
        if !self.future_annotations {
            if let Some(ret) = stmt.get("returns").filter(|v| !v.is_null()) {
                self.check_annotation(ret, bag);
            }
        }

        let body = stmt
            .get("body")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for s in body {
            self.collect_stmt_bindings(s, &mut fn_scope, true);
            self.collect_func_sig(s, &mut fn_scope);
        }

        let is_stub = is_stub_body(body)
            || is_decorated_with(stmt, "overload")
            || is_decorated_with(stmt, "abstractmethod");
        let is_async_or_gen = node_tag(stmt) == "AsyncFunctionDef" || body_contains_yield(body);
        let expected_ret = if !is_stub && !is_async_or_gen {
            stmt.get("returns")
                .filter(|v| !v.is_null())
                .map(parse_type_annotation)
        } else {
            None
        };

        self.scopes.push(fn_scope);
        self.check_block(body, expected_ret.as_ref(), bag);
        let finished = self.scopes.pop().expect("function scope pushed");

        // Propagate names read in this function to enclosing scopes (for unused-local tracking).
        for used in &finished.used_names {
            for outer in self.scopes.iter_mut().rev() {
                outer.used_names.insert(used.clone());
                if outer.bound.contains(used) {
                    break;
                }
            }
        }

        if !is_stub {
            let mut warned_params = BTreeSet::new();
            for (pname, pspan) in param_list {
                if pname.starts_with('_') || matches!(pname.as_str(), "self" | "cls") {
                    continue;
                }
                if !finished.used_names.contains(&pname) && warned_params.insert(pname.clone()) {
                    bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-UNUSED-PARAM",
                        "type_check",
                        format!("unused parameter `{pname}`"),
                        pspan,
                        format!("remove `{pname}` or prefix it with `_`"),
                    ));
                }
            }
            let mut warned_locals = BTreeSet::new();
            for (lname, lspan) in finished.assigned_locals {
                if lname.starts_with('_')
                    || finished.globals.contains(&lname)
                    || finished.nonlocals.contains(&lname)
                    || finished.params.contains(&lname)
                {
                    continue;
                }
                if !finished.used_names.contains(&lname) && warned_locals.insert(lname.clone()) {
                    bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-UNUSED-LOCAL",
                        "type_check",
                        format!("unused local variable `{lname}`"),
                        lspan,
                        format!("remove `{lname}` or prefix it with `_`"),
                    ));
                }
            }
        }
    }

    fn check_class_def(&mut self, stmt: &Value, bag: &mut DiagnosticBag) {
        if let Some(decs) = stmt.get("decorator_list").and_then(Value::as_array) {
            for d in decs {
                self.check_expr(d, bag);
            }
        }
        if let Some(bases) = stmt.get("bases").and_then(Value::as_array) {
            for b in bases {
                self.check_expr(b, bag);
            }
        }
        if let Some(kws) = stmt.get("keywords").and_then(Value::as_array) {
            for kw in kws {
                if let Some(v) = kw.get("value") {
                    self.check_expr(v, bag);
                }
            }
        }
        let mut cls_scope = Scope::new(ScopeKind::Class);
        add_type_params(stmt.get("type_params"), &mut cls_scope);
        let body = stmt
            .get("body")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for s in body {
            self.collect_stmt_bindings(s, &mut cls_scope, true);
        }
        self.scopes.push(cls_scope);
        self.check_block(body, None, bag);
        let finished = self.scopes.pop().expect("class scope pushed");
        if let Some(parent) = self.scopes.last_mut() {
            parent.used_names.extend(finished.used_names);
        }
    }

    fn check_target_expr(&mut self, target: &Value, bag: &mut DiagnosticBag) {
        match node_tag(target) {
            "Attribute" => {
                if let Some(v) = target.get("value") {
                    self.check_expr(v, bag);
                }
            }
            "Subscript" => {
                if let Some(v) = target.get("value") {
                    self.check_expr(v, bag);
                }
                if let Some(s) = target.get("slice") {
                    self.check_expr(s, bag);
                }
            }
            "Tuple" | "List" => {
                if let Some(elts) = target.get("elts").and_then(Value::as_array) {
                    for e in elts {
                        self.check_target_expr(e, bag);
                    }
                }
            }
            "Starred" => {
                if let Some(v) = target.get("value") {
                    self.check_target_expr(v, bag);
                }
            }
            _ => {}
        }
    }

    fn check_annotation(&mut self, ann: &Value, bag: &mut DiagnosticBag) {
        // String literal annotations are forward references; skip undefined-name checks.
        if node_tag(ann) == "Constant"
            && ann.pointer("/value/_c").and_then(Value::as_str) == Some("str")
        {
            return;
        }
        self.check_expr(ann, bag);
    }

    fn check_expr(&mut self, expr: &Value, bag: &mut DiagnosticBag) {
        match node_tag(expr) {
            "Name" => {
                if let Some(id) = expr.get("id").and_then(Value::as_str) {
                    self.referenced_names.insert(id.to_owned());
                    if let Some(cur) = self.scopes.last_mut() {
                        cur.used_names.insert(id.to_owned());
                    }
                    if !self.has_star_import && !self.is_name_visible(id) {
                        let suggestion = suggest_name(id, self.visible_names());
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-PY-BIND",
                            "type_check",
                            format!("name `{id}` is not defined"),
                            self.span(expr),
                            match &suggestion {
                                Some(s) => format!("did you mean `{s}`?"),
                                None => format!(
                                    "bind `{id}` in an enclosing scope or import it before use"
                                ),
                            },
                        );
                        if let Some(s) = suggestion {
                            diag.note.push(format!("did you mean `{s}`?"));
                        }
                        bag.push_boxed(diag);
                    }
                }
            }
            "BinOp" => {
                if let Some(l) = expr.get("left") {
                    self.check_expr(l, bag);
                }
                if let Some(r) = expr.get("right") {
                    self.check_expr(r, bag);
                    let op = expr.get("op").map(node_tag).unwrap_or("");
                    if !self.in_zero_div_try
                        && matches!(op, "Div" | "FloorDiv" | "Mod")
                        && is_const_zero(r)
                    {
                        bag.push_boxed(Diagnostic::user_source_with_span(
                            "E-PY-CONST-DIV-ZERO",
                            "type_check",
                            "division or modulo by constant zero",
                            self.span(r),
                            "guard against zero denominators before dividing",
                        ));
                    }
                }
            }
            "Call" => {
                if let Some(func) = expr.get("func") {
                    self.check_expr(func, bag);
                }
                let args = expr
                    .get("args")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let keywords = expr
                    .get("keywords")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                for a in args {
                    self.check_expr(a, bag);
                }
                for kw in keywords {
                    if let Some(v) = kw.get("value") {
                        self.check_expr(v, bag);
                    }
                }
                self.check_call_sig(expr, args, keywords, bag);
            }
            "Lambda" => {
                let args = expr.get("args");
                if let Some(a) = args {
                    for key in ["defaults", "kw_defaults"] {
                        if let Some(defs) = a.get(key).and_then(Value::as_array) {
                            for d in defs.iter().filter(|v| !v.is_null()) {
                                self.check_expr(d, bag);
                            }
                        }
                    }
                }
                let mut lam_scope = Scope::new(ScopeKind::Function);
                if let Some(a) = args {
                    for key in ["posonlyargs", "args", "kwonlyargs"] {
                        if let Some(arr) = a.get(key).and_then(Value::as_array) {
                            for arg in arr {
                                if let Some(nm) = arg.get("arg").and_then(Value::as_str) {
                                    lam_scope.bound.insert(nm.to_owned());
                                    lam_scope.params.insert(nm.to_owned());
                                }
                            }
                        }
                    }
                    for key in ["vararg", "kwarg"] {
                        if let Some(arg) = a.get(key).filter(|v| !v.is_null()) {
                            if let Some(nm) = arg.get("arg").and_then(Value::as_str) {
                                lam_scope.bound.insert(nm.to_owned());
                                lam_scope.params.insert(nm.to_owned());
                            }
                        }
                    }
                }
                self.scopes.push(lam_scope);
                if let Some(body) = expr.get("body") {
                    self.check_expr(body, bag);
                }
                let finished = self.scopes.pop().expect("lambda scope");
                for used in &finished.used_names {
                    for outer in self.scopes.iter_mut().rev() {
                        outer.used_names.insert(used.clone());
                        if outer.bound.contains(used) {
                            break;
                        }
                    }
                }
            }
            "ListComp" | "SetComp" | "DictComp" | "GeneratorExp" => {
                let gens = expr
                    .get("generators")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if let Some(first) = gens.first() {
                    if let Some(it) = first.get("iter") {
                        self.check_expr(it, bag);
                    }
                }
                let mut comp_scope = Scope::new(ScopeKind::Comp);
                for g in gens {
                    if let Some(t) = g.get("target") {
                        self.collect_target_names(t, &mut comp_scope, false);
                    }
                }
                self.scopes.push(comp_scope);
                for (i, g) in gens.iter().enumerate() {
                    if i > 0 {
                        if let Some(it) = g.get("iter") {
                            self.check_expr(it, bag);
                        }
                    }
                    if let Some(ifs) = g.get("ifs").and_then(Value::as_array) {
                        for f in ifs {
                            self.check_expr(f, bag);
                        }
                    }
                }
                for key in ["elt", "key", "value"] {
                    if let Some(v) = expr.get(key) {
                        self.check_expr(v, bag);
                    }
                }
                let finished = self.scopes.pop().expect("comp scope");
                for used in &finished.used_names {
                    for outer in self.scopes.iter_mut().rev() {
                        outer.used_names.insert(used.clone());
                        if outer.bound.contains(used) {
                            break;
                        }
                    }
                }
            }
            "NamedExpr" => {
                if let Some(v) = expr.get("value") {
                    self.check_expr(v, bag);
                }
                if let Some(id) = expr
                    .get("target")
                    .and_then(|t| t.get("id"))
                    .and_then(Value::as_str)
                {
                    if let Some(enclosing) = self
                        .scopes
                        .iter_mut()
                        .rev()
                        .find(|s| s.kind != ScopeKind::Comp)
                    {
                        enclosing.bound.insert(id.to_owned());
                    }
                }
            }
            "Constant" => {}
            _ => {
                if let Some(obj) = expr.as_object() {
                    let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
                    keys.sort();
                    for k in keys {
                        if matches!(
                            k,
                            "_t" | "lineno"
                                | "col_offset"
                                | "end_lineno"
                                | "end_col_offset"
                                | "op"
                                | "ops"
                                | "attr"
                                | "id"
                        ) {
                            continue;
                        }
                        let v = &obj[k];
                        if v.is_object() && v.get("_t").is_some() {
                            self.check_expr(v, bag);
                        } else if let Some(arr) = v.as_array() {
                            for item in arr {
                                if item.is_object() && item.get("_t").is_some() {
                                    self.check_expr(item, bag);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn check_call_sig(
        &self,
        call: &Value,
        args: &[Value],
        keywords: &[Value],
        bag: &mut DiagnosticBag,
    ) {
        let Some(func_name) = call
            .get("func")
            .filter(|f| node_tag(f) == "Name")
            .and_then(|f| f.get("id"))
            .and_then(Value::as_str)
        else {
            return;
        };
        if args.iter().any(|a| node_tag(a) == "Starred")
            || keywords
                .iter()
                .any(|kw| kw.get("arg").is_none_or(Value::is_null))
        {
            return;
        }
        let Some(sig) = self.lookup_func_sig(func_name) else {
            return;
        };
        if sig.is_overloaded {
            return;
        }
        if !sig.has_vararg && args.len() > sig.pos_names.len() {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-PY-CALL-ARGS",
                "type_check",
                format!(
                    "`{func_name}` takes at most {} positional argument(s), got {}",
                    sig.pos_names.len(),
                    args.len()
                ),
                self.span(call),
                "match the parameter list of the callee definition",
            ));
            return;
        }
        let mut bound_names = BTreeSet::new();
        for (i, arg) in args.iter().enumerate() {
            if let Some(pname) = sig.pos_names.get(i) {
                bound_names.insert(pname.as_str());
                if let Some(expected) = sig.param_types.get(pname) {
                    let actual = infer_expr_type(arg);
                    if !actual.is_compatible_with(expected) {
                        bag.push_boxed(Diagnostic::user_source_with_span(
                            "E-PY-CALL-ARGS",
                            "type_check",
                            format!(
                                "argument `{pname}` of `{func_name}` has type `{}`, expected `{}`",
                                actual.display(),
                                expected.display()
                            ),
                            self.span(arg),
                            format!("pass a value compatible with `{}`", expected.display()),
                        ));
                    }
                }
            }
        }
        for kw in keywords {
            let Some(kname) = kw.get("arg").and_then(Value::as_str) else {
                continue;
            };
            let pos_idx = sig.pos_names.iter().position(|n| n == kname);
            if pos_idx.is_some_and(|idx| idx < sig.posonly_count) && !sig.has_kwarg {
                bag.push_boxed(Diagnostic::user_source_with_span(
                    "E-PY-CALL-ARGS",
                    "type_check",
                    format!("parameter `{kname}` of `{func_name}` is positional-only"),
                    self.span(kw),
                    "pass this argument positionally instead of by keyword",
                ));
                continue;
            }
            let is_known = pos_idx.is_some() || sig.kwonly_names.iter().any(|n| n == kname);
            if !is_known && !sig.has_kwarg {
                bag.push_boxed(Diagnostic::user_source_with_span(
                    "E-PY-CALL-ARGS",
                    "type_check",
                    format!("`{func_name}` got an unexpected keyword argument `{kname}`"),
                    self.span(kw),
                    "check parameter spelling against the callee definition",
                ));
                continue;
            }
            if !bound_names.insert(kname) {
                bag.push_boxed(Diagnostic::user_source_with_span(
                    "E-PY-CALL-ARGS",
                    "type_check",
                    format!("`{func_name}` got multiple values for argument `{kname}`"),
                    self.span(kw),
                    "remove the duplicate positional or keyword argument",
                ));
                continue;
            }
            if let (Some(expected), Some(val)) = (sig.param_types.get(kname), kw.get("value")) {
                let actual = infer_expr_type(val);
                if !actual.is_compatible_with(expected) {
                    bag.push_boxed(Diagnostic::user_source_with_span(
                        "E-PY-CALL-ARGS",
                        "type_check",
                        format!(
                            "argument `{kname}` of `{func_name}` has type `{}`, expected `{}`",
                            actual.display(),
                            expected.display()
                        ),
                        self.span(val),
                        format!("pass a value compatible with `{}`", expected.display()),
                    ));
                }
            }
        }
        let missing_pos =
            (0..sig.min_pos).any(|i| !bound_names.contains(sig.pos_names[i].as_str()));
        let missing_kw = sig
            .kwonly_required
            .iter()
            .any(|n| !bound_names.contains(n.as_str()));
        if missing_pos || missing_kw {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-PY-CALL-ARGS",
                "type_check",
                format!("missing required argument(s) in call to `{func_name}`"),
                self.span(call),
                "supply all required positional and keyword-only arguments",
            ));
        }
    }

    fn lookup_func_sig(&self, name: &str) -> Option<&FuncSig> {
        for (idx, scope) in self.scopes.iter().enumerate().rev() {
            if scope.kind == ScopeKind::Class && idx + 1 < self.scopes.len() {
                continue;
            }
            if let Some(sig) = scope.funcs.get(name) {
                return Some(sig);
            }
            if scope.bound.contains(name) || scope.params.contains(name) {
                return None;
            }
        }
        None
    }

    fn validate_nonlocal(&self, name: &str) -> bool {
        let Some(cur) = self.scopes.last() else {
            return false;
        };
        if cur.kind == ScopeKind::Module || cur.params.contains(name) {
            return false;
        }
        for scope in self.scopes.iter().rev().skip(1) {
            if scope.kind == ScopeKind::Function && scope.bound.contains(name) {
                return true;
            }
        }
        false
    }

    fn is_name_visible(&self, name: &str) -> bool {
        for (idx, scope) in self.scopes.iter().enumerate().rev() {
            // Python LEGB: class bodies do not enclose inner methods/functions.
            if scope.kind == ScopeKind::Class && idx + 1 < self.scopes.len() {
                continue;
            }
            if scope.bound.contains(name)
                || scope.globals.contains(name)
                || scope.nonlocals.contains(name)
                || scope.params.contains(name)
            {
                return true;
            }
        }
        self.builtins.contains(name)
    }

    fn visible_names(&self) -> BTreeSet<&str> {
        let mut out = BTreeSet::new();
        for (idx, scope) in self.scopes.iter().enumerate().rev() {
            if scope.kind == ScopeKind::Class && idx + 1 < self.scopes.len() {
                continue;
            }
            for s in &scope.bound {
                out.insert(s.as_str());
            }
            for s in &scope.params {
                out.insert(s.as_str());
            }
        }
        for s in self.builtins {
            out.insert(s.as_str());
        }
        out
    }
}

pub(crate) fn node_tag(v: &Value) -> &str {
    v.get("_t").and_then(Value::as_str).unwrap_or("")
}

fn add_type_params(tp: Option<&Value>, scope: &mut Scope) {
    if let Some(arr) = tp.and_then(Value::as_array) {
        for p in arr {
            if let Some(nm) = p.get("name").and_then(Value::as_str) {
                scope.bound.insert(nm.to_owned());
            }
        }
    }
}

fn is_type_checking_if(stmt: &Value) -> bool {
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

fn is_name_eq_main(test: &Value) -> bool {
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

fn handler_catches_zero_div(h: &Value) -> bool {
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

fn stmt_always_terminates(stmt: &Value) -> bool {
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

fn is_bool_literal(v: &Value) -> Option<bool> {
    if node_tag(v) == "Constant" && v.pointer("/value/_c").and_then(Value::as_str) == Some("bool") {
        return v.pointer("/value/v").and_then(Value::as_bool);
    }
    None
}

fn is_const_zero(v: &Value) -> bool {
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

fn is_mutable_default(v: &Value) -> bool {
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

fn is_decorated_with(stmt: &Value, target: &str) -> bool {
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

fn is_stub_body(body: &[Value]) -> bool {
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

fn body_contains_yield(body: &[Value]) -> bool {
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

fn extract_dunder_all(stmt: &Value) -> Option<Vec<String>> {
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

fn parse_type_annotation(ann: &Value) -> PyType {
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

fn infer_expr_type(expr: &Value) -> PyType {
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

#[cfg(test)]
mod tests {
    use utiny_base::diagnostic::DiagnosticLimits;
    use utiny_base::diagnostic_bag::DiagnosticBag;

    use crate::ast_bridge::{parse_allowlisted_embed_ldflags, parse_and_analyze_module};

    #[test]
    fn p1_7_embed_ldflags_rejects_smuggling_and_accepts_clean_flags() {
        let limits = DiagnosticLimits::default();
        for bad in [
            "-Wl,-rpath,/ok,--allow-shlib-undefined",
            "-Wl,-rpath=/ok,--enable-new-dtags",
            "-Wl,-rpath,-evil",
            "-Wl,-rpath,/ok=bad",
            "-L/ok,bad",
            "-L--evil",
            "-L/ok=bad",
            "-l--evil",
            "-l..",
            "-l.hidden",
            "-lfoo..bar",
            "-L/ok\x07dir",
            "-L/ok\x1bdir",
            "-Wl,-rpath,/ok\x00bad",
            "-L/ok;rm",
            "-Wl,-rpath,/ok$(id)",
            "-unknown-flag",
        ] {
            let mut bag = DiagnosticBag::new(limits);
            let res = parse_allowlisted_embed_ldflags(bad, &mut bag);
            assert!(res.is_none(), "flag `{bad}` must be rejected");
            assert!(
                bag.has_errors(),
                "flag `{bad}` must emit diagnostic on rejection"
            );
        }

        let mut bag = DiagnosticBag::new(limits);
        let good = "-L/opt/pyenv/versions/3.12.16/lib -lpython3.12 -ldl -Wl,-rpath,/opt/pyenv/versions/3.12.16/lib -lm";
        let (libs, args) =
            parse_allowlisted_embed_ldflags(good, &mut bag).expect("real flags must be accepted");
        assert!(!bag.has_errors());
        assert_eq!(libs, vec!["python3.12", "dl", "m"]);
        assert_eq!(
            args,
            vec![
                "-L/opt/pyenv/versions/3.12.16/lib",
                "-Wl,-rpath,/opt/pyenv/versions/3.12.16/lib",
            ]
        );
    }

    #[test]
    fn test_v2_w5_5d_pyast_01_empty_and_extra_imports() {
        let limits = DiagnosticLimits::default();
        let mut empty_bag = DiagnosticBag::new(limits);
        let empty = parse_and_analyze_module(&[], &[], &mut empty_bag).expect("empty module");
        assert!(empty.file_asts.is_empty());
        assert!(!empty_bag.has_errors());

        let mut ws_bag = DiagnosticBag::new(limits);
        let a = ("a.py".to_owned(), "import b\n".to_owned());
        let b = ("b.py".to_owned(), "import a\n".to_owned());
        let parsed =
            parse_and_analyze_module(std::slice::from_ref(&a), &[a.clone(), b], &mut ws_bag)
                .expect("parse with ws_extra");
        assert_eq!(parsed.file_asts.len(), 1);
        assert!(
            ws_bag.items().iter().any(|d| d.code == "E-PY-IMPORT-CYCLE"),
            "expected import cycle diagnostic via ws_extra, got {:?}",
            ws_bag.items()
        );
    }
}
