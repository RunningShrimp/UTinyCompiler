# P3.1x 证据：TEST-ABI-EXPLAIN —— --explain 覆盖 §9 全部 29 码（2026-12-08）

## 目标

SPEC-ABI-001 §9 尾部质量要求：§9 每个码在 `--explain` 中必须有正例、反例与修复建议；ExplainRegistry 覆盖率 100%（`TEST-ABI-EXPLAIN`），且 `--explain <code>` 输出与快照一致。此前注册表只覆盖 19 个已发射码，10 个 §9 规划码（`E-ABI-NOMINAL-MISMATCH`/`E-ABI-CC-MISMATCH`/`E-ABI-CC-ATTRIBUTE-MISSING`/`E-ABI-ENTRY-MISMATCH`/`E-ABI-SYMBOL-IMPLICIT`/`E-ABI-UNWIND-UNSUPPORTED`/`E-ABI-SLICE-CAP`/`W-ABI-UNSTABLE-LAYOUT`/`W-ABI-IMPLICIT-CONVERSION`/`W-ABI-DEPRECATED`)无规则。

## 测试（tests/abi_explain_matrix.rs，3 项）

1. `abi_explain_01_spec9_codes_resolve_with_examples`：冻结 29 行 `(code,category,stage)` 快照表（与 SPEC §9 一致），逐码断言 `Session::explain` 命中、`category`/`stage` 精确匹配、`summary`/`rule` 非空、`examples[0].bad`/`good` 非空、`render_human()` 含 Rule/Erroneous code/Fixed code 三段标记。
2. `abi_explain_02_rendering_is_deterministic`：同码两次返回的 `ExplainRule` 相等（PartialEq）且 `render_human()` 字节相等。
3. `abi_explain_03_cli_explain_matches_registry`：29 码的 CLI `utiny --explain <code>` stdout 与注册表 `render_human()` 字节相等；另取 `W-ABI-DEPRECATED`/`E-ABI-VERSION-MISSING`/`E-ABI-SYMBOL-COLLISION` 三码两进程双跑，stdout 字节一致。

## 红态（2026-12-08 17:52）

`cargo test --locked --test abi_explain_matrix`：**3 failed; 0 passed**。缺失清单与预期完全一致：`E-ABI-NOMINAL-MISMATCH`、`E-ABI-CC-MISMATCH`、`E-ABI-CC-ATTRIBUTE-MISSING`、`E-ABI-ENTRY-MISMATCH`、`E-ABI-SYMBOL-IMPLICIT`、`E-ABI-UNWIND-UNSUPPORTED`、`E-ABI-SLICE-CAP`、`W-ABI-UNSTABLE-LAYOUT`、`W-ABI-IMPLICIT-CONVERSION`、`W-ABI-DEPRECATED`（10 个 §9 规划码未注册）。

## 实现

- 新增 `crates/utiny-driver/src/diagnostics/abi_planned.rs`：`add_abi_planned_rules` 注册 10 条 §9 规划码的 ExplainRule（头注释标注「SPEC 规划码先行注册、发射器后续落地；发射器落地时收紧为精确示例」）。每条锚定 SPEC 小节与规则编号（如 CC-MISMATCH→5.4/ABI-CC-02、SLICE-CAP→7.2/SLICE-02、SYMBOL-IMPLICIT→6.1/6.3/ABI-SYM-05/DECISION-3、W-DEPRECATED→16 弃用窗口）。
- `crates/utiny-driver/src/diagnostics.rs`：`mod abi_planned;` 与 `abi_planned::add_abi_planned_rules(&mut reg);`（在 `abi::add_abi_rules` 之后）。
- `crates/utiny-driver/src/diagnostics/support.rs`：`default_example_for_code` 在泛型兜底臂前新增 E-ABI/W-ABI 臂，示例围绕「C 源/清单/产物违反 utiny.abi.v1 {stage} 规则」与「共享 ABI 身份、双侧签名布局一致、仅导出 C 文法符号」。
- `crates/utiny-driver/src/diagnostics/abi.rs` 保持 201 行不变（曾临时插入 10 条致 301 行、超非前端 300 行上限 TEST-LAYOUT-07/08，规则改放 abi_planned.rs 后回退）。

## 绿态（2026-12-08 17:54）

`cargo test --locked --test abi_explain_matrix`：**3 passed; 0 failed**。

## 门禁（2026-12-08 17:54–18:28，最终树）

- `cargo fmt --all -- --check`：通过（首跑报 `tests/abi_explain_matrix.rs` 三处 assert_eq 换行 diff，`cargo fmt --all` 修复后复跑通过）。
- `cargo clippy --locked --workspace --all-targets -- -D warnings`：通过（1m 35s，无告警）。
- `cargo test --locked --test crate_file_layout --test frontend_crate_layout`：2 passed + 6 passed（`abi_planned.rs` 108 行、`abi.rs` 保持 201 行，均低于非前端 300 行上限）。
- `cargo test --locked --workspace --all-targets`（后台全量，`/tmp/utiny-p31x-full.log`）：**118 结果块 / 764 passed / 0 failed / 1 ignored，EXIT:0**（较 P3.1w 基线 117 块/761 passed 新增本测试 1 块 3 项）。
- `bash scripts/self-check.sh`（`/tmp/utiny-p31x-selfcheck.log`）：**PASS，EXIT:0**（documentation and pure diagnostic-json schema checks 通过）。

## 提交

- 8aecf19 feat(abi): register all 29 SPEC section-9 codes for --explain coverage (P3.1x)（tests/abi_explain_matrix.rs、crates/utiny-driver/src/diagnostics/{diagnostics.rs,support.rs,abi_planned.rs}）
- 本文与 SPEC draft.21（§10 TEST-ABI-EXPLAIN 已实现、§16 变更记录补 draft.20 遗漏行并新增 draft.21）见 docs 提交。
