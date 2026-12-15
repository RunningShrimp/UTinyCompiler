<!-- SuperProject template v0.1.0 -->
# 产品定位

> 2026-12-03 经用户修订确认：由首版 `0.1` 的“C0/Go0 虚拟目标编译器”升级定位于**纯粹的原生多语言编译器基础设施**（见 [宪法 C3](../specs/constitution.md)、[ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md) 与 [ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)）。

## 一句话

UTinyCompiler 是一款用 Rust 2024 实现的**纯粹原生多语言编译器基础设施**：通过对称的**上游 `LanguageFrontend` SPI × 分层 HIR / 极简正交 SSA LIR 与中端优化 × 下游 `CodegenBackend` SPI（调用本机原生 `clang`/`cc`/`ld`/`ar`）**，提供 `rustc` 级统一严格诊断、跨语言静态 ABI 链接、微粒度增量构建、原生二进制生成以及内置 Miri/Loom 级确定性验证。

## 四要素

| 要素 | 决策 |
|---|---|
| 目标用户 | 多语言系统与算法库开发者；需要干净 Rust 基础设施来扩展前端/Pass/后端的编译器工程师；以及消费标准纯编译器 CLI/NDJSON 诊断的 CI 与外部编码工具调用方 |
| 核心任务 | 对 C/Go/Rust/C++/Python 等多语言工程完成离线静态检查、依赖图分析、跨语言统一 ABI 链接，并经原生工具链产出独立可运行的原生二进制、目标文件与库 |
| 产品承诺 | 纯编译器 CLI 产出严格、确定、可追溯的 `rustc` 级诊断与可脱离 `utiny` 运行的原生产物；中端优化与原生后端通过内置确定性验证引擎（Miri/Loom Oracle）保证语义等价 |
| 差异化 | **不是胖虚拟机，也不是 Agent Harness**：以零未批第三方依赖的轻量 Rust 核心同时打通“双 SPI 多语言混编 + 分层 SSA 优化 + 原生 `clang`/`cc`/`ld` 驱动 + 内置 Miri/Loom 级安全与并发审计” |

## 人工与工具替代

直接参照对象包括 LLVM/Clang、GCC、Go 工具链、`rustc` + Miri、Zig 以及各语言独立构建脚本。真实外部用户现行采用哪一种、迁移成本与频次如何，当前仍诚实记为 `UNKNOWN`（来源日期 2026-12-01 / 2026-12-03，见 [G1 替代矩阵](../research/alternatives.md) 与 [未知项清单](../research/unknowns.md)）。

## 目标边界

- **做（核心承诺）**：多语言 `LanguageFrontend` SPI（12 个内置 profile 含开发中 0.7）、`rustc` 级严格静态检查与三格式纯诊断（`short`/`human`/`json`）、分层 HIR → SSA LIR 与优化管线、`CodegenBackend` SPI + `ToolchainDriver`（`clang`/`cc`/`ld`/`ar`）原生产物、跨语言统一 ABI 与原生库 FFI 链接、Query 微粒度增量与内置 Miri/Loom 审计。
- **明确不做**：重型通用运行虚拟机（GC 托管字节码平台）、Harness Engine / Loop Engine / Agent 专用控制信封、自动改写磁盘源码、LLM 推理、在线包管理拉包、MCP Server、IDE 产品或常驻网络服务。

## 定位证据

- [项目宪法 C3 / C8.5–C8.7](../specs/constitution.md)
- [产品愿景](./00-product-vision.md)
- [总体架构](../architecture/04-architecture-overview.md)
- [ADR-018 原生编译基础设施六支柱总蓝图](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)
- [G1 四层记录](../research/evidence.md)
