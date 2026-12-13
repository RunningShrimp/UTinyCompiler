<!-- SuperProject template v0.1.0 -->
# SPEC-DIAG-001：结构化诊断与解释

| 字段 | 值 |
|---|---|
| 需求 ID | P0-DIAG |
| 状态 | G2 已确认，2026-12-01 |
| 验收人 | 用户与 Harness 维护者 |
| 来源 | docs/product/prd/diagnostics-and-verify.md、docs/architecture/05-agent-facing-compiler.md |
| OMTM | 两语言确定性闭环通过率 |

## EARS

- AC-DIAG-01：WHEN 源码存在可定位错误，THEN 系统 SHALL 返回稳定 code、category、severity、stage、primary、related、expected、actual 和 constraint_id。
- AC-DIAG-02：WHEN 错误有适用修复，THEN 系统 SHALL 返回带快照、原文摘要、前置条件和适用性等级的建议。
- AC-DIAG-03：WHEN 请求 diagnostic.explain 使用未知 ID，THEN 系统 SHALL 返回 unknown 分类并列出可用操作。
- AC-DIAG-04：WHEN 编译检查失败，THEN 系统 SHALL NOT 生成本次可运行产物。

## Given-When-Then

### DIAG-01 类型错误

- Given Go0 布尔实参传给 int 形参
- When 调用 check
- Then 返回类型错误及主范围和关联形参范围
- And expected 与 actual 可被机器解析

### DIAG-02 可解释规则

- Given 稳定诊断 code 已存在
- When 调用 diagnostic.explain
- Then 返回规则、适用范围和下一步

## 五层规格

- 战略层：降低 Harness 修复闭环中的定位成本。
- 范围层：诊断字段、解释和建议。不自动编辑源码。
- 结构层：frontend diagnostic → Driver envelope → JSON 或库类型。
- 框架层：稳定排序、UTF-8 字节半开范围、单响应 JSON v1。
- 表现层：N/A（无 UI）。

## 验收与追溯

验证命令：cargo test --locked --workspace --all-targets。主范围命中和可操作性按 M2/M3 记录。

## 0.4 修订草案（待人工批准，2026-12-03）

- 保持原 `AC-DIAG-01`–`AC-DIAG-04` 与全部既有字段语义 100% 兼容。
- 多错误恢复收集、毒化级联抑制、跨编辑稳定 `fingerprint`、1-based `location`、纯 ASCII `rustc` 级源码片段渲染、全量错误码 `ExplainRegistry` 与通用 `SuggestionEngine` 由 [SPEC-FEEDBACK-001](./SPEC-FEEDBACK-001.md) 与 [ADR-012](../decisions/adr/ADR-012-diagnostic-bag-cascade-suppression-and-rustc-renderer.md) 规范定义。
