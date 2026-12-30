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

use crate::diagnostics::{ast_node_span, syntax_error_span};
use crate::{ScannedImport, normalize_slash, resolve_workspace_import};

mod checker;
mod types_scope;

use checker::FileAnalyzer;
use types_scope::is_type_checking_if;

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

pub(crate) fn node_tag(v: &Value) -> &str {
    v.get("_t").and_then(Value::as_str).unwrap_or("")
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
