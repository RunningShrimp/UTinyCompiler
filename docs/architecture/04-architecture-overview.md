# 总体架构

> 2026-12-03 修订：按 [ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md)（纯编译器回归）、[ADR-017](../decisions/adr/ADR-017-ir-v2-polyglot-extensions.md)（0.7 多语言扩展）与 [ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)（0.8+ 原生多语言编译器基础设施六大纵深支柱）统一架构基线。

## 架构定位：双 SPI 原生多语言编译器基础设施

UTinyCompiler 采用**对称双插件 SPI + 分层 IR + 原生工具链驱动**的纯编译器基础设施架构：
- **上游 `LanguageFrontend` SPI（已落地）**：语言无关地接入任意前端（C0/Go0/C11/Go1/C23/Go1.27/`minilang` 及开发中 `py3`/`cpp20`/`rust2024`），统一承接语法恢复、严格静态检查、`rustc` 级诊断与依赖图抽取；
- **中端分层 IR 与优化（0.8 Phase 2 落地）**：将高语义 **HIR**（承接 `utiny.ir.v2` 含 `ADR-017` 全特性）与极简正交 **SSA 寄存器 LIR（`utiny-lir`）** 解耦，在 LIR 上运行标准确定性优化 `PassManager`；
- **下游 `CodegenBackend` SPI + `ToolchainDriver`（0.8 Phase 1 落地）**：对称于前端 SPI，通过可审计、净化环境的本机原生工具链驱动（`clang` / `cc` / `ld` / `ar`）编译 `.ll` / `.c` 并按需链接极简模块化静态运行时（纯 C 零运行时），产出真正独立的原生可执行文件、`.o`、`.a` 与 `.dylib`/`.so`；
- **内置验证与审计引擎（非主运行虚拟机）**：既有 `utiny-vm64-v2` 保留向后兼容，并在架构上承担 **Miri 级内存 UB 溯源、Loom 级并发死锁探索** 以及 **`VM == Native(-O0) == Native(-O2)`** 差分验证 Oracle 职责。

## 端到端数据流

```mermaid
flowchart LR
  SRC["多语言源码 & 清单"] --> QRY["Driver / Query 增量与快照"]
  QRY --> FE["上游 SPI: LanguageFrontend<br/>(词法·恢复解析·类型/借用·严格检查)"]
  FE --> DIAG["rustc 级纯诊断<br/>(short / human / json)"]
  FE --> HIR["HIR (utiny.ir.v2 含 ADR-017)<br/>& 跨语言统一 ABI 校验"]
  HIR -- "按需: --miri / --explore-concurrency / Oracle" --> MIRI["内置验证引擎 (utiny-vm64-v2)<br/>UB 溯源 · DPOR 并发探索 · 差分真值"]
  HIR -- "主原生编译路径" --> LIR["Lowering → 极简 SSA LIR (utiny-lir)<br/>+ verify_lir_ssa + 优化 PassManager"]
  LIR --> BE["下游 SPI: CodegenBackend<br/>(llvm-ir .ll / c11-emit .c / wasm32)"]
  BE --> TC["ToolchainDriver<br/>(clang / cc / ld / ar + 按需 libutiny_rt_*.a)"]
  TC --> OUT["独立原生产物<br/>(exe / .o / .a / .dylib + DWARF)"]
```

## Workspace 模块契约与依赖方向

依赖方向严格单向无环：**`utiny-cli` → `utiny-driver` → `{utiny-frontends, utiny-backend, utiny-lir, utiny-query}` → `utiny-ir` → `utiny-core`**。前端绝不依赖后端或 CLI，后端绝不依赖任何语言前端 AST，验证引擎（VM）绝不反向污染原生代码生成。

前端内部自 2026-12-06（[ADR-019](../decisions/adr/ADR-019-frontend-crate-split-and-module-boundaries.md)）起同样单向分层：`utiny-frontends`（组合根）→ 语言 crate（`utiny-frontend-{c,go,minilang,python,cpp,rust}`）→ `utiny-frontend-cpreproc`（仅 `c` 与 `cpp` 依赖）→ {`utiny-stdlib`、`utiny-frontend-spi`} → `utiny-ir` → `utiny-core`。语言 crate 之间互不依赖，新 crate 不得依赖 `utiny-frontends`、`utiny-driver`、`utiny-cli`、`utiny-backend`、`utiny-lir`，由 `tests/frontend_crate_layout.rs`（`TEST-LAYOUT-01…06`）随全量测试强制。

