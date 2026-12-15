<!-- SuperProject template v0.1.0 -->
# [DEPRECATED 2026-12-03] SPEC-METRIC-001：唯一 OMTM 与发布指标

| 字段 | 值 |
|---|---|
| 需求 ID | P0-OMTM |
| 状态 | G2 已确认，2026-12-01 |
| 验收人 | 产品负责人 |
| 来源 | docs/product/metrics-tree.md、docs/product/01-product-requirements.md |
| OMTM | 两语言确定性闭环通过率 |

## EARS

- AC-METRIC-01：WHEN 记录一条确定性 Harness 脚本结果，THEN 系统 SHALL 记录语言、脚本 ID、快照、结果状态和证据引用。
- AC-METRIC-02：WHEN 计算 0.1 OMTM，THEN 分母 SHALL 固定为 2，分子 SHALL 只计 C0 和 Go0 的完整闭环。
- AC-METRIC-03：WHEN 进入发布验收，THEN SHALL 先验证独立编译、运行及失败行为的 Compiler oracle，再验证 Harness contract。任一未通过，发布状态 SHALL 为不可发布。
- AC-METRIC-04：WHEN 记录诊断、增量或证据护栏，THEN 这些指标 SHALL 作为输入或护栏，不替代唯一 OMTM。

## Given-When-Then

### METRIC-01 一条脚本通过

- Given C0 脚本完成所有必需步骤
- When 聚合发布指标
- Then 分子增加一且证据可解析

### METRIC-02 一条脚本失败

- Given Go0 脚本有必需检查失败
- When 聚合发布指标
- Then 分子不增加并保留失败原因

## 五层规格

- 战略层：Compiler oracle 独立度量编译器正确性。唯一 OMTM 衡量双语言 Harness 集成是否完整。
- 范围层：脚本闭环、发布门和护栏。不纳入页面浏览或注册数。
- 结构层：script record → evidence check → OMTM aggregate → release decision。
- 框架层：事件名和属性见 docs/product/metrics-tree.md，结果绑定快照。
- 表现层：N/A（指标和报告，无 UI）。

## 验收与追溯

验证命令：cargo test --locked --workspace --all-targets。覆盖率门禁：cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80。
