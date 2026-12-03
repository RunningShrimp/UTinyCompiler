<!-- SuperProject template v0.1.0 -->
# [DEPRECATED 2026-12-03] SPEC-HARNESS-001：两语言确定性 Harness 闭环

| 字段 | 值 |
|---|---|
| 需求 ID | P0-HARNESS |
| 状态 | G2 已确认，2026-12-01 |
| 验收人 | 产品负责人和 Harness 维护者 |
| 来源 | docs/product/prd/diagnostics-and-verify.md、docs/product/metrics-tree.md |
| OMTM | 两语言确定性闭环通过率 |

## EARS

- AC-HARNESS-01：WHEN C0 脚本从能力查询开始执行，THEN SHALL 完成诊断、修复、复编、运行或验证和快照证据核对。
- AC-HARNESS-02：WHEN Go0 脚本从能力查询开始执行，THEN SHALL 完成同一闭环并覆盖跨文件范围和类型诊断。
- AC-HARNESS-03：WHEN 任一脚本中出现失败检查、旧快照或未执行必需项，THEN 脚本 SHALL 失败并保留可追溯结果。
- AC-HARNESS-04：WHEN 两条脚本均完成，THEN OMTM SHALL 为 2/2。

## Given-When-Then

### HARNESS-01 C0

- Given 固定 C0 多文件项目和确定性脚本
- When 按能力、检查、修复、build/run/verify 顺序执行
- Then 所有隐藏断言通过

### HARNESS-02 Go0

- Given 固定 Go0 多文件项目和布尔实参类型错误
- When 修复后重新检查并验证
- Then 诊断范围、期望/实际和函数结果符合脚本断言

## 五层规格

- 战略层：OMTM 的分子由两条脚本构成。
- 范围层：C0、Go0 各一条确定性闭环。不承诺模型 A/B 试验结果。
- 结构层：discover → inspect → diagnose → edit externally → rebuild → verify。
- 框架层：固定 fixture、脚本、参数、隐藏断言和报告格式。
- 表现层：N/A（脚本和 JSON，无 UI）。

## 验收与追溯

验证命令：cargo test --locked --workspace --all-targets。发布门为 Compiler oracle 和 Harness contract。

## 0.4 修订草案（待人工批准，2026-12-03）

- 保留 C0/Go0 双语言 OMTM 2/2 与既有双发布门（`compiler_oracle`、`harness`）零回归。
- 面向外部 Harness Engine 与 Loop Engine 的无落盘内存 `overlay` 预检、跨迭代 `loop_delta` 进展与震荡检测、根因拓扑 `action_plan`、输出预算裁剪及可选 `utiny.events.v1` JSONL 事件流由 [SPEC-LOOP-001](./SPEC-LOOP-001.md) 与 [ADR-013](../design/adr/ADR-013-overlay-loop-delta-action-plan-and-jsonl-events.md) 定义，并以独立 `loop_engine_contract` 与 `frontend_spi_contract` 套件验收。
