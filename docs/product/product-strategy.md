<!-- SuperProject template v0.1.0 -->
# 产品战略

> 2026-12-03 修订：按 [ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md) 与 [ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md) 确立**原生多语言编译器基础设施**战略。

## 诊断

在 `0.1–0.6` 夯实 C/Go 严格静态检查、依赖图、波次并行、Early Cutoff 缓存与 `LanguageFrontend` SPI，并推进 `0.7`（Python/C++20/Rust 2024）三语言扩展后，核心战略瓶颈已不再是“继续横向堆语言给解释器跑”，而是**打破解释器天花板、避免演变为胖虚拟机、把编译器纵深打透为真正的原生基础设施**。

## 关键取舍

- **选择原生工具链协同（`clang`/`cc`/`ld`/`ar`），拒绝胖虚拟机**：主力走纯 Rust 零依赖发射现代不透明指针 LLVM IR（`.ll`）→ `clang`/`ld`，随后补齐可移植 C11（`.c`）→ `cc`/`gcc`/`ld`；纯 C11/C23 支持零运行时直链系统 `libc`，绝不绑定 `llvm-sys` C++ FFI 依赖。
- **选择重塑既有 VM 为内置 Miri/Loom 审计 Oracle，拒绝丢弃历史资产**：`utiny-vm64-v2` 既守住 `0.1–0.7` 向后兼容，又为中端 SSA 优化与原生后端提供 `VM == Native(-O0) == Native(-O2)` 自动差分验证以及 UB/并发审计壁垒。
- **选择分层 IR（HIR → 极简 SSA LIR）与双 SPI，拒绝厨房水槽单层 IR**：高层语言原语留在 HIR 供精准诊断，底层极简 SSA LIR 专攻优化与多后端代码生成。
- **选择纯编译器边界，拒绝任何 Harness/Agent 协议侵入**：无论人类还是外部 Coding Agent，都复用标准 CLI 与 `diagnostic-json.schema.json`。
- **选择分阶段纵深落地，拒绝并行大爆炸重写**：待 `0.7` 合流后按 Phase 1（原生主干）→ Phase 2（分层 IR + SSA 优化 + `c11-emit`）→ Phase 3（跨语言 ABI + 原生 FFI）→ Phase 4（Query 增量 + 前端公共层）→ Phase 5（过程间分析 + Miri/Loom + `wasm32`）顺序交付。

## 连贯动作

1. 冻结 `0.8+` M0 蓝图（`ADR-018`、`SPEC-NATIVE-001`、宪法 `C8.7`）与全仓定位文档，不干扰进行中的 `0.7` 开发。
2. `0.7` 合流后，以独立 crate `crates/utiny-backend` 率先打通 Phase 1 原生闭环，用 6 个锁定 SHA GitHub 真实 C/Go 仓库验证脱离 `utiny` 独立运行的原生二进制与 `lldb` DWARF 调试。
3. 在原生闭环之上构建 `crates/utiny-lir` 分层 SSA 优化管线与 `c11-emit` 第二后端，以三方差分验证守住每个优化 Pass 的零语义漂移。
4. 打通 `utiny.abi.v1` 跨语言混编与系统原生库 FFI，再以 `crates/utiny-query` 细化增量粒度，最后将深度静态分析与内置 Miri/Loom 审计产品化。

## 明确不做什么

- 不把项目做成托管 GC 运行时平台或重型通用虚拟机；
- 不内置 Harness Engine、Loop Engine、LLM 推理、任务规划、自动改写磁盘源码、MCP Server、IDE 产品或常驻网络服务；
- 不在未经人工书面批准的情况下引入第三方 Rust crate（严守 R5）；
- 在原生基础设施与 0.7 尚未稳固、且无真实用户场景证据前，不盲目横向扩张 Java/C# 等强依赖重型运行时与庞大 BCL/JDK 生态的语言。
