# 证据 · OPT-05 Wave 2 · T19 只读能力自省与 E-ABI 解释覆盖（2026-12-09/10）

任务：`docs/tasks.md` T19；契约：`docs/design/post-adr-018-ai-optimization-dag.md` L151-156。
分支：`refactor/driver-process-launcher`；前置：T14（aace9c4 前 T14+T16 c5794ad/7c9739c）、T18（cda0c16 + 450c298）。

## 红态（先于实现）

- `crates/utiny-cli/tests/compiler_cli.rs` 新增 4 测全红：`t19_info_json_is_deterministic_capability_snapshot`、`t19_info_default_form_succeeds_readonly`、`t19_explain_subcommand_matches_flag_form`、`t19_subcommand_help_is_concise`（子命令形态报 unknown command）；`tests/abi_header_cli.rs` 重写 `test_abi_header_cli_04_defaults_to_stdout_without_out` 红（旧 04 钉死「缺 --out 报错」，按 T19 契约作废重写并在测试注释留痕 superseded-by-T19）。红态退出码 1。
- 存量同套全绿（红态隔离验证）：compiler_cli 5 passed、abi_dump_cli 4 passed、abi_header_cli 05 ok。

## 实现（6 处编辑 + 2 新文件）

- `crates/utiny-driver/src/lib.rs:23`：`pub use utiny_core::abi::SUPPORTED_TARGET_TRIPLES;` —— utiny-cli 依赖面只有 serde_json/utiny-backend/utiny-driver，triples 数据在 utiny-core；经 driver 一行再导出供给 CLI，避免给 utiny-cli 增加新依赖（R5 零新依赖）。此为任务写入边界外的一行再导出，特此留痕。
- `crates/utiny-cli/src/info_commands.rs`（新，46 行）：`cmd_info` 只读聚合 `RegisteredFrontends::builtin().profiles()`（12）、`utiny_driver::SUPPORTED_TARGET_TRIPLES`（3）、`BackendRegistry::builtin().backends()`（llvm-ir、c11-emit）、emit 形态 6 种（exe/obj/staticlib/cdylib/llvm-ir/c11）与 `diagnostic_schema: "v1"`；`--format json` 为 `serde_json::json!` 确定性键序 pretty 输出，未知格式报 `Usage`，缺省人读五行。
- `crates/utiny-cli/src/command_line.rs`：dispatch 增 `explain`/`info` 子命令臂；子命令级 `--help`（`<sub> --help`）打印简要帮助后 0 退出（`subcommand_help_fn.rs` 新文件，为满足 300 行版面棘轮从 command_line.rs 抽出）。
- `crates/utiny-cli/src/abi_commands.rs`：`abi header` 的 `--out` 改可选，缺省把头文件写 stdout（与 `abi dump` 同形态；io 失败 → `Error::Io`）。
- `crates/utiny-cli/src/run_commands.rs`：`cmd_explain` 零改动——`value_after` 的取值机制使旗标形态（`--explain CODE`）与子命令形态（`explain CODE`）天然同路径。
- USAGE 文案同步（abi header `[--out PATH]`、explain/info 两行）。

## 绿态与门禁（真实输出）

- 契约验证命令（tasks.md 原文）exit 0：`cargo test --locked --workspace --test compiler_cli --test abi_header_cli --test abi_dump_cli --test rustc_diagnostics_parity` → 9 + 5 + 4 + 7 passed, 0 failed（含 4 个 t19_*、翻转后 04）。
- `cargo fmt --all -- --check` OK；`cargo clippy --locked --workspace --all-targets -- -D warnings` OK；300 行版面棘轮（`frontend_crate_layout` 等 6 测）passed。
- 全仓：`cargo test --locked --workspace --all-targets` → 143 blocks, 900 passed, 0 failed, 1 ignored（基线 896 + T19 新契约 4）。日志留存 /tmp/utiny-t19-full.log。

## 黑盒冒烟（真实二进制）

- `utiny info --format json` 两次运行 shasum 相同：`77ba961597240c24925a89346068f7f57d2d2e8b7a69e5e4dded8baf1f728e46`；12 profiles（c0-safe/0.1 … rust2024/0.1）、3 triples、backends [c11-emit, llvm-ir]、emit_forms 6、schema v1。
- `diff <(utiny explain E-C0-SYNTAX) <(utiny --explain E-C0-SYNTAX)` 为空（子命令与旗标形态逐字节相同）。
- `E-ABI-*` 解释覆盖：`tests/abi_explain_matrix.rs::TEST-ABI-EXPLAIN` 冻结 26 E-ABI + 3 W-ABI 全表断言非空 summary/rule/examples 且 CLI 渲染等价（既有绿，T19 未触）；纯编译器错误码解释覆盖由 `rustc_diagnostics_parity::test_cli_explain_pure_compiler_codes_and_unknown` 锁定。

## 规格修订留痕

- `docs/specs/SPEC-ABI-001-utiny-abi-v1.md` L483 后追加修订段（2026-12-09，OPT-05 T19）：`abi header --out PATH` 改可选 `[--out PATH]`，缺省 stdout，原「缺 --out 报错」作废以本条为准；TEST-ABI-HEADER-04 断言 stdout 与文件形态字节相同。

## 边界与未做

- 未改 `crates/utiny-core/src/diagnostic_explain.rs`（数据源现成，无需新增规则）。
- 证据采样期间一次临时 manifest 误配（target:"native"）触发 E-TARGET-UNSUPPORTED 为预期诊断行为，非缺陷；头文件 stdout 路径以 `abi_header_cli` 测试为准。
