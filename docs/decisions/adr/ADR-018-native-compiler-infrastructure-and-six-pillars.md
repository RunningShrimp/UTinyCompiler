# ADR-018：0.8+ 原生多语言编译器基础设施总蓝图（六大纵深支柱、双 SPI 架构与原生工具链协同）

- 状态：**M0 已批准（2026-12-03，用户书面确认 `approve_m0_freeze` + `wait_v07_commit_first`；待 `0.7` 合流后启动 Phase 1 M1 编码）**
- 演进基线：完整承接并构建于 `0.1–0.6`（9 个已验收内置 profile）与开发中 `0.7`（[ADR-017](./ADR-017-ir-v2-polyglot-extensions.md)、[SPEC-PY-001](../../specs/SPEC-PY-001.md)、[SPEC-CPP-001](../../specs/SPEC-CPP-001.md)、[SPEC-RUST-001](../../specs/SPEC-RUST-001.md)，共计 12 个 profile）之上，**对 0.7 开发中代码与既有产物保持 100% 零冲突、零破坏、零回归**。
- 关联规格：[SPEC-NATIVE-001](../../specs/SPEC-NATIVE-001.md)（Phase 1）、[SPEC-SPI-001](../../specs/SPEC-SPI-001.md)、[SPEC-CHECK-001](../../specs/SPEC-CHECK-001.md)、[SPEC-LINK-001](../../specs/SPEC-LINK-001.md)、[SPEC-GRAPH-001](../../specs/SPEC-GRAPH-001.md)、[SPEC-INC-001](../../specs/SPEC-INC-001.md)
- 关联宪法：[docs/specs/constitution.md](../../specs/constitution.md)（新增 `C8.7` 原生编译器基础设施演进范围，坚守 `C3` 纯编译器定位与 `R5` 零未批新增第三方 Rust crate）

---

## 1. 上下文与战略定位转向

经过 `0.1–0.7` 演进，`UTinyCompiler` 已经具备多语言 `LanguageFrontend` SPI、`rustc` 级严格静态检查、依赖图分析、波次并行、跨进程 `InterfaceDigest` Early Cutoff 增量缓存以及面向 12 个 profile 的 `utiny.ir.v2` 与 `utiny-vm64-v2`。但从系统定位来看，继续把“确定性解释器（VM）”作为唯一主执行目标会面临三个天花板：

1. **胖虚拟机膨胀风险**：所有语言特性直接压入单一高语义 IR 与解释器，导致运行时吞吐受限于 `match` 解释循环，且难以脱离 `utiny` 运行或直接链接系统原生生态库（`libc`/POSIX/第三方 `.a`/`.so`/`.dylib`）；
2. **缺少标准中端变换与代码生成层**：尚无类似 LLVM/MLIR 的分层降级（HIR → SSA LIR）与中端优化 Pass 管线；
3. **跨语言与增量粒度天花板**：虽然多语言共享同一强类型 IR，但仍按单语言 profile 隔离链接，且增量复用停留在文件/模块级而非 Query 微粒度级。

本 ADR 确立 **`UTinyCompiler 0.8+` 原生多语言编译器基础设施总蓝图**：
- **核心定位升级**：以**上游 `LanguageFrontend` SPI × 分层 IR（HIR → SSA LIR） × 中端 SSA 优化管线 × 下游 `CodegenBackend` SPI + 原生工具链驱动（`clang`/`cc`/`ld`/`ar`）**为主干，成为可产出真实原生可执行文件、目标文件、静态/动态库的纯编译器基础设施；
- **VM 角色重新定位**：保留既有 `utiny-vm32-v1` 与 `utiny-vm64-v2` 100% 向后兼容，同时在架构上将 `utiny-vm64-v2` 从“唯一主执行目标”升级定位为**内置按需验证引擎（Miri 级 UB 溯源审计 + Loom 级并发调度探索 + 优化/原生后端黄金差分 Oracle）**，绝不向“胖虚拟机”方向滑落。

---

## 2. 总体分层架构与六大纵深支柱映射