| 模块 / Crate | 状态 | 输入 → 输出 | 核心职责与约束 |
|---|---|---|---|
| `utiny-core` | 现行 | 源码/清单/生态文件 → `Snapshot`、`WorkspaceSnapshot`、`DiagnosticBag` | 不可变源码快照、离线工作区发现、数值契约与纯诊断核心类型 |
| `utiny-ir` | 现行 | 验证前 IR → `VerifiedIr` / `VerifiedIrV2` / `.utmod` / `.utlib` / 验证结果 | `utiny.ir.v1`/`v2`（含 `ADR-017`）定义、强制校验器、确定性 IR 链接器与内置验证引擎（VM / 未来 Miri·Loom Oracle） |
| `utiny-frontends` | 现行（`ADR-019` 起为组合根） | `WorkspaceSnapshot` → `ModuleIrV2`/`ProgramIrV2`、`FrontendDependencyGraph`、诊断（经回导出的旧路径） | `FrontendRegistry` 的注册机制与全部旧路径的回导出；语言实现已迁入下列 crate，对外路径不变 |
| `utiny-frontend-spi` | 现行（`ADR-019`） | `WorkspaceSnapshot` → `AnalysisFacts`、依赖图 | `LanguageFrontend` SPI 契约、`ProfileDescriptor`、缓存 trait、依赖图算法 `graph::{find_cycles, topo_layers_deps_first}` |
| `utiny-stdlib` | 现行（`ADR-019`） | — | 离线虚拟核心标准库数据（头文件表与各语言 stdlib 源码，`resources/`）与内建 IR 模块构造 |
| `utiny-frontend-cpreproc` | 现行（`ADR-019`） | 源码文本 → 预处理结果、诊断 | C 预处理器与 `CStandardMode` |
| `utiny-frontend-{c,go,minilang,python,cpp,rust}` | 现行（`ADR-019`；Phase 4 抽离 `common/` 的规划不变） | `WorkspaceSnapshot` → `ModuleIrV2`/`ProgramIrV2`、诊断 | 12 个内置 profile 的语言实现与 C/Go 族适配器；彼此不依赖；`src/` 下 `.rs` 文件不超过 300 行（登记豁免除外） |
| `utiny-backend` | 0.8 Phase 1 新增 | `VerifiedIrV2`/`VerifiedModuleIrV2`（Phase 2 起消费 `VerifiedLir`）→ 原生 `exe`/`.o`/`.a`/`.dylib`/`.ll`/`.c` | `CodegenBackend` SPI、`BackendRegistry`、`ToolchainDriver`（`clang`/`cc`/`ld`/`ar`）、`llvm-ir`（主力）与 `c11-emit`（Phase 2）、DWARF 行表与按需 `libutiny_rt_*.a` |
| `utiny-lir` | 0.8 Phase 2 新增 | HIR → 经 `verify_lir_ssa` 校验与优化后的 SSA LIR | 极简正交 SSA 寄存器 IR、支配树、`mem2reg`/SCCP/DCE/GVN/LICM/Inline/逃逸分析与跨模块死码裁剪 |
| `utiny-query` | 0.8 Phase 4 新增 | 快照差异与查询键 → 红绿复用决策与持久化缓存项 | 细粒度增量查询图（签名/函数体/HIR/LIR/`.o` 级缓存），严守与 `--full --jobs 1` 字节/语义等价 |
| `utiny-driver` | 现行 | `ProjectInput` + 纯编译选项 → 诊断报告、依赖图、原生或 `.utir` 产物 | 统一编排前后端 SPI、依赖图波次并行（`rayon`）、跨进程缓存与 `ExplainRegistry` |
| `utiny-cli` | 现行 | 标准命令行参数 → 退出码与 `short`/`human`/`json` 诊断输出 | 纯编译器 CLI（`check`/`build`/`run`/`graph`/`--explain`），零 Agent/Harness 协议字段 |

## 双模式确定性边界

1. **离线确定性模式**（`check`、`graph`、`--explain`、`build --emit llvm-ir`、`build --target utiny-vm64-v2`、`run --artifact`、未来 `--miri`）：严格离线、零外部进程，保证 `--jobs N` 与跨进程暖缓存同 `--full --jobs 1` 字节级一致。
2. **原生工具链模式**（显式 `build --target native`）：通过 `ToolchainDriver` 在净化环境（`LC_ALL=C`/`TZ=UTC`/`SOURCE_DATE_EPOCH=0`）调用可审计的本机 `clang`/`cc`/`ld`/`ar`，模块 `.ll`/`.c` 顺序与产物严格确定性排序，失败绝不发布残缺二进制。

## 新前端与新后端接入契约

- **接入新语言前端**：仅实现 `LanguageFrontend` Trait 并在 `FrontendRegistry` 注册，即可零侵入获得严格诊断渲染、依赖图、波次并行、增量缓存、原生编译与 Miri 审计能力（详见 [SPEC-SPI-001](../specs/SPEC-SPI-001.md)）。
- **接入新代码生成后端**：仅实现 `CodegenBackend` Trait 并在 `BackendRegistry` 注册，消费经校验的统一 IR，即可服务全部已注册语言前端（详见 [SPEC-NATIVE-001](../specs/SPEC-NATIVE-001.md)）。
