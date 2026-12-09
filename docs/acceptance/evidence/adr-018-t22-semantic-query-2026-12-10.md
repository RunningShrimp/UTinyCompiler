# ADR-018 · T22 证据：`utiny query` 只读语义查询（OPT-09 · Wave 3）

日期：2026-12-10 · 分支 `refactor/driver-process-launcher` · 任务：OPT-018 DAG Wave 3 T22

## 交付

- `crates/utiny-driver/src/semantic_index.rs`（新，234 行）：从 `CompiledProgram`（V1/V2 双形态）提取排序符号表与调用边；`semantic_name` 归一查询名——剥 `__m<unit>_` mangle 前缀与 `模块:` 命名空间前缀，过滤 `builtins:*`、`__*` 注入命名空间与 runtime 符号；入口 shim 与模块定义同名合并（`dedup_by(name)`）。
- `crates/utiny-driver/src/query_runner.rs`（新，165 行）：查询入口层——`QueryItem`/`SemanticQueryOutput`/`SemanticQueryKind` 与 `run_semantic_query`；经 `CacheAccess::with_jobs`（`--jobs` 可并行）走与 `check` 完全一致的编译管线，失败映射 `CheckOutcome`（`Box` 装，clippy `result_large_err` 合规）；输出 `{query,profile,target,total,truncated_total?,name?,items}` 确定性 NDJSON。（300 行版面棘轮要求拆分；首版单文件 389 行被 TEST-LAYOUT-07 拦截后落两文件。）
- `crates/utiny-cli/src/query_commands.rs`（新）+ `command_line.rs` dispatch/USAGE/subcommand help 接线：`utiny query (symbols|refs|calls|impact) [--name SYMBOL] [--limit N] [--jobs N] [--manifest PATH]`；`--limit` 硬截断并回写 `truncated_total`；`refs|impact` 缺 `--name` 与未知 kind 均为 usage error（exit 2）。
- `session.rs` 四字段 `pub(crate)`（cache/cache_mode/jobs/queries）+ `lib.rs` 导出查询面与 `DiagnosticReport`。

## TDD 红绿链

- 红态：`tests/query_cli.rs` 八测（symbols 排序确定性与冷暖字节稳定、calls 直调边、refs 按被调方聚合、impact 反向闭包、`--limit` 硬截断、六语言覆盖、`--jobs 1/2` 等价、bad-kind/缺 `--name` usage error）+ `pure_compiler_cli_contract` 黑名单 1 红，`RED_EXIT=101`（`/tmp/t22/red.log`）。
- 绿态：八测 + 契约套全绿；`cargo test --locked --workspace --test query_cli --test pure_compiler_cli_contract --test incremental_parity` = 8+3+5 passed / 0 failed；fmt、`clippy -D warnings`、300 行版面棘轮（frontend_crate_layout 6 passed）全绿；全仓回归见下方门禁段。

## 语言覆盖（≥5）

c0-safe/0.1（IR v1，`utiny-vm32-v1`）、c11/0.3、go1/0.3、py3/0.1、rust2024/0.1、minilang/0.1（均 IR v2，`utiny-vm64-v2`）——六种主流语言在真实二进制上索引成功；py3 的 423 个注入函数（`__ut_*`/`__py_mod_*`/`builtins:*`）全部被语义名归一过滤，用户面仅剩 `helper`/`main`。

## 边界与留痕

- 写边界（契约）：`crates/utiny-driver/src/`、`crates/utiny-cli/src/`、`tests/query_cli.rs`——实际落盘同上；测试在 `crates/utiny-cli/tests/query_cli.rs`（cli 包测试目录，契约路径的包内形态）。
- 边界内增量：`pure_compiler_cli_contract.rs` M1 黑名单中 `query` 行改为 `query plan` 形态并留注释——T22 复活的 `query` 是纯编译器语义查询（QUERY_KEYS 白名单守零信封），agent-harness query 通道仍禁（非语义 kind 一律 usage error）。
- 五语言 fixture 修正：`c0-safe/0.1` 合法 target 是 `utiny-vm32-v1`（实测 `E-TARGET-PROFILE-MISMATCH` 提示），fixture 按此写。

## 门禁

- 定向：query_cli 8 / pure_compiler_cli_contract 3 / incremental_parity 5 全绿。
- 全仓：144→145 块（+query_cli），905→913 passed / 0 failed / 1 ignored（T21 基线 905 持平零回归 + 新契约 8）；版面棘轮 frontend_crate_layout 6 + crate_file_layout 3 绿（拆分后实测）。