```text
                       多语言源码 (C0/C11/C23 · Go0/Go1/Go1.27 · minilang · Python · C++20 · Rust2024)
                                                       │
                                                       ▼
 ┌───────────────────────────────────────────────────────────────────────────────────────────────────┐
 │ 支柱 6 · Query 红绿增量引擎 (utiny-query) + 前端公共设施 (utiny-frontends/common)                  │
 │         + 上游 SPI: LanguageFrontend / FrontendRegistry (12 内置 profile，零侵入接入)               │
 └─────────────────────────────────────────────────────┬─────────────────────────────────────────────┘
                                                       ▼
 ┌───────────────────────────────────────────────────────────────────────────────────────────────────┐
 │ 支柱 1 · HIR 层 (承接 utiny.ir.v2 含 ADR-017 全特性：高语义类型、Span、作用域、接口、异常、借用)    │
 └──────────────────────────────┬──────────────────────────────────────────┬─────────────────────────┘
                                │ (按需验证 / 审计路径)                     │ (主原生编译路径)
                                ▼                                          ▼
 ┌──────────────────────────────────────────────────┐  ┌─────────────────────────────────────────────┐
 │ 支柱 5 · 深度静态分析 & 内置 Miri/Loom 审计引擎   │  │ 支柱 1 · HIR → LIR Lowering                 │
 │  · 过程间空指针/越界/未初始化/污点/别名分析        │  │  utiny-lir: 极简正交 SSA 寄存器 IR          │
 │  · utiny check --miri (alloc→free→use 全溯源)    │  │  (标量/指针/内存/布局/调用/显式 unwind 边)   │
 │  · utiny check --explore-concurrency (DPOR)      │  └──────────────────────┬──────────────────────┘
 │  · 黄金 Oracle: VM == Native(-O0) == Native(-O2) │                         ▼
 └──────────────────────────────────────────────────┘  ┌─────────────────────────────────────────────┐
                                                       │ 支柱 2 · 中端 SSA 优化管线 (PassManager)     │
                                                       │  mem2reg · SCCP · DCE · CSE/GVN · LICM      │
                                                       │  函数内联 · 逃逸分析(堆转栈) · 跨模块 DCE    │
                                                       │  每步强制 verify_lir_ssa + 差分验证          │
                                                       └──────────────────────┬──────────────────────┘
                                                                              ▼
                                                       ┌─────────────────────────────────────────────┐
                                                       │ 支柱 4 · 跨语言统一 ABI (utiny.abi.v1)      │
                                                       │  多语言混编静态校验 · 统一依赖图 · 原生 FFI  │
                                                       └──────────────────────┬──────────────────────┘
                                                                              ▼
                                                       ┌─────────────────────────────────────────────┐
                                                       │ 支柱 3 · 下游 SPI: CodegenBackend           │
                                                       │  + ToolchainDriver (clang / cc / ld / ar)   │
                                                       │  ├─ llvm-ir (.ll) → clang/ld → 原生产物(主力)│
                                                       │  ├─ c11-emit (.c) → cc/gcc/ld → 原生(兜底)  │
                                                       │  ├─ wasm32 (.wasm) → wasm-ld (Phase 5)      │
                                                       │  └─ (远期) 原生 .o → 仅调 ld/lld            │
                                                       │  + 模块化按需静态库 libutiny_rt_{core,go,poly}.a │
                                                       └─────────────────────────────────────────────┘
```

### 六大纵深支柱职责与核心不变量

