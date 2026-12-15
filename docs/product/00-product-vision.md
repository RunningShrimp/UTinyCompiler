# UTinyCompiler 产品愿景

> 定位演进说明：2026-12-01 首版（0.1）以 C0/Go0 + `utiny-vm32-v1` 完成最小闭环；2026-12-03 经用户先后批准纯编译器回归（[ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md)）、多语言扩展（[ADR-017](../decisions/adr/ADR-017-ir-v2-polyglot-extensions.md)）与原生基础设施总蓝图（[ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)），现行愿景正式确立为**纯粹的原生多语言编译器基础设施**。

## 愿景宣言

UTinyCompiler 是一款用 Rust 2024 打造的**本地原生多语言编译器基础设施**——它把前端语义分析、`rustc` 级严格诊断、分层 IR（HIR → 极简正交 SSA LIR）、中端确定性优化、跨语言统一 ABI 链接与微粒度增量构建统一于同一核心，并经由可插拔下游 `CodegenBackend` SPI 调用宿主原生工具链（`clang` / `cc` / `ld` / `ar`）直接产出独立运行的原生可执行文件、目标文件与静动态库。

**它不是一台重型虚拟机，也不是一个 Agent 编排平台**：
- 原生机器码生成与宿主链接是生产执行主路径（纯 C11/C23 在 `--safety-checks off` 下实现零运行时直链系统 `libc`）；
- 既有确定性解释器（`utiny-vm64-v2`）被重塑为内置按需验证与审计引擎——像 Rust 的 **Miri + Loom** 一样，提供全生命周期内存 UB 溯源、并发调度死锁探索以及 `VM == Native(-O0) == Native(-O2)` 的中端优化与后端正确性 Oracle；
- 无论人类开发者还是外部 Coding Agent，都通过完全相同的标准纯编译器 CLI（`check`/`build`/`run`/`graph`/`--explain`）与 `rustc` 风格诊断（`short`/`human`/`json`）交互。

## 核心架构目标

| ID | 目标 | 可验证成果 |
|---|---|---|
| G1 | 多语言原生端到端编译 | 经由 `LanguageFrontend` SPI 接入的多语言工程可直出独立原生二进制 / `.o` / `.a` / `.dylib`，结果与上游参考编译器逐字节一致 |
| G2 | `rustc` 级精准诊断与深度分析 | 多错误恢复、毒化抑制、100% `--explain` 覆盖、过程间静态分析及按需 `--miri` / `--explore-concurrency` 审计 |
| G3 | 分层 IR 与可验证 SSA 优化 | HIR → SSA LIR 分层与中端 PassManager，每个 Pass 经 `verify_lir_ssa` 与三方差分 Oracle 自动验证零语义漂移 |
| G4 | 跨语言统一 ABI 与原生 FFI | 单工作区多语言混编静态类型/布局校验、统一依赖图与外部原生库（`-L`/`-l`/系统 `libc`）无缝链接 |
| G5 | 双 SPI 可扩展与微粒度增量 | 上游 `LanguageFrontend` × 下游 `CodegenBackend`（`llvm-ir` / `c11-emit` / 未来 `wasm32`·原生 `.o`）零侵入扩展，配合波次并行与 Query 红绿增量保证与 `--full --jobs 1` 严格等价 |

## 目标用户与采用条件

| 用户 | 目标与痛点 | 成功标准 |
|---|---|---|
| 系统与多语言开发者 | 在单一工程或算法/基础库中混合编写多门语言，希望获得统一且比传统工具链更严格的编译期诊断、安全审计与原生执行性能 | 用统一 `utiny` CLI 完成 `check`、`graph` 与 `build --target native`，产出脱离 `utiny` 独立运行的原生程序，并可用 `lldb`/`gdb` 源码级调试 |
| 编译器与工具链工程师 | 需要一个模块清晰、无历史包袱、零沉重 C++ FFI 依赖的 Rust 2024 多语言编译基础设施，用于扩展新前端、新优化 Pass 或新后端 | 实现 `LanguageFrontend` 或 `CodegenBackend` Trait 即可零侵入接入全栈并行构建、增量缓存、诊断与验证门禁 |
| 自动化 CI 与外部编码工具调用方 | 需要稳定、确定性、无噪音的机器可读编译诊断（NDJSON）与可审计构建产物 | 无需接入任何专用 Agent 协议，直接消费标准 CLI 退出码、`--error-format json` 诊断与 `--deny-warnings` 门禁 |

## 职责边界

| UTinyCompiler（纯编译器基础设施） | 外部工具（IDE / 构建封装 / CI / Coding Agent） |
|---|---|
| 离线工作区发现、多语言前端解析/类型/借用/静态分析、依赖图 | 编辑器 UI、LSP/MCP 常驻服务、用户交互与文件写入权限 |
| HIR → SSA LIR 降级、中端优化、跨语言 ABI 校验、内置 Miri/Loom 审计 | 任务规划、LLM 推理、自动改写磁盘源码、多 Agent 调度 |
| 通过下游 `CodegenBackend` SPI + `ToolchainDriver` 调用原生 `clang`/`cc`/`ld`/`ar` 产出原生二进制与库 | 远程包管理拉包、集群分布式调度、业务测试编排与部署 |
| 提供纯编译器 CLI、同进程 Rust 库与 `rustc` 风格 `short`/`human`/`json` 诊断 | 决策是否采纳建议、执行外部业务验收与环境治理 |

## 历史演进与设计包导航

- **历史基线留痕**：`0.1`（C0/Go0 + `utiny-vm32-v1`）→ `0.2–0.3`（C11/Go1 全类型、预处理器、IR 链接器、并行与 Early Cutoff）→ `0.4–0.5`（`rustc` 诊断、`LanguageFrontend` SPI 与纯编译器回归剥离 Harness）→ `0.6`（ISO C23 & Go 1.27 对齐）→ `0.7`（开发中：Python/C++20/Rust 2024）→ `0.8+`（原生多语言编译器基础设施六大纵深支柱）。
- **核心设计文档**：[范围与路线图](./02-scope-and-roadmap.md) · [总体架构](../architecture/04-architecture-overview.md) · [ADR-015 纯编译器边界](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md) · [ADR-017 0.7 多语言扩展](../decisions/adr/ADR-017-ir-v2-polyglot-extensions.md) · [ADR-018 原生基础设施六支柱总蓝图](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md) · [SPEC-NATIVE-001](../specs/SPEC-NATIVE-001.md)
