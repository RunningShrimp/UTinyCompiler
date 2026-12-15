# 能力范围与版本路线图

> 2026-12-03 修订：反映 `0.1–0.6` 已验收基线、开发中 `0.7` 多语言扩展与已批准的 `0.8+` 原生多语言编译器基础设施五阶段路线图（详见 [ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md) 与 [宪法 C8](../specs/constitution.md)）。

## 已交付基线（0.1–0.6，已验收并保持零回归）

| 版本 | 核心交付 | 验收基线 |
|---|---|---|
| **0.1 · P0 基线** | `c0-safe/0.1`、`go0/0.1`、`utiny.ir.v1`、`utiny-vm32-v1`、快照与基础增量 | Compiler oracle、208 项基础测试、覆盖率 94.75% |
| **0.2 · 全量类型与 VM64** | `c11/0.2`、`go1/0.2`、`utiny.ir.v2`、`utiny-vm64-v2`（句柄+代际内存模型、动态派发、单线程确定性协程/通道） | 251/251 测试通过，200 步全类型增量等价 |
| **0.3 · 工程化多模块** | 离线发现（`go.mod`/`compile_commands.json`）、C11 预处理器、Go 多包 `init()`、`.utmod`/`.utlib` IR 链接器、虚拟标准库、`utiny graph`、波次并行（`rayon`）与跨进程 Early Cutoff 缓存 | 6 个锁定 SHA GitHub C11/Go 真实项目差分全绿；50 模块大工程压测通过 |
| **0.4–0.5 · 纯编译器回归与严格静态检查** | 彻底剥离 Harness/Loop/Agent 编排层（[ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md)）；落地 `LanguageFrontend` SPI + `minilang/0.1` 零侵入证明；落地 `SPEC-CHECK-001` `rustc` 级严格静态检查、三格式渲染与 100% `--explain` | 纯编译器四道发布门全绿；全仓错误/警告码 100% 覆盖 |
| **0.6 · 最新语言标准对齐** | `c23/0.4`（ISO/IEC 9899:2024）与 `go1.27/0.4`（Go 1.22–1.27 含 `defer`/`panic`/`recover`、泛型方法、range-over-func） | `v06_c11_c23_standards` 11/11、`v06_go_core_127_standards` 10/10 全绿 |

## 当前开发中（0.7 · 三语言高覆盖前端）

| 版本 | 范围与规格 | 状态 |
|---|---|---|
| **0.7 · 多语言扩张** | 按 `ADR-017`、`SPEC-PY-001`、`SPEC-CPP-001`、`SPEC-RUST-001` 交付 `py3/0.1`、`cpp20/0.1`、`rust2024/0.1` 及 9 个锁定 SHA GitHub 仓库差分验收（共 12 个内置 profile） | M0 已批准，编码推进中 |

## 已批准演进路线（0.8–1.0 · 原生多语言编译器基础设施六大纵深支柱）

> 按用户 2026-12-03 书面裁决（`approve_m0_freeze` + `llvm_ir_then_c11` + `wait_v07_commit_first`），待 `0.7` 合流后分五阶段顺序实施：

| 阶段 | 覆盖支柱 | 核心交付物 | 关键验收门槛 |
|---|---|---|---|
| **0.8 Phase 1**（[SPEC-NATIVE-001](../specs/SPEC-NATIVE-001.md)） | **支柱 3 起步**：下游 SPI 与原生后端 | 新增 `crates/utiny-backend`：`CodegenBackend` SPI、`BackendRegistry`、`ToolchainDriver`（`clang`/`cc`/`ld`/`ar`）、现代不透明指针 `llvm-ir`（`.ll`）后端、DWARF 行表、模块化按需静态运行时（纯 C 零运行时）、per-module `.o` 缓存 | 既有 6 个 GitHub C11/Go 仓库直接产出独立原生二进制，`Native == VM == clang/go` 逐字节一致；`lldb` 行号断点实测通过 |
| **0.8 Phase 2** | **支柱 1 + 支柱 2 + 支柱 3 扩展** | 新增 `crates/utiny-lir`（极简正交 SSA 寄存器 IR + `verify_lir_ssa`）、`HIR → LIR` Lowering、中端优化 `PassManager`（`mem2reg`/SCCP/DCE/GVN/LICM/Inline/逃逸分析/跨模块裁剪）与第二后端 `c11-emit`（`.c` → `cc`/`gcc`/`ld`） | `VM(Oracle) == Native(-O0) == Native(-O2)` 全自动差分验证零偏差；双后端通过 `backend_spi_contract` |
| **0.9 Phase 3** | **支柱 4**：跨语言 ABI 与原生 FFI | `utiny.abi.v1` 跨语言强类型接口契约、单工作区多语言混编（C/Go/Rust/C++/Python）、跨语言双端源码报错与统一依赖图、原生外部库链接（`-L`/`-l`/系统头文件/`extern`） | 至少 3 组跨语言原生混编工程与真实系统 `libc`/POSIX 链接验收全绿 |
| **0.9 Phase 4** | **支柱 6**：Query 增量与前端重构 | 新增 `crates/utiny-query` 红绿微粒度增量查询引擎（签名/函数体/HIR/LIR/`.o` 级复用）+ 抽离 `utiny-frontends/common` 瘦身单体前端 | 单函数私改增量延迟显著优于模块级基线，与 `--full --jobs 1` 严格等价 |
| **1.0 Phase 5** | **支柱 5 + 支柱 3 远期延伸** | 过程间静态分析、`utiny check --miri`（全生命周期 UB 溯源）、`utiny check --explore-concurrency`（DPOR 并发死锁探索与可回放轨迹）、`wasm32`（`wasm-ld`）与可选直接 `.o` 后端评估 | 完整五大纯编译器发布门全绿，工作区覆盖率 ≥ 80% |

## 明确不做与职责边界（长期红线）

| 能力 | 归属与决策依据 |
|---|---|
| 将 VM 扩建成重型通用语言运行虚拟机（托管 GC 平台/字节码分发生态） | **明确不做**。生产执行走原生工具链（`clang`/`cc`/`ld`）；内置 VM 仅作为兼容基线与 Miri/Loom 验证审计 Oracle |
| 自动改写磁盘源码、LLM 推理、任务规划、Harness/Loop Engine、Agent 专用控制信封 | **明确不做**（宪法 C3 / C8.5）。由外部工具消费标准 CLI 与纯诊断 NDJSON 完成 |
| MCP Server、IDE 产品、常驻 LSP/守护进程、在线包管理拉包 | **明确不做**。保持单机纯编译器 CLI 与可嵌入 Rust 库形态，离线分析零联网依赖 |
| 未经人工书面批准引入第三方 Rust crate（含 `llvm-sys`/`cranelift` 等） | **严格禁止**（宪法 C6 / R5）。Phase 1–4 全程纯 Rust `std` + 既有 4 依赖；Phase 5 如评估 Cranelift 须另行书面审批 |
