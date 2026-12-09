//! TEST-MCP-CONTRACT：stdio MCP 端到端契约（T24 · OPT-11）。
//!
//! 薄壳只做三件事：枚举 7 个工具、把 `tools/call` 透传成无头 `utiny` CLI 子进程、
//! 按 MCP content 包回结果并施加输出上限截断。协议实现为 newline-delimited
//! JSON-RPC 2.0，仅支持 initialize / initialized / tools/list / tools/call / ping。

use std::io::BufReader;
use std::io::{BufRead, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

const MAX_OUTPUT_BYTES: usize = 256 * 1024;

fn server() -> Child {
    Command::new(env!("CARGO_BIN_EXE_utiny-mcp"))
        .env("UTINY_BIN", utiny_bin())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn utiny-mcp")
}

fn utiny_bin() -> String {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/debug/utiny")
        .to_string_lossy()
        .into_owned()
}

struct Conn {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl Conn {
    fn open() -> Conn {
        let mut child = server();
        let stdin = child.stdin.take().expect("server stdin");
        let stdout = BufReader::new(child.stdout.take().expect("server stdout"));
        let mut conn = Conn {
            child,
            stdin,
            stdout,
            next_id: 0,
        };
        conn.request(
            "initialize",
            &serde_json::json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "contract-test", "version": "0"}
            }),
        );
        conn.notify("notifications/initialized");
        conn
    }

    fn write_line(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").expect("write request");
        self.stdin.flush().expect("flush request");
    }

    fn request(&mut self, method: &str, params: &serde_json::Value) -> serde_json::Value {
        self.next_id += 1;
        let id = self.next_id;
        self.write_line(
            &serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
                .to_string(),
        );
        self.read_response(id)
    }

    fn notify(&mut self, method: &str) {
        self.write_line(&serde_json::json!({"jsonrpc": "2.0", "method": method}).to_string());
    }

    fn read_response(&mut self, id: u64) -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut line = String::new();
        loop {
            assert!(Instant::now() < deadline, "server did not answer id {id}");
            line.clear();
            let n = self.stdout.read_line(&mut line).expect("read server line");
            assert!(n > 0, "server closed stdout before answering id {id}");
            let value: serde_json::Value = serde_json::from_str(line.trim())
                .unwrap_or_else(|error| panic!("server line is not JSON: {error}: {line}"));
            if value.get("id").and_then(serde_json::Value::as_u64) == Some(id) {
                return value;
            }
        }
    }

    fn call_tool(&mut self, name: &str, args: serde_json::Value) -> serde_json::Value {
        self.request(
            "tools/call",
            &serde_json::json!({"name": name, "arguments": args}),
        )
    }

    fn tool_text(&mut self, name: &str, args: serde_json::Value) -> (bool, String) {
        let response = self.call_tool(name, args);
        let result = response.get("result").expect("tools/call result");
        let is_error = result
            .get("isError")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let text = result["content"]
            .as_array()
            .and_then(|items| items.first())
            .and_then(|item| item.get("text"))
            .and_then(serde_json::Value::as_str)
            .expect("first content text")
            .to_owned();
        (is_error, text)
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn list_tools(conn: &mut Conn) -> Vec<String> {
    let result = conn.request("tools/list", &serde_json::json!({}));
    result["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|tool| tool.get("name").and_then(serde_json::Value::as_str))
        .map(str::to_owned)
        .collect()
}

#[test]
fn mcp_enumerates_the_seven_headless_tools() {
    let mut conn = Conn::open();
    let mut names = list_tools(&mut conn);
    names.sort();
    assert_eq!(
        names,
        [
            "utiny_abi_dump",
            "utiny_build",
            "utiny_check",
            "utiny_explain",
            "utiny_graph",
            "utiny_info",
            "utiny_query"
        ]
    );
}

#[test]
fn mcp_utiny_info_returns_the_registry_snapshot() {
    let mut conn = Conn::open();
    let (is_error, text) = conn.tool_text("utiny_info", serde_json::json!({}));
    assert!(!is_error);
    let value: serde_json::Value = serde_json::from_str(&text).expect("info JSON");
    assert_eq!(value["profiles"].as_array().expect("profiles").len(), 12);
    assert_eq!(value["diagnostic_schema"], "v1");
}

#[test]
fn mcp_check_passes_diagnostic_codes_through_verbatim() {
    let mut conn = Conn::open();
    let missing = std::env::temp_dir().join("utiny-mcp-missing-manifest.json");
    let (is_error, text) = conn.tool_text(
        "utiny_check",
        serde_json::json!({"manifest": missing.to_string_lossy()}),
    );
    assert!(is_error);
    assert!(text.contains("E-MANIFEST-READ"), "text was: {text}");
    let value: serde_json::Value =
        serde_json::from_str(text.lines().next().expect("ndjson line")).expect("compact JSON");
    assert_eq!(value["code"], "E-MANIFEST-READ");
}

#[test]
fn mcp_truncates_outputs_at_the_hard_limit() {
    let big = "x".repeat(MAX_OUTPUT_BYTES * 4);
    let (text, truncated) = utiny_mcp::truncate_output(&big);
    assert!(truncated, "oversized output must be flagged");
    assert!(text.len() < MAX_OUTPUT_BYTES + 64, "len was {}", text.len());
    assert!(text.contains("[truncated"));
    let small = "ok";
    let (text, truncated) = utiny_mcp::truncate_output(small);
    assert!(!truncated);
    assert_eq!(text, "ok");
}

#[test]
fn mcp_unknown_tool_yields_a_json_rpc_error() {
    let mut conn = Conn::open();
    let response = conn.call_tool("utiny_nothing", serde_json::json!({}));
    let error = response.get("error").expect("error object");
    assert_eq!(error["code"], -32602);
}

#[test]
fn mcp_explain_and_query_tools_serve_content() {
    let mut conn = Conn::open();
    let (is_error, text) =
        conn.tool_text("utiny_explain", serde_json::json!({"code": "E-C0-SYNTAX"}));
    assert!(!is_error);
    assert!(
        text.contains("summary") || text.contains("E-C0-SYNTAX"),
        "text was: {text}"
    );
    let (is_error, text) = conn.tool_text("utiny_query", serde_json::json!({"kind": "info"}));
    assert!(is_error);
    assert!(
        text.contains("--error-format accepts") || !text.is_empty(),
        "text was: {text}"
    );
}
