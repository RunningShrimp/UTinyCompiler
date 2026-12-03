<!-- SuperProject template v0.1.0 -->
# [DEPRECATED 2026-12-03] SPEC-LOOP-001：Harness Engine 与 Loop Engine 原生闭环协议

| 字段 | 值 |
|---|---|
| 需求 ID | P4-LOOP（M0–M4） |
| 状态 | M0 已批准（2026-12-03） |
| 验收人 | 用户、编译器架构师与 Harness 维护者 |
| 来源 | 0.4 平台化升级需求、`SPEC-HARNESS-001`、`ADR-013` |
| OMTM | 两语言确定性闭环通过率（2/2 零回归）+ `loop_engine_contract` 门 |
| 技术约束 | 绝不写盘修改源码、绝不内置 LLM 推理、兼容 `utiny.response.v1`、`utiny.events.v1` JSONL 确定性 |

## EARS

- **AC-LOOP-01（无落盘内存 Overlay 预检）**：WHEN 调用 `check --overlay PATH_OR_JSON`、`suggest-verify --manifest PATH --overlay PATH_OR_JSON` 或 Driver `Request::CheckOverlay` / `Request::SuggestVerify`，THEN 编译器 SHALL 在纯内存中校验前置条件并应用候选编辑，生成与落盘后完全等价的 `hypothetical_snapshot_id`，返回基线与假设快照的诊断对比 `overlay_result`（含 `safe_to_apply` 与 `disk_modified: false`），且**严禁对任何磁盘源文件执行写入**。
- **AC-LOOP-02（严格前置条件与过期补丁拒绝）**：WHEN `OverlayInput` 的 `base_snapshot_id` 与当前快照不符、任意编辑的 `original_digest` 与目标字节切片摘要不符、路径越界或字节范围非法/重叠，THEN 编译器 SHALL 确定性拒绝该 Overlay 并返回对应错误码（`E-OVERLAY-STALE`、`E-OVERLAY-DIGEST-MISMATCH`、`E-OVERLAY-PATH`、`E-OVERLAY-INVALID-RANGE`、`E-OVERLAY-FORMAT`），不得产生静默降级或部分应用。
- **AC-LOOP-03（跨迭代进展与震荡检测 `loop_delta`）**：WHEN 调用方通过 `--prev-snapshot`、`--history PATH_OR_JSON` 或 Driver `LoopHistory` 提供历史迭代记录（快照 ID 与诊断指纹集合），THEN 编译器 SHALL 确定性计算 `resolved`、`persisted`、`regressed`、`progress_score`、`loop_status`（`converged` / `progressing` / `stagnating` / `oscillating` / `blocked_unsupported`）与 `stop_signal`（`continue` / `done_converged` / `halt_oscillation` / `halt_stagnation` / `halt_blocked_unsupported`）。
- **AC-LOOP-04（震荡循环精确拦截）**：WHEN 当前非空诊断指纹集或 `snapshot_id` 重复出现在更早的非相邻历史迭代中（如 `iter1 -> iter2 -> iter3 == iter1`），THEN 编译器 SHALL 确定性返回 `loop_status: "oscillating"`、`stop_signal: "halt_oscillation"`、`repeated_iteration_index`、`oscillating_fingerprints` 及对应 `oscillating_explain_ids`。
- **AC-LOOP-05（根因拓扑有序 `action_plan`）**：WHEN 检查产生一条或多条诊断，THEN 编译器 SHALL 结合依赖分析图拓扑序与错误阶段生成确定性排序的 `action_plan`，每项包含 `priority`、`target_fingerprint`、`code`、`stage`、`module_id`、`blocked_downstream_modules`、`estimated_unlock_count`、`recommended_action`（`apply_suggestion` / `inspect_symbol` / `explain_rule` / `query_graph` / `run_verify`）与 `rationale`。
- **AC-LOOP-06（输出预算裁剪）**：WHEN 调用方指定 `--max-diagnostics N` 或 `--max-response-bytes N`（或对应 `Session` 配置），THEN 编译器 SHALL 按根因优先级确定性裁剪响应至预算内，保证输出仍为合法 `utiny.response.v1` JSON，并在 `truncation` 中诚实报告 `truncated: true`、`total_count`、`returned_count` 与 `truncated_reason`。
- **AC-LOOP-07（可选确定性 JSONL 事件流 `utiny.events.v1`）**：WHEN 调用方显式传入 `--format jsonl`，THEN CLI SHALL 按确定性阶段顺序每行输出一条 `utiny.events.v1` JSON 事件（`snapshot_captured` → `graph_ready` → `unit_compiled` → `diagnostic` → `summary`），每条携带单调递增 `seq`；任意 `--jobs N` 与 `--jobs 1` 的 JSONL 输出 MUST 逐字节一致；未指定 `--format jsonl` 时既有 `--format json` 单响应协议零变化。

