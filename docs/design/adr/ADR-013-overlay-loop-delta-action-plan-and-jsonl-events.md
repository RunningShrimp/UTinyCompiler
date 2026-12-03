# [DEPRECATED 2026-12-03] ADR-013：无落盘内存 Overlay 预检、跨迭代 `loop_delta` 震荡状态机、根因 `action_plan` 与 JSONL 事件流（已被 ADR-015 取代）

- 状态：M0 已批准（2026-12-03）
- 日期：2026-12-03
- 关联规格：`SPEC-LOOP-001`、`SPEC-HARNESS-001`、`SPEC-GRAPH-001`

## 背景与问题

外部 Harness Engine 与自主修复 Loop Engine 在接入 `UTinyCompiler` 时面临 4 类高频痛点：
1. 每次验证候选补丁都必须真实改写磁盘源码并手动回滚，存在脏状态风险；
2. 编译器无法告诉 Loop Engine 本轮修复相较上一轮消除了哪些错误、引入了哪些回归，更无法检测 `A -> B -> A` 震荡死循环；
3. 当存在多个跨模块错误时，缺乏结合依赖拓扑序的修复优先级队列；
4. 大项目产生大量诊断时可能撑爆 Agent 上下文窗口，且缺少结构化阶段流式可观测事件。

本设计严守宪法 C3：**编译器只提供确定性预检、状态判据与行动建议，绝不写盘修改源码，也不内置 LLM 推理调度**。

## 决策与冻结公共接口（M0 共享契约）

