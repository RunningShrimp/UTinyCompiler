# ADR-018 · T18 证据：JSON 诊断截断/级联提示、json-compact 与 Usage/IO JSON 化

- 日期：2026-12-09
- 任务：`docs/tasks.md` T18（`OPT-05` · Wave 2，前置 T14/T16 已闭）
- 规格：SPEC-CHECK-001（AC-CHK-06 修订留痕）；`docs/detailed-design/api-contracts/diagnostic-json.schema.json` v1
- 分支：`refactor/driver-process-launcher`；Git 检查点：`feat(cli): emit structured truncation/usage json and add json-compact format`

## 落地内容

1. **N-DIAG-TRUNCATED note 行**：`--error-format=json|json-compact` 输出流末尾追加一行 schema 合法 note 诊断，message 精确串 `showing N of T total diagnostic(s) (C cascade error(s) suppressed)`，仅 `--max-errors` 触发截断或存在级联抑制时出现。实现：`crates/utiny-cli/src/render/json_fn.rs`（render_json 接收 `truncated_total`/`suppressed_cascade_count`/`compact`）。
2. **json-compact**：新格式（`render/tab_width.rs` ErrorFormat::JsonCompact），与 json 除 `rendered` 置空串外逐字段一致，Schema v1 零改动（`rendered` 本就 required string）。多错误流（compiler_cli T2 fixture）实测 **46.9% 字节降冗余**（契约断言 ≥35%）。
3. **Usage/IO JSON 化**：`ErrorFormat::{Json,JsonCompact}` 下 Usage 与 IO 错误（exit 2）输出 schema 合法 NDJSON（`E-CLI-USAGE`/`E-CLI-IO`，stage=project_input，schema 白名单字段，零 Agent 编排信封）；short/human（含默认）行为逐字节不变。45 处 Usage 构造点零侵入——`command_line.rs` 入口 `Error::report` 单点包装（`usage_json_line`）。
4. **expected/actual canonical string**：既有 `to_pure_json`→`compact_value_str` 规范化路径以 4 个新 CLI 契约测试锁定（Number/String/Bool/Null/Array/Object 全覆盖）。

## 测试与门禁（真实输出）

- 新契约 4 测（compiler_cli）：T1 截断+级联 note、T2 json-compact 等价+降冗余、T3 Usage/IO JSON 化（含 missing file 与非法参数）、T4 canonical string 5 断言；既有 json/parity 6 测同步（`count_root_diagnostics` 过滤 note 行保持"root 计数"意图）。
- 红态先行：`/tmp/t18_red.log`（T1 缺 note 行 1 failed、T2 未知格式 E001、T3 纯文本 USAGE 3 failed、T4 E0061 编译错）→ 绿态 5+3+7 passed。
- 契约验证命令原文：`cargo test --locked --workspace --test compiler_cli --test pure_compiler_cli_contract --test rustc_diagnostics_parity` → 5/3/7 passed, 0 failed。
- 全仓：`cargo test --locked --workspace --all-targets` → **896 passed / 0 failed / 1 ignored**（基线 892 + 4 新契约）；`frontend_spi_contract` json 流计数断言同步（:405 同法过滤）。
- fmt `--check` OK；`clippy --locked --workspace --all-targets -- -D warnings` 0 error；布局棘轮 TEST-LAYOUT-07 绿（`render/json_fn.rs` 74 行新文件沿用 `*_fn.rs` 惯例，`tab_width.rs` 329→278 行）。
- SPEC 同步：SPEC-CHECK-001 AC-CHK-06 格式集三→四种（dated 修订行，验收不收紧）；SPEC-NATIVE-001 usage 块同步。

## 边界说明

- `tests/rustc_diagnostics_parity.rs`、`tests/frontend_spi_contract.rs` 位于仓库根 `tests/`（任务写入边界表述为 `crates/utiny-cli/tests/`）：两处为验收命令指定套件与全仓绿态的**行为契约同步**（json 流新增 note 行后计数意图保持），非新功能越界，随 feat 提交留痕。
- `docs/tasks.md` 为多会话共享任务清单：仅追加 T18 勾选与证据行（见该文件 Git diff），他方条目不动。
