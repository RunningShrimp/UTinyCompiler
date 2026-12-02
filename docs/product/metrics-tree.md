<!-- SuperProject template v0.1.0 -->
# 指标树

## 核心发布门

Compiler oracle 独立验证 C0、Go0 的编译与执行正确性。先从空缓存通过普通 CLI 构建并运行两门语言的示例，核对结果、编译错误和运行故障，再验证语言正反例、IR 校验和执行预算。Compiler oracle 和随后运行的 Harness contract 都通过才可发布。

## Agent 集成 OMTM

两语言确定性闭环通过率 = 通过的确定性 Harness 脚本数 / 2。

分子必须分别包含 C0 和 Go0 的能力发现、首次诊断、修复、复编、运行或验证、快照证据核对。0.1 目标为 2/2。该指标度量 Agent 能否完成使用编译器的端到端集成流程。

## 输入指标

| 输入 | 目标或口径 | 事件 |
|---|---|---|
| Compiler oracle 通过率 | 独立 CLI 场景、计划内正反例和动态故障全部符合 | compiler_oracle.completed |
| Harness contract 通过率 | 能力、诊断、查询、影响、增量和验证契约通过 | harness_contract.completed |
| 诊断定位 | 人工标注主要错误主范围命中 >=95% | diagnostic.located |
| 诊断可操作性 | 可修复主要错误同时具备约束、根因和下一步 >=90% | diagnostic.actionable |
| 增量等价 | 固定编辑序列逐步 100% 等价 | incremental.parity_checked |
| 语义查询 | 标注范围精确率和召回率 100% | semantic.query_checked |
| 证据引用 | 引用可解析、快照和参数一致 100% | evidence.trace_checked |

## 护栏指标

- 任何失败编译不得生成可运行产物。
- 旧快照不得冒充当前快照。
- 资源耗尽和工具错误不得满足语言故障断言。
- 覆盖率门禁为工作区总行覆盖率至少 80%。

## 未确认项

真实用户完成时间、实际使用频次、模型修复效果和商业转化指标均为 UNKNOWN。