## Given-When-Then

### LOOP-01：内存 Overlay 试探预检与零写盘
- Given 含 2 处类型错误的 `go1/0.3` 项目与来自第 1 条诊断 `suggestions[0]` 的 `OverlayInput`
- When 调用 `utiny --format json check --manifest project.json --overlay patch.json`
- Then 返回 `overlay_result.disk_modified == false`、`overlay_result.safe_to_apply == true`、`overlay_result.delta.resolved_count == 1`、`overlay_result.delta.persisted_count == 1`、`overlay_result.delta.regressed_count == 0`、`loop_status == "progressing"`
- And 磁盘上源文件字节与修改时间保持未变。

### LOOP-02：篡改 `original_digest` 拒绝
- Given 将 `OverlayEdit.original_digest` 修改为错误 SHA-256
- When 调用 `check --overlay`
- Then 确定性返回 `E-OVERLAY-DIGEST-MISMATCH`，状态为 `failed`/`error` 且无假设产物。

### LOOP-03：三轮来回改动的震荡检测
- Given 迭代 1 产生指纹集 `S1`，迭代 2 产生 `S2`，迭代 3 回到 `S1`
- When 携带迭代 1、2 历史执行迭代 3 检查
- Then 返回 `loop_delta.loop_status == "oscillating"`、`loop_delta.stop_signal == "halt_oscillation"` 与 `repeated_iteration_index == 0`。

### LOOP-04：JSONL 事件流并行一致
- Given 多模块项目在 `--format jsonl` 下分别以 `--jobs 1` 与 `--jobs 4` 运行 `check`
- Then 两次 stdout 逐字节完全一致，且每行均符合 `events-v1.schema.json`。

## 五层规格

- 战略层：让外部 Harness Engine / Loop Engine 在无盘副作用、防震荡、有预算约束的前提下高效完成“定位 → 试探 → 决策 → 复验”闭环。
- 范围层：内存 `overlay`、`suggest-verify`、`loop_delta`、`action_plan`、响应字节/条数预算裁剪、`utiny.events.v1` JSONL 事件流；不做磁盘自动改写、LLM 调度、多 Agent 状态持久化服务或网络 RPC。
- 结构层：`ProjectInput + OverlayInput + LoopHistory -> OverlayValidator -> InMemorySnapshot -> Parallel/Frontend Analysis -> LoopDelta + ActionPlan + BudgetTrimmer -> Response v1 / Events v1 JSONL`。
- 框架层：全部字段作为可选增量扩展写入 `utiny.response.v1`；新增独立 `events-v1.schema.json`。
- 表现层：N/A（CLI JSON / JSONL 与 Rust 库 API）。

## 验收与追溯

- 验证命令：`cargo test --locked --workspace --test loop_engine_contract`、`cargo test --locked --workspace --test harness`、`cargo test --locked --workspace --test protocol`。
- 验收测试 ID：`TEST-LOOP-OVERLAY-01`、`TEST-LOOP-OVERLAY-STALE-01`、`TEST-LOOP-DELTA-01`、`TEST-LOOP-OSCILLATION-01`、`TEST-LOOP-ACTION-PLAN-01`、`TEST-LOOP-BUDGET-01`、`TEST-LOOP-JSONL-PARITY-01`。