| 支柱 | 对应方向 | 核心职责与产出 | 关键不变量 |
|---|---|---|---|
| **支柱 1** | IR 分层架构重构 | 将高语义 HIR（兼容 `utiny.ir.v2` 含 `ADR-017`）与极简正交 **SSA 寄存器 LIR（`utiny-lir`）** 解耦；高层特性（`TaggedEnum`、闭包、接口派发、`CleanupPush`/`TryPush`）经显式 Lowering Pass 降级为极简 LIR | `verify_lir_ssa` 强制支配性、SSA 单赋值、Phi 前驱一致性、显式类型布局，零遗留未降级高层语法糖 |
| **支柱 2** | 中端 SSA 优化管线 | 基于 `utiny-lir` 构建可插拔 `PassManager`：`mem2reg`（支配树与支配边界）、SCCP、DCE、CSE/GVN、LICM、函数内联、逃逸分析（安全堆转栈）与跨模块全程序死符号裁剪 | 任一 Pass 前后 `verify_lir_ssa` 必过；`VM(Oracle) == Native(utiny -O0) == Native(utiny -O2)` 自动差分零语义漂移 |
| **支柱 3** | 下游 `CodegenBackend` SPI 与原生工具链 | 对称于 `LanguageFrontend` 新增 `CodegenBackend` SPI + `BackendRegistry` + `ToolchainDriver`；Phase 1 交付主力 **`llvm-ir`（现代不透明指针 `ptr` `.ll` → 调 `clang`/`ld`/`ar`）**、模块化按需静态库 `libutiny_rt_*.a` 与 DWARF 源码行号；Phase 2 补齐 **`c11-emit`（`.c` → `cc`/`gcc`/`ld`）**；Phase 5 延伸 `wasm32` / 直接 `.o` | 纯 Rust `std` 零新增第三方 crate（R5）；纯 C11/C23 在 `--safety-checks off` 下实现**零运行时依赖**直链系统 `libc`；外部工具路径/版本/参数全量可审计 |
| **支柱 4** | 跨语言统一 ABI 与原生 FFI | 定义 `utiny.abi.v1` 规范跨语言类型布局与调用契约，允许单工作区混编 C/Go/Rust/C++/Python 模块，链接期执行跨语言静态签名校验与双端源码报错；开放 `-L`/`-l`/系统头文件与 C ABI `extern` 原生库链接 | 跨语言边界零静默布局错配；混合工程同样满足 `--jobs N` 与 Early Cutoff 增量等价 |
| **支柱 5** | 深度静态分析与内置 Miri/Loom 审计 | 基于 HIR/LIR 升级**过程间分析**（跨函数空指针/越界/未初始化/污点/别名）；将 `utiny-vm64-v2` 正式封装为 `utiny check --miri`（`alloc → free → use` 全生命周期 UB 溯源）与 `utiny check --explore-concurrency`（有界 DPOR 并发调度探索与可回放死锁轨迹） | 诊断输出严格遵守 `diagnostic-json.schema.json`（零 Agent/Harness 控制信封字段） |
| **支柱 6** | Query 红绿增量引擎与前端公共设施 | 将增量复用从 `.utmod` 级演进为 **Query 微粒度红绿增量**（项签名 / 函数体 / HIR / LIR / `.o` 分层缓存）；抽离 `utiny-frontends/common`（作用域符号表、恢复解析骨架、通用 CFG/数据流分析、通用单态化引擎），瘦身现有单体前端文件 | 任意微粒度 Query 暖编译结果与 `--full --jobs 1` 严格语义/字节级等价 |

---

## 3. 双模式确定性边界（宪法 C4 / C5 与原生工具链协同契约）

为消除“严格离线确定性”与“调用宿主原生 `clang`/`cc`/`ld`”之间的张力，本 ADR 将编译器的执行契约明确划分为两种显式模式：

1. **纯离线确定性模式（默认 `check`、`graph`、`--explain`、`build --target utiny-vm64-v2`、`run --artifact`、`check --miri`）**：
   - **严禁启动任何外部进程**、严禁读取宿主系统头文件或环境变量；
   - 保持现有 `--jobs N` 与跨进程暖缓存同 `--full --jobs 1` **100% 字节级等价**。
2. **原生工具链驱动模式（显式 `build --target native` / `--backend llvm-ir|c11-emit`）**：
   - 允许通过 `ToolchainDriver` 调用显式探测或用户指定的本机原生工具（`clang`/`cc`/`ld`/`ar`，支持 `--cc`/`--linker`/`--sysroot`/`--target-triple` 覆盖）；
   - **最大可复现约束**：
     - 剥离宿主机无关环境变量，固定注入 `LC_ALL=C`、`TZ=UTC`、`SOURCE_DATE_EPOCH=0`；
     - 所有前端产出的 `.ll`/`.c` 与模块顺序严格按规范 `module_id` / 符号字典序稳定输出（`--jobs 1/2/4/8` 产出的 `.ll` 与 `.o` 字节级一致）；
     - 编译参数固定规范排序，传递平台支持的确定性归档与调试路径重映射参数（如 `-ffile-prefix-map`、无时间戳归档）；
     - 失败绝不发布目标原生二进制（沿用原子临时文件发布机制）；
     - 严禁污染 `diagnostic-json.schema.json`：工具链失败统一转译为标准纯编译器诊断码（`E-NATIVE-*`），走统一的 `short`/`human`/`json` 渲染器。

---

## 4. 模块化静态运行时设计（拒绝“胖虚拟机”）

原生构建产出的是**独立原生可执行文件 / `.a` / `.dylib`（`.so`）**，运行期零依赖 `utiny` 二进制本身。对于超越纯 C ABI 的语言特性，采用类似 `libgcc` / Go runtime / Rust `core` 的**按需分层静态 C11 运行时归档**（源码内嵌于 `crates/utiny-backend/runtime/`，按 `(runtime_src_digest, cc_fingerprint, target_triple)` 懒编译并缓存在 `<cache-dir>/v4/rt/`）：

