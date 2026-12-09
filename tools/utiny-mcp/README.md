# utiny-mcp · UTinyCompiler 的零侵入薄壳 MCP Server

以 stdio MCP（newline-delimited JSON-RPC 2.0）封装无头 `utiny` CLI，供 Claude Code /
Cursor 等主流 Agent 客户端开箱即用。**不承载任何编译逻辑，也不承载任何编排协议**
（AGENTS.md R3）：`tools/call` 一律翻译成一次无头 CLI 子进程调用（check / query 默认
`--error-format json-compact`），stdout 回包经 256 KiB 硬截断后以 MCP text content
透传，错误码原样透传（`isError: true`）。

## 边界与锁文件隔离（T24 · AGENTS.md R5）

- 本目录是**独立 Cargo workspace**（`Cargo.toml` 内含空 `[workspace]` 表），仓库根
  workspace 不收纳本目录；根 `Cargo.toml` / `Cargo.lock` 保持零改动。
- 唯一第三方依赖为 `serde_json`，其解析结果只写入本目录的 `Cargo.lock`。
- 定位无头 CLI：`$UTINY_BIN` > `$PATH` 中的 `utiny` > 仓库 `target/debug/utiny`
  （先在仓库根 `cargo build` 一次即可）。

## 工具面（7 个）

`utiny_info` · `utiny_check` · `utiny_build` · `utiny_query`（symbols/refs/calls/impact，
支持 `--name` / `--limit`）· `utiny_graph` · `utiny_explain` · `utiny_abi_dump`。

## 运行

```sh
cargo build            # 在本目录（独立 workspace）
./target/debug/utiny-mcp   # stdio：每行一个 JSON-RPC 请求
```

## 测试

```sh
cargo test             # tests/contract.rs：7 工具枚举、注册表快照、错误码透传、
                       # 输出硬截断、未知工具 -32602、explain/query 内容透传
```
