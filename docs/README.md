# UTinyCompiler

UTinyCompiler 是一款用 Rust 2024 实现的**纯粹原生多语言编译器基础设施**。

- **核心定位**：通过对称的**上游 `LanguageFrontend` SPI × 分层 HIR / 极简正交 SSA LIR 与中端优化管线 × 下游 `CodegenBackend` SPI（调用本机原生 `clang` / `cc` / `ld` / `ar`）**，从多语言源码完成离线依赖图分析、跨语言统一 ABI 静态校验、`rustc` 级严格诊断、增量并行构建与独立原生二进制/库产物输出。
- **不是胖虚拟机**：既有 `utiny-vm32-v1` / `utiny-vm64-v2` 完整保留为向后兼容基线，并重新定位为内置按需验证与审计引擎（Miri 级 UB 溯源、Loom 级并发调度探索与优化/后端黄金差分 Oracle），绝不演变为重型虚拟机平台。
- **不是 Agent Harness**：严格坚守纯编译器 CLI（`check` / `build` / `run` / `graph` / `--explain CODE`）与纯诊断格式（`short` / `human` / `json`），不内置任何 Harness Engine、Loop Engine、Agent 控制信封或自动改写磁盘源码能力。

## 当前演进状态（2026-12-03）

| 阶段 | 状态 | 核心能力 |
|---|---|---|
| **0.1–0.6** | **已验收（主分支基线）** | 9 个内置 profile（`c0-safe/0.1`、`go0/0.1`、`c11/0.2..0.3`、`go1/0.2..0.3`、`c23/0.4`、`go1.27/0.4`、`minilang/0.1`）、`LanguageFrontend` SPI、`rustc` 级严格静态检查、依赖图、波次并行与 Early Cutoff 缓存、6 个真实 GitHub C/Go 仓库差分通过 |
| **0.7** | **开发中（M0 已批准）** | `ADR-017` + Python 3.12+（`py3/0.1`）、ISO C++20/23（`cpp20/0.1`）、Rust 2024（`rust2024/0.1`）三语言高覆盖前端与虚拟标准库（共计 12 个 profile） |
| **0.8+（Phase 1–5）** | **M0 已批准（待 0.7 合流后启动编码）** | 按 `ADR-018` 与 `SPEC-NATIVE-001` 推进六大纵深支柱：原生 `CodegenBackend` SPI + `llvm-ir`（`.ll` → `clang`/`ld`）与 `c11-emit`（`.c` → `cc`/`ld`）、HIR → SSA LIR 分层与中端优化管线、跨语言统一 ABI 与原生 FFI、Query 红绿微粒度增量、过程间分析与内置 Miri/Loom 审计 |

- [CLI 快速入门](./quickstart.md)

## Workspace 结构

仓库使用 Cargo workspace 管理（Rust 2024，最低 Rust 1.85），根 package `utiny-compiler` 提供兼容 facade 与集成测试：

### 现行成员（0.1–0.7）
- `crates/utiny-core`：项目输入、不可变源码快照、离线工作区发现、数值契约与 `DiagnosticBag`
- `crates/utiny-ir`：`utiny.ir.v1` / `utiny.ir.v2`（含 `ADR-017` 扩展）、`.utmod`/`.utlib` IR 链接器、校验器与内置确定性验证引擎（VM / 未来 Miri·Loom Oracle）
- `crates/utiny-frontends`：组合根——`FrontendRegistry` 只留注册机制，`lib.rs` 回导出全部旧路径（[ADR-019](./decisions/adr/ADR-019-frontend-crate-split-and-module-boundaries.md)，2026-12-06 拆分）
- `crates/utiny-frontend-spi`、`crates/utiny-stdlib`、`crates/utiny-frontend-cpreproc`：`LanguageFrontend` SPI 契约与分析事实、虚拟核心标准库数据与内建 IR 模块、C 预处理器
- `crates/utiny-frontend-{c,go,minilang,python,cpp,rust}`：各语言前端。禁止的依赖边与「`src/` 下 `.rs` 文件不超过 300 行（登记豁免除外）」由 `tests/frontend_crate_layout.rs`（`TEST-LAYOUT-01…06`）随全量测试强制
- `crates/utiny-driver`：依赖图、波次并行调度、跨进程 Early Cutoff 缓存、诊断解释注册与编译会话编排
- `crates/utiny-cli`：对标 `rustc` 的纯编译器 `utiny` 命令行与 `short`/`human`/`json` 渲染器

### 0.8+ 基础设施演进成员（已由 `ADR-018` 批准规划）
- `crates/utiny-backend`（Phase 1）：对称下游 `CodegenBackend` SPI、`BackendRegistry`、`ToolchainDriver`（`clang`/`cc`/`ld`/`ar`）、`llvm-ir`（`.ll`）与 `c11-emit`（`.c`）后端及模块化按需静态运行时
- `crates/utiny-lir`（Phase 2）：极简正交 SSA 寄存器 LIR、`verify_lir_ssa`、`HIR → LIR` Lowering 与中端优化 `PassManager`
- `crates/utiny-query`（Phase 4）：红绿微粒度增量查询引擎（项签名 / 函数体 / HIR / LIR / `.o` 分层缓存）

## 核心文档导航

- **总纲与治理**：[项目宪法](./specs/constitution.md) · [实例与决策记录](./project/INSTANCE.md) · [规格总索引](./specs/README.md) · [未知项清单](./research/unknowns.md)
- **定位与架构**：[产品定位](./product/positioning.md) · [产品战略](./product/product-strategy.md) · [产品愿景](./product/00-product-vision.md) · [范围与路线图](./product/02-scope-and-roadmap.md) · [总体架构](./architecture/04-architecture-overview.md) · [技术计划](./architecture/plan.md)
- **关键架构决策（ADR）**：[ADR-015 纯编译器边界](./decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md) · [ADR-016 C23/Go1.27 对齐](./decisions/adr/ADR-016-c23-and-go127-standard-alignment.md) · [ADR-017 0.7 多语言扩展](./decisions/adr/ADR-017-ir-v2-polyglot-extensions.md) · [ADR-018 原生编译基础设施六大支柱总蓝图](./decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md) · [ADR-019 前端 crate 拆分与模块边界](./decisions/adr/ADR-019-frontend-crate-split-and-module-boundaries.md)
- **核心现行规格**：[SPEC-NATIVE-001 原生后端 Phase 1](./specs/SPEC-NATIVE-001.md) · [SPEC-SPI-001 前端 SPI](./specs/SPEC-SPI-001.md) · [SPEC-CHECK-001 严格静态检查](./specs/SPEC-CHECK-001.md) · [SPEC-STD-001 C23/Go1.27](./specs/SPEC-STD-001.md) · [SPEC-PY-001](./specs/SPEC-PY-001.md) · [SPEC-CPP-001](./specs/SPEC-CPP-001.md) · [SPEC-RUST-001](./specs/SPEC-RUST-001.md)
