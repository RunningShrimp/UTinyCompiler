<!-- SuperProject template v0.1.0 -->
# G2 规格树

状态：G2 已确认，日期：2026-12-01。所有规格承接已确认的 G1.5 产品决策，G3.5 和 G5.5 确认前不进入实现。

首版先交付能通过普通 CLI 独立编译和运行 C0、Go0 的本地编译器。Compiler oracle 验证语言、编译和运行正确性。基于同一编译核心的 Agent 反馈由 Harness contract 验证，发布须通过两道门。

| Spec | 需求 | 产品决策 | 范围 |
|---|---|---|---|
| SPEC-IR-001 | P0-IR | C0、Go0 均可由程序员独立编译运行 | 普通 CLI、lowering、共享类型化 CFG IR、IR 校验、VM、Compiler oracle |
| SPEC-CAP-001 | P0-CAP | 能力和项目约束可在编译前被查询 | capabilities、project.inspect |
| SPEC-DIAG-001 | P0-DIAG | 诊断包含稳定码、范围、期望/实际和适用建议 | check 与 diagnostic.explain |
| SPEC-EVID-001 | P0-EVID | 证据绑定快照、参数和产物 | verify、artifact |
| SPEC-SEM-001 | P0-SEM | 提供语义事实和直接调用 | query、impact |
| SPEC-INC-001 | P0-INC | 增量与全量规范化结果等价 | check、cache、Session |
| SPEC-HARNESS-001 | P0-HARNESS | C0、Go0 各一条确定性闭环脚本 | harness contract |
| SPEC-METRIC-001 | P0-OMTM | 两语言确定性闭环通过率 | 发布指标 |
| SPEC-TYPE-001 | P0-TYPE / P1-TYPE | 类型兼容基线、能力矩阵、浮点/数组/结构体扩展边界 | capabilities、diagnostic、IR v2、增量 parity |
| SPEC-TYPE-002 | P2-TYPE（M0–M6） | C11 与 Go 全量基础及复合类型、IR v2 与确定性 VM64 v2（M0 已批准，2026-12-02） | `c11/0.2`、`go1/0.2`、`utiny.ir.v2`、`utiny-vm64-v2`、增量 parity |
