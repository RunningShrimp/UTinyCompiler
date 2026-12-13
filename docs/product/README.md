<!-- SuperProject template v0.1.0 -->
# 产品设计总览（G1.5 历史基线 + 2026-12-03 原生基础设施定位修订）

> 历史基线：G1.5 首版确认于 2026-12-01（C0/Go0 + `utiny-vm32-v1`）。2026-12-03 经用户先后批准纯编译器回归（[ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md)）、0.7 三语言扩展（[ADR-017](../decisions/adr/ADR-017-ir-v2-polyglot-extensions.md)）与 0.8+ 原生多语言编译器基础设施总蓝图（[ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)），核心定位文档已同步更新如下。

UTinyCompiler 现行定位为**纯粹的本地原生多语言编译器基础设施**：通过上游 `LanguageFrontend` SPI、分层 HIR / 极简正交 SSA LIR 与中端优化管线、以及下游 `CodegenBackend` SPI（调用本机 `clang`/`cc`/`ld`/`ar`）产出独立原生二进制与库；既有确定性 VM 保留向后兼容并重新定位为内置 Miri/Loom 级验证与差分 Oracle，严禁演变为胖虚拟机或 Agent Harness 平台。

| 产出 | 目的与当前状态 |
|---|---|
| [positioning.md](./positioning.md) | 现行产品定位四要素、参照替代与边界（2026-12-03 已更新） |
| [value-proposition.md](./value-proposition.md) | 现行价值主张与证据边界（2026-12-03 已更新） |
| [product-strategy.md](./product-strategy.md) | 原生编译器基础设施战略、关键取舍与明确不做（2026-12-03 已更新） |
| [roadmap.md](./roadmap.md) | Done(0.1–0.6) / Now(0.7) / Next(0.8) / Later(0.9–1.0) 主题路线图（2026-12-03 已更新） |
| [prd/](./prd) | 历史 P0 首版 PRD 留痕（现行以 `docs/specs/` 规格树为真相源） |
| [metrics-tree.md](./metrics-tree.md) | 历史首版指标树留痕（现行发布门见 [宪法 C10](../specs/constitution.md)） |
| [experiments.md](./experiments.md) | 假设、实验与判据 |
| [gtm.md](./gtm.md) | 对外叙事和发布证据边界 |
| [product-to-spec.md](./product-to-spec.md) | 首版需求与规格对应留痕 |

## 现行已确认核心输入（2026-12-03）

- **定位**：纯粹的原生多语言编译器基础设施（非胖虚拟机、非 Agent Harness）。
- **语言覆盖**：`0.1–0.6` 已验收 9 个 profile（C0/Go0/C11/Go1/C23/Go1.27/`minilang`）+ `0.7` 开发中 3 个 profile（Python 3.12+/C++20/Rust 2024）= 12 个内置 profile。
- **执行目标**：生产主路径为原生目标（`--target native`，经 `CodegenBackend` SPI 调用本机 `clang`/`cc`/`ld`/`ar`）；兼容与验证目标保留 `utiny-vm32-v1` / `utiny-vm64-v2`（内置 Miri/Loom Oracle）。
- **主要入口**：纯编译器本地 CLI（`check`/`build`/`run`/`graph`/`--explain`）与同进程 Rust 库。
- **质量档位**：生产级、严格 TDD、规格先行、工作区总行覆盖率 ≥ 80%、未经人工书面批准禁止新增第三方 Cargo crate（R5）。

真实外部用户场景、替代流程、频次、发布日期和市场窗口在 [G1 UNKNOWN 清单](../research/unknowns.md) 中继续保持 `UNKNOWN`。
