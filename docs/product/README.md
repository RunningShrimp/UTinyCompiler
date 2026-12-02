<!-- SuperProject template v0.1.0 -->
# G1.5 产品设计

G1.5 已确认，2026-12-01。本文已按同日的产品定位澄清更新。

UTinyCompiler 首先交付一款可独立使用的 C0、Go0 编译器。程序员通过本地 CLI 编译源码、在虚拟目标上运行程序并读取诊断。编译器在同一流程上提供面向 AI Agent 的能力查询、结构化诊断、语义查询、增量反馈和可复验的快照证据。

首版先通过 Compiler oracle，验证两门语言从空缓存构建、运行和报告失败的行为，再通过 Harness contract 验证 Agent 集成。两个发布门都须通过。

| 产出 | 目的 |
|---|---|
| [positioning.md](./positioning.md) | 定位四要素、目标用户、人工替代和边界 |
| [value-proposition.md](./value-proposition.md) | 价值主张与证据编号 |
| [product-strategy.md](./product-strategy.md) | 诊断、取舍、连贯动作和不做什么 |
| [roadmap.md](./roadmap.md) | Now / Next / Later 主题路线图 |
| [prd/](./prd) | P0 编译器与 Agent 增强能力 PRD |
| [metrics-tree.md](./metrics-tree.md) | 编译正确性发布门、集成 OMTM 与护栏 |
| [experiments.md](./experiments.md) | 假设、实验、判据和否决动作 |
| [gtm.md](./gtm.md) | 对外叙事和发布证据边界 |
| [product-to-spec.md](./product-to-spec.md) | 产品需求与规格的对应关系 |

## 已确认输入

- 首版语言：C0 与 Go0。
- 执行目标：utiny-vm32-v1。
- 主要入口：本地 CLI 与同进程 Rust 库。
- Agent 集成 OMTM 为两语言确定性闭环通过率，0.1 目标为 2/2。
- 质量档位：生产级，严格 TDD 和规格先行。

真实用户场景、替代流程、频次、发布日期和市场窗口在 [G1 UNKNOWN 清单](../research/unknowns.md) 中保持 UNKNOWN。