| 静态归档 | 链接触发条件（全自动按需拉取） | 职责范围 |
|---|---|---|
| **无（零运行时）** | 纯 C11/C23（或纯标量 `minilang`）且 `--safety-checks off` | 直接调用系统 `libc`（或纯 `main` 返回码），产物与 `clang` 同级轻量 |
| `libutiny_rt_core.a` | `--safety-checks on`（默认）或使用 `StdlibBuiltinOp` / 陷阱诊断 | 确定性越界/空指针/除零/有符号溢出陷阱、基础打印/格式化与统一 `abort` 报告 |
| `libutiny_rt_go.a` | IR 使用 `Slice` / `String` / `Map` / `Interface` / `Chan` / `Spawn` / `Defer` / `Panic` | 轻量切片、有序映射、接口派发、确定性单线程协作式协程与通道、defer/panic 展开 |
| `libutiny_rt_poly.a` | IR 使用 `ADR-017` 0.7 扩展原语（`Rc` / `RefCell` / `TryPush`·`ThrowAt`·`CleanupPush` / `DynValue`·`DetBigInt`） | 原生引用计数、运行期借用校验、基于 `setjmp`/`longjmp` 或 Itanium/DWARF 的结构化异常/RAII 清理链、原生 `DetBigInt` 与动态容器 |

> **关键设计红线**：上述运行时库仅提供最小原生 ABI 支撑，**不包含**任何字节码解释器、IR 解析器或虚拟机循环；每个归档仅在 IR 静态扫描确认使用了对应原语时才加入 `ld`/`clang` 链接参数。

---

## 5. 五阶段实施路线与与 0.7 并行隔离策略

| 阶段 | 目标与覆盖支柱 | 独立可验收成果 | 与开发中 0.7 的隔离边界 |
|---|---|---|---|
| **Phase 1（0.8-P1，[SPEC-NATIVE-001](../../specs/SPEC-NATIVE-001.md)）** | **支柱 3 起步**：新增 `crates/utiny-backend`（`CodegenBackend` SPI、`BackendRegistry`、`ToolchainDriver`、`llvm-ir` `.ll` 后端、DWARF 行号、模块化 `libutiny_rt_*.a`）+ `utiny-driver`/`utiny-cli` 接入 `--target native` | 既有 6 个锁定 SHA GitHub C11/Go 仓库直接编译为脱离 `utiny` 独立运行的 macOS arm64 原生二进制，`Native == VM == clang/go` 逐字节一致；`lldb` 可按行断点 | **完全隔离**：新代码主要位于独立 crate `crates/utiny-backend`，对 `utiny-ir/v2` 只读消费（对 `ADR-017` 新增指令预留模块化 lowering 钩子，0.7 合入后自动打通原生编译） |
| **Phase 2（0.8-P2）** | **支柱 1 + 支柱 2 + 支柱 3 扩展**：新增 `crates/utiny-lir`（极简正交 SSA 寄存器 IR + `verify_lir_ssa`）、`HIR → LIR` Lowering、`PassManager`（`mem2reg`/SCCP/DCE/GVN/LICM/Inline/逃逸分析/跨模块裁剪）、第二后端 `c11-emit`（`.c` → `cc`/`gcc`/`ld`） | 跑通 **`VM(Oracle) == Native(utiny -O0) == Native(utiny -O2)`** 自动差分验证；双后端（`llvm-ir` + `c11-emit`）通过 `backend_spi_contract` 契约门 | 在 0.7 稳定合流后开展，将全部 12 个 profile 统一纳入 `HIR → LIR` 主干 |
| **Phase 3（0.9-P3）** | **支柱 4**：`utiny.abi.v1` 跨语言统一接口契约、单工作区多语言混编（C + Go + Rust + C++ + Python）、跨语言静态类型/布局校验与双端源码诊断、原生外部库 FFI 链接（`-L`/`-l`/系统头文件/`extern`） | 至少 3 组跨语言真实混编原生二进制工程（如 `C + Go`、`Rust + C`、`C++ + C`）与真实系统 `libc`/POSIX 调用验收全绿 | 扩展 `WorkspaceSnapshot` 混合清单（完全兼容单语言旧清单） |
| **Phase 4（0.9-P4）** | **支柱 6**：新增 `crates/utiny-query` 红绿微粒度增量查询引擎（签名 / 函数体 / HIR / LIR / `.o` 分层复用）+ 抽离 `utiny-frontends/common` 重构单体大文件 | 大工程单函数私改增量延迟显著低于模块级基线，且与 `--full --jobs 1` 字节等价；单体前端文件完成模块化拆分 | 内部重构，外部 CLI 与诊断契约 100% 零回归 |
| **Phase 5（1.0-P5）** | **支柱 5 + 支柱 3 远期延伸**：过程间静态分析、`utiny check --miri`（全生命周期 UB 溯源）、`utiny check --explore-concurrency`（DPOR 并发调度探索与轨迹回放）、`wasm32`（`wasm-ld`）与可选直接 `.o` 后端评估 | 形成完整的 1.0 原生多语言编译器基础设施与五大发布门 | 若引入第三方原生 `.o` 编码库（如 Cranelift），须另行触发 R5 人工书面审批 |

