<!-- SuperProject template v0.1.0 -->
# SPEC-FEEDBACK-001：`rustc` 级确定性多错误反馈引擎

| 字段 | 值 |
|---|---|
| 需求 ID | P4-FEEDBACK（M0–M4） |
| 状态 | M0 已批准（2026-12-03） |
| 验收人 | 用户、编译器架构师与 Harness 维护者 |
| 来源 | 0.4 平台化升级需求、`SPEC-DIAG-001`、`ADR-012` |
| OMTM | 两语言确定性闭环通过率（保留 C/Go 2/2 零回归）+ `rustc_diagnostics_parity` 门 |
| 技术约束 | Rust 2024（≥ 1.85）、纯 `std` + 既有 4 依赖零新增、纯 ASCII 确定性渲染、字节级一致 |

## EARS

- **AC-FB-01（多错误有界恢复收集）**：WHEN 源码在词法、预处理、语法、名称绑定、类型检查、导入/依赖图或 IR 链接阶段包含多个独立错误，THEN 编译器 SHALL 通过 `DiagnosticBag` 在单次编译内恢复并收集全部独立错误，且每个恢复步骤 MUST 严格单调消耗输入 Token 并受 `max_recovery_steps`（默认 `256` / 单元）约束，严禁死循环或触发 Rust panic。
- **AC-FB-02（毒化类型与级联噪声抑制）**：WHEN 上游声明、绑定或表达式因未解析符号或类型错误而进入毒化状态（`ErrorType` / `poison_symbol`），THEN 前端 SHALL 抑制由该毒化实体直接引发的下游级联类型/算子噪声，并在对应根因诊断与响应元数据中精确记录 `suppressed_cascade_count`。
- **AC-FB-03（跨编辑稳定诊断指纹与规范排序）**：WHEN `DiagnosticBag` 完成归并定稿，THEN 每条诊断 SHALL 携带跨无关行号移动仍保持不变的稳定 `fingerprint`（`sha256:<64-hex>`，基于 `code` + 规范逻辑路径 + 结构锚点 + `constraint_id` + 期望/实际签名，不含易变字节偏移或时间戳）、1-based `location: { line, column, end_line, end_column }` 与 `root_cause_rank`，并按 `(stage_order, root_cause_rank, file, start, end, code, fingerprint)` 严格确定性排序。
- **AC-FB-04（`rustc` 级纯 ASCII 人读渲染与既有 CLI 零回归）**：WHEN 用户通过非 JSON CLI 执行 `check`/`build`/`run` 且产生一条或多条诊断，THEN `utiny-cli` SHALL 以纯 ASCII 确定性格式渲染源码上下文窗口、行号槽、主范围 `^^^` 标签、关联声明/参数/导入范围 `---` 标签、C11 宏展开回溯栈、`expected` vs `actual` 对齐差异、`help:`/`note:` 及修复建议预览，同时**保持首行以 `{file}:{start}..{end}:` 开头并包含 `category=`、`stage=`、`constraint_id=` 等既有 `compiler_cli`/`compiler_oracle` 断言兼容字段**。
- **AC-FB-05（全错误码 `ExplainRegistry`）**：WHEN 用户或 Harness 调用 `diagnostic.explain` 查询 `0.1`、`0.2`、`0.3`、Overlay 或任意通过 SPI 注册的语言错误码及约束 ID，THEN 系统 SHALL 返回绑定适用 profile、规则说明、正反示例与 `next_actions` 的规范解释（覆盖率 100%，消除原仅 8 条硬编码限制）；未知 ID 仍返回 `E-DIAGNOSTIC-UNKNOWN`。
- **AC-FB-06（分级可验证修复建议）**：WHEN 诊断存在已知确定性修复模式（如缺分号、Go/MiniLang 显式数值转换、未导出标识符、常量写入等），THEN `SuggestionEngine` 与前端建议提供者 SHALL 产出带 `applicability`（`machine_applicable` / `maybe_applicable` / `manual_only`）、当前 `snapshot_id`、`original_digest` 与 `preconditions` 的结构化多编辑建议，且绝不自动修改磁盘源码。
- **AC-FB-07（有界诊断截断）**：WHEN 单次编译收集的独立诊断超过 `max_diagnostics`（默认 `64`，可配 `1..=1024`），THEN 系统 SHALL 按根因优先级确定性保留前 `N` 条，并在响应中报告精确的 `truncation: { truncated: true, returned_count, total_count, max_diagnostics }`。

## Given-When-Then

### FB-01：多错误恢复 + 毒化级联抑制 + `machine_applicable` 建议
- Given 一个 `go1/0.3` 源文件包含 2 处独立类型错误（第 5 行 `var x float32 = a`；第 12 行 `take(true)`）及第 6 行因 `x` 毒化引发的 `y := x + 1.0`
- When 执行 `utiny check` 与 `utiny --format json check`
- Then 单次检查精确返回 2 条根因诊断（抑制第 6 行噪声并报告 `suppressed_cascade_count == 1`）
- And 人读输出包含 `error[E-TYPE-ASSIGN]`、`file:5:19`、源码窗口、`^^^`、`---`、`help: convert explicitly with float32(a)`
- And JSON 输出包含稳定 `fingerprint`、`location`、`explain_id` 与 `applicability: "machine_applicable"` 建议。

### FB-02：无关行插入下 `fingerprint` 稳定不变
- Given 含 1 处类型错误的源文件，在错误所在函数之前插入 5 行注释与空行
- When 分别对修改前后执行 `check`
- Then 两次返回的诊断 `location.line` 增加 5、`primary.start` 增加，但 `fingerprint` 完全相同。

### FB-03：病态/截断源码安全恢复
- Given 截断括号、深层嵌套、乱码标点等病态 C11/Go1/MiniLang 输入
- When 执行 `check`
- Then 编译器在有界步数内完成恢复并返回诊断，不死循环、不栈溢出、不 panic。

## 五层规格

- 战略层：将诊断体验从“单错早停 + 裸字节偏移”提升到 `rustc` 级，同时给外部 Agent/Loop Engine 提供稳定的错误指纹与可机读补丁。
- 范围层：`DiagnosticBag`、有界恢复、毒化抑制、稳定 `fingerprint`、行列号映射、纯 ASCII 源码渲染、全量 `ExplainRegistry`、分级 `SuggestionEngine`；不做彩色 ANSI 转义、终端宽度自适应或自动改写磁盘文件。
- 结构层：`Frontend / Preproc / Linker -> DiagnosticBag (poison + dedup + rank + truncate) -> LineIndex + Fingerprint + SuggestionEngine -> JSON v1 / Pure-ASCII rustc Renderer`。
- 框架层：向后兼容扩展 `utiny.response.v1` 与 `Diagnostic`（全可选增量字段）；零新增第三方依赖。
- 表现层：CLI 纯 ASCII 确定性终端文本（无 GUI/TUI）。

## 验收与追溯

- 验证命令：`cargo test --locked --workspace --all-targets`、`cargo test --locked --workspace --test rustc_diagnostics_parity`、`cargo test --locked --workspace --test compiler_cli`、`cargo test --locked --workspace --test compiler_oracle`。
- 验收测试 ID：`TEST-FB-BAG-01`、`TEST-FB-CASCADE-01`、`TEST-FB-FINGERPRINT-01`、`TEST-FB-RENDER-01`、`TEST-FB-EXPLAIN-ALL-01`、`TEST-FB-SUGGEST-01`、`TEST-FB-ADVERSARIAL-01`。
