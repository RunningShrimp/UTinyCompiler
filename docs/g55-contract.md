<!-- SuperProject template v0.1.0 -->
# G5.5 编码合约

状态：G5.5 已确认，日期：2026-12-01。

G5.5 将已确认的 G2 规格、G3.5 详细设计、G4 规则和 G5 门禁转为实现时可执行的编码合约。它明确先完成普通 CLI 编译器和 Compiler oracle，再接入 Agent-friendly 能力及 Harness contract。

| 资产 | 作用 |
|---|---|
| ./docs/coding/implementation-contract.md | 实现铁律、依赖审批、范围边界、提交粒度和取舍 |
| ./docs/coding/definition-of-done.md | 规格、静态质量、测试、覆盖率、自检和提交六项 DoD |
| ./docs/coding/style-and-naming.md | Rust 2024 可读性、错误信息和格式 |
| ./docs/coding/language-idioms.md | Rust 2024、C0 和 Go0 的实现边界 |
| ./docs/coding/commit-and-pr.md | 检查点、评审三段和回滚证据 |
| ./docs/coding/self-repair.md | 最多三轮失败修复记录 |
| ./docs/coding/secure-coding.md | 输入、快照、产物、依赖和敏感数据底线 |
| ./docs/coding/observability.md | 与已确认指标树对应的编译器事件 |
| ./docs/coding/README.md | 编码合约导航和阶段边界 |

G5.5 已确认。Cargo workspace、实现代码和本地测试证据已建立，质量门禁与待验证项见 [P0 验收报告](./acceptance/p0.md)。当前目录没有 Git 元数据，无法提供提交检查点。
