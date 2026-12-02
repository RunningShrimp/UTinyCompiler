<!-- SuperProject template v0.1.0 -->
# 产品决策到规格的映射

G2 已为下列产品决策分配正式 spec ID。独立编译器的核心可用性由 P0-IR 及 Compiler oracle 验收，Agent 集成能力由相应规格及 Harness contract 验收。

| 需求 ID | 产品决策 | spec ID |
|---|---|---|
| P0-IR | 程序员用本地 CLI 构建并运行 C0、Go0 程序。两个前端共享类型化 CFG IR，经校验后在虚拟目标上确定性执行 | SPEC-IR-001 |
| P0-CAP | 能力和项目约束可在编译前被查询 | SPEC-CAP-001 |
| P0-DIAG | 诊断包含稳定码、范围、期望/实际和适用建议 | SPEC-DIAG-001 |
| P0-EVID | 运行和验证证据绑定源码快照、参数和产物 | SPEC-EVID-001 |
| P0-SEM | 提供位置、符号、类型、引用和直接调用事实 | SPEC-SEM-001 |
| P0-INC | 增量结果与强制全量规范化结果等价 | SPEC-INC-001 |
| P0-HARNESS | C0、Go0 各有一条确定性 Harness 脚本完成闭环 | SPEC-HARNESS-001 |
| P0-OMTM | 两语言确定性闭环通过率作为唯一 Agent 集成 OMTM | SPEC-METRIC-001 |

每项规格承接范围、技术约束、验收人、证据事件和 80% 覆盖率门槛。
