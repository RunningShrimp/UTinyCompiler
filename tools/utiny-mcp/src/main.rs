//! utiny-mcp · stdio MCP 薄壳（T24 · OPT-11）。
//!
//! 零侵入：独立 workspace、仅依赖 serde_json，通过子进程调用无头 `utiny` CLI；
//! 协议为 newline-delimited JSON-RPC 2.0（initialize / initialized / tools/list /
//! tools/call / ping），不实现任何编排语义（AGENTS.md R3）。

use std::io::{BufRead, Write};
use std::process::Command;

use utiny_mcp::truncate_output;

fn main() {
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let request: serde_json::Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let id = request.get("id").cloned();
        let method = request
            .get("method")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let params = request
            .get("params")
            .cloned()
            .unwrap_or(serde_json::json!({}));
        let response = match (id, method.as_str()) {
            (Some(id), "initialize") => serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {
                        "name": "utiny-mcp",
                        "version": env!("CARGO_PKG_VERSION"),
                        "title": "UTinyCompiler headless CLI bridge"
                    }
                }
            }),
            (Some(id), "ping") => serde_json::json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            (Some(id), "tools/list") => serde_json::json!({
                "jsonrpc": "2.0", "id": id, "result": {"tools": tool_definitions()}
            }),
            (Some(id), "tools/call") => match call_tool(&params) {
                Ok(result) => serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err(code) => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": code, "message": tool_error_message(code)}
                }),
            },
            (Some(id), _) => serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": format!("method not found: {method}")}
            }),
            (None, _) => continue, // notification：无需应答
        };
        println!("{response}");
        let _ = std::io::stdout().flush();
    }
}

fn tool_error_message(code: i64) -> &'static str {
    match code {
        -32602 => "unknown tool or invalid arguments",
        _ => "method not found",
    }
}

/// 7 个无头工具：名称、一句话描述与输入 schema（对齐 llms-full.txt 的子命令面）。
fn tool_definitions() -> serde_json::Value {
    let schema_project = serde_json::json!({
        "type": "object",
        "properties": {
            "manifest": {"type": "string", "description": "path to the utiny manifest JSON"},
            "project_root": {"type": "string", "description": "working directory for the CLI"},
            "args": {"type": "array", "items": {"type": "string"},
                     "description": "extra CLI flags passed through verbatim"}
        }
    });
    let project = || schema_project.clone();
    serde_json::json!([
        {"name": "utiny_info", "description": "read-only capability registry: profiles, target triples, backends, emit forms, schema version",
         "inputSchema": {"type": "object", "properties": {}}},
        {"name": "utiny_check", "description": "type-check a project and emit json-compact diagnostics; read-only",
         "inputSchema": project()},
        {"name": "utiny_build", "description": "compile a project to the configured emit target",
         "inputSchema": project()},
        {"name": "utiny_query", "description": "read-only semantic query: symbols | refs | calls | impact over a compiled project",
         "inputSchema": {"type": "object", "properties": {
             "kind": {"type": "string", "enum": ["symbols", "refs", "calls", "impact"]},
             "name": {"type": "string"}, "limit": {"type": "integer", "minimum": 1},
             "manifest": {"type": "string"}, "project_root": {"type": "string"},
             "args": {"type": "array", "items": {"type": "string"}}},
             "required": ["kind"]}},
        {"name": "utiny_graph", "description": "dependency graph of a project in JSON",
         "inputSchema": project()},
        {"name": "utiny_explain", "description": "explain one diagnostic code (summary, rule, good/bad examples)",
         "inputSchema": {"type": "object", "properties": {"code": {"type": "string"}},
                         "required": ["code"]}},
        {"name": "utiny_abi_dump", "description": "dump the utiny.abi.v1 manifest of a compiled project",
         "inputSchema": project()}
    ])
}

/// `tools/call` → 无头 CLI 子进程；stdout（缺省回退 stderr）经截断后包成 MCP content。
fn call_tool(params: &serde_json::Value) -> Result<serde_json::Value, i64> {
    let name = params
        .get("name")
        .and_then(serde_json::Value::as_str)
        .ok_or(-32602)?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let mut argv: Vec<String> = match name {
        "utiny_info" => vec!["info".into(), "--format".into(), "json".into()],
        "utiny_explain" => vec![
            "--explain".into(),
            args.get("code")
                .and_then(serde_json::Value::as_str)
                .ok_or(-32602)?
                .to_owned(),
        ],
        "utiny_check" => vec![
            "check".into(),
            "--error-format".into(),
            "json-compact".into(),
        ],
        "utiny_build" => vec!["build".into()],
        "utiny_graph" => vec!["graph".into(), "--format".into(), "json".into()],
        "utiny_abi_dump" => vec!["abi".into(), "dump".into()],
        "utiny_query" => {
            let kind = args
                .get("kind")
                .and_then(serde_json::Value::as_str)
                .ok_or(-32602)?;
            let mut argv = vec!["query".to_owned(), kind.to_owned()];
            if let Some(target) = args.get("name").and_then(serde_json::Value::as_str) {
                argv.push("--name".into());
                argv.push(target.to_owned());
            }
            if let Some(limit) = args.get("limit").and_then(serde_json::Value::as_u64) {
                argv.push("--limit".into());
                argv.push(limit.to_string());
            }
            argv.push("--error-format".into());
            argv.push("json-compact".into());
            argv
        }
        _ => return Err(-32602),
    };
    if let Some(manifest) = args.get("manifest").and_then(serde_json::Value::as_str) {
        argv.push("--manifest".into());
        argv.push(manifest.to_owned());
    }
    if let Some(extra) = args.get("args").and_then(serde_json::Value::as_array) {
        for value in extra {
            argv.push(value.as_str().ok_or(-32602)?.to_owned());
        }
    }

    let mut command = Command::new(resolve_utiny_bin());
    command.args(&argv);
    if let Some(root) = args.get("project_root").and_then(serde_json::Value::as_str) {
        command.current_dir(root);
    }
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("cannot spawn utiny (set UTINY_BIN): {error}"));
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&output.stderr).into_owned();
    }
    let (text, _truncated) = truncate_output(&text);
    Ok(serde_json::json!({
        "content": [{"type": "text", "text": text}],
        "isError": !output.status.success()
    }))
}

/// 定位无头 CLI：`$UTINY_BIN` > `$PATH` 中的 `utiny` > 仓库 `target/debug/utiny`。
fn resolve_utiny_bin() -> String {
    if let Some(path) = std::env::var_os("UTINY_BIN") {
        return path.to_string_lossy().into_owned();
    }
    "utiny".to_owned()
}