### 1. 内存 Overlay 与 `suggest-verify`（`crates/utiny-driver/src/overlay.rs`）

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayEdit {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub original_digest: String, // "sha256:<64-hex>"
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayInput {
    pub base_snapshot_id: String,
    pub edits: Vec<OverlayEdit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_applicability: Option<utiny_core::diagnostic::Applicability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayResult {
    pub base_snapshot_id: String,
    pub hypothetical_snapshot_id: String,
    pub applied_edit_count: usize,
    pub safe_to_apply: bool,
    pub disk_modified: bool, // 恒为 false
    pub baseline_error_count: usize,
    pub hypothetical_error_count: usize,
    pub delta: LoopDelta,
}
```
- **确定性前置校验错误码**：
  - `E-OVERLAY-FORMAT`：Overlay JSON 格式错误或 `edits` 为空；
  - `E-OVERLAY-STALE`：`base_snapshot_id != current_snapshot.id`；
  - `E-OVERLAY-PATH`：编辑文件路径非法或不在当前快照源文件/头文件集合中；
  - `E-OVERLAY-INVALID-RANGE`：`start > end`、越界、非 UTF-8 字符边界或同文件多编辑区间重叠；
  - `E-OVERLAY-DIGEST-MISMATCH`：`digest_bytes(&bytes[start..end]) != edit.original_digest`。
- **假设快照等价性**：内存应用编辑后，按与 `Snapshot::from_files` / `WorkspaceSnapshot` 完全一致的规范哈希算法计算 `hypothetical_snapshot_id`，确保“落盘后再 `check` 得到的 `snapshot_id` == 预检返回的 `hypothetical_snapshot_id`”。

### 2. 跨迭代收敛与震荡检测状态机（`crates/utiny-driver/src/loop_engine.rs`）

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopIterationRecord {
    pub snapshot_id: String,
    pub diagnostic_fingerprints: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub diagnostic_codes: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopHistory {
    pub iterations: Vec<LoopIterationRecord>, // 按时间顺序：旧 -> 新
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopStatus {
    Converged,
    Progressing,
    Stagnating,
    Oscillating,
    BlockedUnsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopSignal {
    Continue,
    DoneConverged,
    HaltOscillation,
    HaltStagnation,
    HaltBlockedUnsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopDelta {
    pub current_snapshot_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_snapshot_id: Option<String>,
    pub resolved: Vec<String>,
    pub persisted: Vec<String>,
    pub regressed: Vec<String>,
    pub resolved_count: usize,
    pub persisted_count: usize,
    pub regressed_count: usize,
    pub progress_score: i64,
    pub loop_status: LoopStatus,
    pub stop_signal: StopSignal,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oscillating_fingerprints: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oscillating_explain_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeated_iteration_index: Option<usize>,
}
```
- **状态迁移表（严格确定性）**：
  1. `current_errors.is_empty()` → `(Converged, DoneConverged)`；
  2. 全部剩余诊断均属 `unsupported_feature | target_limitation | compiler_limitation` → `(BlockedUnsupported, HaltBlockedUnsupported)`；
  3. 存在更早非相邻历史索引 `i < history.len().saturating_sub(1)` 满足 `history[i].snapshot_id == current_snapshot_id` 或（`!cur_fps.is_empty()` 且 `sorted_unique(history[i].diagnostic_fingerprints) == cur_fps`）→ `(Oscillating, HaltOscillation)`，填充 `repeated_iteration_index = Some(i)`、`oscillating_fingerprints` 与 `oscillating_explain_ids`；
  4. 存在紧邻上一轮 `prev = history.last()` 且 `resolved.is_empty() && regressed.is_empty()`（快照未变或错误集合原地踏步）→ `(Stagnating, HaltStagnation)`；
  5. `resolved_count > regressed_count`（或 `resolved_count > 0 && regressed_count == 0`）→ `(Progressing, Continue)`；
  6. 其余净回归（无环路）→ `(Stagnating, Continue)` 且 `progress_score < 0`。
- **分数公式**：`progress_score = (resolved_count as i64) * 10 - (regressed_count as i64) * 15 - if oscillating { 100 } else { 0 }`。

### 3. 根因拓扑有序 `action_plan`（`crates/utiny-driver/src/action_plan.rs`）

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    ApplySuggestion,
    InspectSymbol,
    ExplainRule,
    QueryGraph,
    RunVerify,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionPlanItem {
    pub priority: usize, // 1-based
    pub target_fingerprint: String,
    pub code: String,
    pub stage: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_id: Option<String>,
    pub blocked_downstream_modules: usize,
    pub estimated_unlock_count: usize,
    pub recommended_action: ActionKind,
    pub rationale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explain_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion_applicability: Option<utiny_core::diagnostic::Applicability>,
}
```
- 排序依据：`(stage_order ASC, blocked_downstream_modules DESC, suppressed_cascade_count DESC, has_machine_applicable DESC, file ASC, start ASC, end ASC, code ASC, fingerprint ASC)`。
- `recommended_action` 决策：存在 `machine_applicable` 建议 → `ApplySuggestion`；`E-DEP-CYCLE` / `import` 阶段 → `QueryGraph`；`bind` / 未解析符号 → `InspectSymbol`；其余 → `ExplainRule`；无错误收敛时 → 单条 `RunVerify`。

### 4. 输出预算裁剪与 JSONL 事件流（`crates/utiny-driver/src/events.rs`）

- **`utiny.response.v1` 顶层可选增量字段**（向后兼容，均 `skip_serializing_if = "Option::is_none"`）：
  - `suppressed_cascade_count: Option<usize>`
  - `action_plan: Option<Vec<ActionPlanItem>>`
  - `loop_delta: Option<LoopDelta>`
  - `overlay_result: Option<OverlayResult>`
  - `truncation: Option<TruncationMeta>`
- **预算裁剪**：`trim_response_to_budget(response: &mut Response, max_response_bytes: usize)` 按“先裁 `action_plan` → 再省非首条诊断可选 `note`/`alternatives` → 再从尾部逐条移除低优先级诊断”顺序保证最终 JSON UTF-8 字节数 ≤ `max_response_bytes` 且为合法 JSON，并精确写入 `truncation`。
- **JSONL 事件流（`utiny.events.v1`）**：
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
  #[serde(rename_all = "snake_case")]
  pub enum EventKind {
      SnapshotCaptured,
      GraphReady,
      UnitCompiled,
      Diagnostic,
      Summary,
  }

  #[derive(Debug, Clone, Serialize, Deserialize)]
  pub struct CompilerEvent {
      pub schema_version: &'static str, // "utiny.events.v1"
      pub seq: u64,                     // 1-based monotonic
      pub event: EventKind,
      pub operation: String,
      pub snapshot_id: Option<String>,
      pub payload: serde_json::Value,
  }
  ```
  并行执行时先按规范模块/诊断序归并，再按顺序赋予 `seq` 并序列化为 JSONL，保证 `--jobs 1` 与 `--jobs 4` 逐字节一致。

## 备选方案与权衡

- **备选 A**：在编译器内建立本地 SQLite/文件数据库持久化跨次运行历史，自动推断 `loop_delta`。
  - **否决理由**：违反 `D-C 数据模型关闭` 与宪法 C4（隐式状态会破坏无状态纯函数确定性）；通过显式传入 `--prev-snapshot` / `--history` / `LoopHistory`，每次调用仍为纯函数且 100% 可复现。
- **备选 B（采用）**：无状态显式传入 `OverlayInput` 与 `LoopHistory`，既零磁盘副作用又天然支持并发多 Agent 隔离试探。

## 验证方案与子 Agent 分工

- **独占写边界（子 Agent C）**：`crates/utiny-driver/src/{overlay.rs, loop_engine.rs, action_plan.rs, events.rs}`、`docs/detailed-design/api-contracts/*.schema.json` 及 `tests/v04_loop_protocol_unit.rs`。
- **交接与验收测试 ID**：`TEST-LOOP-OVERLAY-01`、`TEST-LOOP-OVERLAY-STALE-01`、`TEST-LOOP-DELTA-01`、`TEST-LOOP-OSCILLATION-01`、`TEST-LOOP-ACTION-PLAN-01`、`TEST-LOOP-BUDGET-01`、`TEST-LOOP-JSONL-PARITY-01`。
- **验证命令**：`cargo test --locked --workspace --test loop_engine_contract`、`cargo test --locked --workspace --test protocol`、`cargo test --locked --workspace --test harness`。
