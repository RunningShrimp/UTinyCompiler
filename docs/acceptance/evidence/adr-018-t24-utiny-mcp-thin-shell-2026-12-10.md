# ADR-018 · T24 证据：`tools/utiny-mcp/` 零侵入薄壳 MCP Server（OPT-11 · Wave 4）

日期：2026-12-10 · 分支 `refactor/driver-process-launcher` · 任务：OPT-018 DAG Wave 4 T24

## 交付

- `tools/utiny-mcp/Cargo.toml`：独立 workspace（包内空 `[workspace]` 表），唯一依赖 `serde_json = "1"`；`Cargo.lock` 独立生成于本目录，与根 workspace 锁文件互不沾染。
- `tools/utiny-mcp/src/main.rs`（约 230 行）：newline-delimited JSON-RPC 2.0 stdio 服务——`initialize`（protocolVersion 2025-06-18 + tools 能力）、`tools/list`（7 工具定义：utiny_info / utiny_check / utiny_build / utiny_query / utiny_graph / utiny_explain / utiny_abi_dump，含 inputSchema）、`tools/call`（翻译为无头 CLI 子进程；check/query 默认 `--error-format json-compact`；stdout 空则回退 stderr；exit 非零 → `isError: true`，错误码原样透传）、`ping`、未知方法 `-32601`、未知工具/参数 `-32602`。
- `tools/utiny-mcp/src/lib.rs`：`truncate_output`（256 KiB 硬截断 + `[truncated N bytes]` 标记，char-boundary 安全）与 `MAX_OUTPUT_BYTES`。
- `tools/utiny-mcp/tests/contract.rs`（约 210 行）：端到端契约 6 测——7 工具枚举集合断言、`utiny_info` 注册表快照（12 profile / schema v1）、`utiny_check` 错误码透传（缺 manifest → `E-MANIFEST-READ` NDJSON）、截断上限单测（4×256KiB → 标记 + 受控长度）、未知工具 `-32602`、explain/query 内容透传。
- `tools/utiny-mcp/README.md`：边界与锁文件隔离声明、CLI 定位顺序（`$UTINY_BIN` > `$PATH` > 仓库 `target/debug/utiny`）、运行与测试命令。

## 零侵扰断言（验收标准 1）

- `git diff --exit-code -- Cargo.toml Cargo.lock` → **ROOT-CLEAN**（核心 workspace 零改动）。
- 根 `cargo test --locked --workspace --test pure_compiler_cli_contract` → 3 passed / 0 failed（验收标准 2 的 CLI 侧回归）。
- 薄壳 `cargo fmt -- --check` 与 `cargo clippy --locked --all-targets -- -D warnings` 绿；薄壳契约 `cargo test` 6 passed / 0 failed。

## TDD 红绿链

- 红态：先落 Cargo.toml + lib.rs（截断函数）+ contract.rs 6 测，`cargo test` → 6 failed（server 未实现：工具枚举为空、initialize 挂起等）。
- 绿态：main.rs 全量 JSON-RPC 骨架 + 工具透传落盘后 6 passed / 0 failed。
- 过程修复：`ChildStdout` 无 `BufRead`（包 `BufReader`）；`tools/list` 响应取值漏 `.result` 层；截断断言上限改为 `MAX_OUTPUT_BYTES + 64`（实现语义为「保留上限字节 + 追加标记」）。

## 边界留痕

- 写边界严格限于 `tools/utiny-mcp/`（契约边界）；`docs/tasks.md` 勾选与证据文档按任务收尾惯例落 `docs/`。
- 薄壳不解析、不编排 CLI 语义：所有 `args` 数组原样透传给子进程 argv（无 shell 拼接），manifest / project_root 为独立字段。
- 根 Rust 工具链 `rustc 1.99.1`；薄壳 edition 2024 与根一致。
