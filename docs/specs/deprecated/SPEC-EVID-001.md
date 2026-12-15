<!-- SuperProject template v0.1.0 -->
# [DEPRECATED 2026-12-03] SPEC-EVID-001：快照绑定的验证证据

| 字段 | 值 |
|---|---|
| 需求 ID | P0-EVID |
| 状态 | G2 已确认，2026-12-01 |
| 验收人 | 用户与 Harness 维护者 |
| 来源 | docs/product/prd/diagnostics-and-verify.md、docs/architecture/08-verification-evidence.md |
| OMTM | 两语言确定性闭环通过率 |

## EARS

- AC-EVID-01：WHEN 执行 check、build、run 或 verify，THEN 报告 SHALL 包含源码快照、编译器身份、参数摘要、覆盖和检查状态。
- AC-EVID-02：WHEN 检查未执行、被阻塞、取消、失败或工具出错，THEN 报告 SHALL 使用不同状态并给出原因。
- AC-EVID-03：WHEN 加载产物的快照、目标、版本或摘要不匹配，THEN 系统 SHALL 拒绝运行。
- AC-EVID-04：WHEN 期望语言故障的用例失败于资源耗尽或工具错误，THEN 检查 SHALL NOT 通过。

## Given-When-Then

### EVID-01 当前快照

- Given 一个有效 manifest 和 verify plan
- When 执行 verify
- Then 每项检查引用当前快照和证据
- And overall_status 遵循必需项聚合规则

### EVID-02 旧快照

- Given 产物来自旧快照
- When 用当前快照加载
- Then 返回摘要不匹配并拒绝运行

## 五层规格

- 战略层：让 Harness 判断实际完成的验证。
- 范围层：验证计划、检查状态和证据引用。不替代业务断言。
- 结构层：snapshot → plan → checks → aggregate → evidence。
- 框架层：verification.v1、稳定检查 ID、可解析引用。
- 表现层：N/A（无 UI）。

## 验收与追溯

验证命令：cargo test --locked --workspace --all-targets。证据可解析率和重复运行摘要一致性按 M7 记录。