---

## 6. 备选方案对比（Phase 1 原生后端策略）

| 方案 | 做法 | 优点 | 缺点 | 裁决 |
|---|---|---|---|---|
| **方案 A（推荐主力）** | 纯 Rust `std` 发射现代不透明指针 LLVM IR（`.ll` + DWARF 元数据），由 `ToolchainDriver` 调用本机 `clang -x ir -c` 与 `clang`/`ld` 链接，Phase 2 补 `c11-emit`（`.c` → `cc`/`gcc`/`ld`） | ① **零新增 Cargo 依赖（R5）**，不绑定 LLVM C++ ABI；<br>② 精确表达整型溢出/精确位宽/对齐/unwind/DWARF，无 C UB 风险；<br>③ 经本机实测，macOS 默认 CLT `Apple clang 21.0.0` 直接原生支持 `.ll` 编译与链接，无需安装 `opt`/`llc`/`lld`；<br>④ Phase 2 补 `c11-emit` 后同时覆盖纯 `gcc` 环境 | 宿主未装 `clang` 时 Phase 1 不可用（Phase 2 `c11-emit` 补齐） | **采用（用户于 2026-12-03 选定 `llvm_ir_then_c11`）** |
| 方案 B | 通过 `llvm-sys` / `inkwell` FFI 链接本机 LLVM C++ 动态库 | 可在进程内调 LLVM Pass | 严重违反 R5 零未批依赖；跨 macOS/Linux LLVM 版本地狱、构建耗时与二进制体积暴增 | 拒绝 |
| 方案 C | 仅做可移植 C11（`.c` → `cc`/`ld`） | 宿主覆盖最广 | 需大量绕开 C UB 与 strict aliasing；异常处理与精准 DWARF/协程映射能力弱于 `.ll` | 作为 Phase 2 第二后端互补 |
| 方案 D | Phase 1 直接手写或引入 Cranelift 发射 Mach-O/ELF `.o` | 仅依赖系统 `ld` | 引入 Cranelift 违反 R5 且生态依赖重；纯手写多架构指令选择+寄存器分配+重定位延缓基础设施闭环 | 延期至 Phase 5 独立评估 |

---

## 7. 宿主原生工具链实测探测快照（2026-12-03，Darwin 27.0.0 arm64）

以下为本机实时探测结果（来源：2026-12-03 本地 Shell 探针）：

| 工具 | 状态 | 路径 | 实测版本 / 关键能力 |
|---|---|---|---|
| `clang` | **就绪** | `/usr/bin/clang` | `Apple clang version 21.0.0 (clang-2100.4.1.1)`；实测 `clang -S -emit-llvm` 输出现代不透明指针 `ptr` IR、`target triple = "arm64-apple-macosx27.0.0"`，可直接以 `-x ir` 编译 `.ll` 并驱动 `ld` 链接 |
| `cc` / `clang++` | **就绪** | `/usr/bin/cc`、`/usr/bin/clang++` | `Apple clang version 21.0.0`（可用于编译内嵌 C11 `libutiny_rt_*.a`） |
| `ld` | **就绪** | `/usr/bin/ld` | `ld-27106.1`（支持 `arm64`/`arm64e`/`x86_64` 等架构） |
| `ar` | **就绪** | `/usr/bin/ar` | BSD `ar`（支持打包 `.a` 静态归档） |
| `lldb` | **就绪** | `/usr/bin/lldb` | `lldb-2103.0.34.407`（可用于验证 Phase 1 `--debug` DWARF 源码行号断点） |
| `opt` / `llc` / `lld` / `wasm-ld` | **未安装** | — | macOS CLT 默认不包含上述独立 LLVM 子工具；**架构裁决：`ToolchainDriver` 绝不强依赖 `opt`/`llc`/`lld`，直接经由 `clang` 完成 `.ll → .o → 链接`** |

Linux x86_64 / aarch64 环境下的上游 LLVM `clang`、GNU `gcc`、`ld.bfd`/`lld` 实测数据当前登记为 `UNKNOWN`（见 `docs/research/unknowns.md` `U19`）。
