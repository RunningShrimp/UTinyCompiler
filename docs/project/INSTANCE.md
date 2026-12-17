<!-- SuperProject template v0.1.0 -->
# 实例记录（INSTANCE.md）— 活体状态首页

本文件是项目的活体状态首页：只保留当前版本与各阶段状态、Gate 审批表、现行生效规格索引、活跃约束与 UNKNOWN 链接，章节号唯一。完整历史验收流水（原第一~四十一节，981 行 / 212,054 字符）已于 2026-12-09 经 T15（ADR-018 DAG OPT-02）无损归档至 [instance-ledger-2026-12.md](../archive/instance-ledger-2026-12.md)；查阅历史决策、逐里程碑验收数字与过程证据以归档件为准，本文件不再承载历史流水。

- PROJECT_CODE: SuperProject
- PROJECT_NAME: UTinyCompiler
- INPUT_SOURCE: 现有项目一句话初始化指令 + 只读探测
- GEN_DATE: 2026-12-01T07:41:54Z

## 一、当前版本与各阶段状态

| 阶段 | 范围 | 状态 | 证据锚点 |
|---|---|---|---|
| 0.1–0.2 | C0/Go0 双语言编译器、类型系统 v2（M1–M6） | 已验收 | 归档件第 2–11 节 |
| 0.3–0.7 | 工程化升级、严格静态检查、平台化、C23/Go 1.27 标准对齐、三语言高覆盖扩展 | 已验收 | 归档件第 12–23 节 |
| 0.8 Phase 1 | 原生代码生成：llvm-ir 后端、DWARF、M1–M4 及剩余边界 | 已验收 | 归档件第 21–33 节 |
| 0.8 Phase 2 | SSA LIR、PassManager、c11-emit、九 crate 拆分（ADR-019/020/021） | 已验收（563 测试基线） | 归档件第 34–40 节 |
| Phase 3 | SPEC-ABI-001（utiny.abi.v1）M0 批准 draft.27、P3.1a–ac 边界全景、P3.2a–f 混编引擎与 manifest v2 discovery | 已闭（892 测试基线） | 归档件第 41 节 + `docs/acceptance/evidence/adr-018-*` |
| Phase 4 | utiny-query 红绿微粒度、五层查询门面、Session 接线（P4.1–P4.4） | 出口达成 | `docs/acceptance/evidence/` |
| Phase 5 | `--miri` UB 分类/溯源、并发调度探索、wasm32 第三 ABI 目标（P5.1a–h） | 已闭 | `docs/acceptance/evidence/` |
| 旅程阶段 6 | AI 友好化 DAG：T14 CI 发布门、T16 harness 防护、T15 本任务 | 进行中（T14/T16 已闭；T17 受阻本机无 docker；T18+ 未启） | `docs/architecture/post-adr-018-ai-optimization-dag.md`、`docs/tasks/tasks.md` |

现行分支 `refactor/driver-process-launcher`；全量门禁基线 143 结果块 / 892 passed / 0 failed / 1 ignored（2026-12-09 实测）；fmt、clippy `-D warnings`、双布局测试、self-check 全绿。

## 二、八道 Gate 审批表（G1 / G1.5 / G2 / G3 / G3.5 / G4 / G5 / G5.5，原编号不重排）

| Gate | 产出 | 状态 | 确认人 | 确认时间 |
|---|---|---|---|---|
| G1 | ../research/ 调研摘要、四层记录、竞品证据矩阵、UNKNOWN 清单 | 已确认 | 用户 | 2026-12-01 |
| G1.5 | `../product/` 十份产出（定位 / 价值主张 / 战略三段 / 主题路线图 / PRD / 指标树 / 实验设计 / GTM / 前置映射 / README） | 已确认 | 用户 | 2026-12-01 |
| G2 | .../specs/constitution.md + ../specs/ 规格树（EARS / Given-When-Then / 五层 / 本期不做 / 验收人 / OMTM） | 已确认 | 用户 | 2026-12-01 |
| G3 | ../architecture/plan.md（技术方案 / 依赖方向 / 限界上下文） | 已确认 | 用户 | 2026-12-01 |
| G3.5 | `../design/` 七份产出 + 可追溯矩阵 | 已确认 | 用户 | 2026-12-01 |
| G4 | ../tasks/tasks.md + Analyze 核对结果 + AGENTS.md + 工具适配 + 技能裁剪 + validation-matrix + 书单映射核对 + 背诵测试 | 已确认 | 用户 | 2026-12-01 |
| G5 | CI + Hooks + pre-commit + lint / 静态分析 / 测试 / 覆盖率阈值 | 已确认 | 用户 | 2026-12-01 |
| G5.5 | `../coding/` 九份产出 + 运行时技能挂载 | 已确认 | 用户 | 2026-12-01 |

各 Gate 按用户确认结果推进。G5.5 已确认后允许进入实现阶段，业务代码仍须遵守已确认规格、详细设计、TDD 和门禁要求。未实际运行的命令、测试和发布证据不得写成通过。

### c11-native/0.5 内联汇编 profile 批准记录（2026-12-14）

L2 全树探针（docs/acceptance/kernel-l2-tree-report.md，2026-12-14）实测 24,218/33,272 TU 终止于内联汇编的结构性拒绝（`asm_inline (ALTERNATIVE(...))` 经 `<linux/bitops.h>` 链），L3 门不可达需产品范围变化——经用户裁决批准新增 `c11-native/0.5` profile：文法接受 `asm`/`__asm__`/`__asm`/`asm_inline`（含 `__volatile__`）与 GNU 扩展内联汇编语法，IR 以 `AsmAt` 不透明叶透传（中端禁折叠/DCE/重排），VM 以 `E-VM-ASM` 拒绝执行，llvm-ir 后端以 `E-NATIVE-ASM` 结构化拒绝，`c11-emit` 后端原样打印 `__asm__` 语句交本机 clang 作为下游。反作弊红线不变：每个 TU 真实过 utiny 前端/中端，clang 只作 CodegenBackend 下游。Profile 注册为 V2 IR/workspace/stdlib/parallel 全能力（镜像 c11/0.3），版本号顺延 0.2→0.3→0.4→0.5。红绿证据 `tests/c11_native_asm.rs`（5 用例：basic/extended/dunder/asm-goto/c11 回归护栏），e2e 实测 c11-emit 产物 C 文本经 clang 编译执行结果正确（asm `mov` 生效）。

### asm-cpp/0.1 仅预处理汇编管线批准记录（2026-12-16）
用户裁决（对话框，2026-12-16）：".S 不允许绕过 utiny 直接交下游" + "成立：立项 asm 预处理管线"——新增 `asm-cpp/0.1`：utiny C 预处理器处理 `.S` 的 `#include`/`#define`/宏展开，文本经 `AsmUnitV2` 载体（逐字节摘要校验）交 `asm-emit` 后端、`ToolchainDriver` 以 `-x assembler -c` 下游汇编；仅经预处理、不经 HIR/SSA/LIR；VM 复用 `E-VM-ASM`、IR 后端拒绝 `E-NATIVE-ASM-MODULE`、`.s` 以 `E-ASM-EXTENSION` 结构化拒绝；红绿证据 `tests/asm_cpp_pipeline.rs`（TEST-ASM-CPP-01..16）。
2026-12-13 的 FIX-01..11 修复批准记录与 R2-01/R2-02 可变全局止损批准记录、2026-12-16 asm-cpp 管线的裁决细节已归档至 [归档账本](../archive/instance-ledger-2026-12.md)（第四十二、四十三、四十四节）。

## 三、现行生效规格索引

完整定义见 [docs/specs/README.md](../specs/README.md)：

| Spec | 状态 | 范围 |
|---|---|---|
| SPEC-IR-001 | 已验收（0.1 基线） | C0、Go0、共享类型化 CFG IR v1、确定性 VM32、Compiler oracle |
| SPEC-TYPE-001 / SPEC-TYPE-002 | 已验收 | 数值与复合类型兼容边界；`c11/go1 0.2` 全量类型、`utiny.ir.v2`、`utiny-vm64-v2` |
| SPEC-MOD-001 / SPEC-LINK-001 / SPEC-GRAPH-001 / SPEC-INC-001 | 已验收（0.3 基线） | 生态发现、模块链接、依赖图与波次并行、增量/并行字节级等价 |
| SPEC-DIAG-001 / SPEC-FEEDBACK-001 / SPEC-SPI-001 | 0.5 精简修订 | 结构化诊断契约、rustc 级多错误恢复、语言无关前端 SPI |
| SPEC-CHECK-001 / SPEC-STD-001 | 已验收（2026-12-03） | 严格静态检查矩阵；C23 与 Go 1.22–1.27 标准对齐 |
| SPEC-PY-001 / SPEC-CPP-001 / SPEC-RUST-001 | M0 已批准 | Python 3.12+、ISO C++20/23、Rust 2024 三大前端 |
| SPEC-NATIVE-001 | M0 已批准 | 原生编译基础设施 Phase 1：CodegenBackend SPI、ToolchainDriver、llvm-ir 主力后端 |
| SPEC-ABI-001 | **活规格 draft.27（M0 已批准 2026-12-09）** | `utiny.abi.v1` 跨语言 ABI：布局、调用约定、符号可见性、链接期校验与混编工程 |

已废弃规格 SPEC-HARNESS-001、SPEC-LOOP-001、SPEC-METRIC-001、SPEC-EVID-001（涉及 Harness/Loop Engine、能力查询与验证编排，违宪 C3/C8.5/C10）已于 2026-12-09 移至 [docs/specs/deprecated/](../specs/deprecated/)，留痕说明见 specs README。

## 四、活跃约束

- **技术栈**（轮 3 已确认）：Rust 2024、最低 1.85、单机 CLI + 同进程 Rust 库、无网络服务；纯编译器边界（C3/C8.5/C10）2026-12-03 用户书面批准。
- **质量档位**（轮 4 已确认）：production、严格 TDD、规格先行、AI 不得自行新增依赖、SKILL.md ≤300 行、工作区总行覆盖率 ≥80%（`cargo llvm-cov --fail-under-lines 80`）。
- **文件纪律**：`crates/*/src` 下 `.rs` ≤300 行；唯一登记豁免 `crates/utiny-ir/src/v2/inst/instruction.rs`（419 行，`enum InstructionV2` 405 行须整体定义，ADR-020 登记，只可变短）。T12 拆分（2026-12-13，review r2 裁决 25）：原 733 行单文件 `inst.rs` 拆为 `inst/{mod.rs 11, program.rs 205, instruction.rs 419, ops.rs 131}`，`mod.rs` 显式 re-export 保持 `v2::inst::X` 公开路径不变。
- **ABI 三决策**（M0 全取 A，2026-12-09）：宿主 `clang` 为布局/调用约定唯一事实源；校验器为 `utiny-driver` 子模块、清单 `schema_version: 2`；仅显式 C 名可导出。
- **冲突裁决序**：用户本轮确认 > 探测事实 > 上游沉淀 > 书单原则 > 模板默认值；无法裁决时单独询问用户，不静默选择。
- **书单矩阵**：主体 9 + L/D/P/C 各 6 组共 225 本的启用状态（L-B/L-C/L-F/D-C/P-E 关闭、C-F 强制）见归档件第五节，不再在此重复。
- **上游状态**：UPSTREAM_STATUS: MERGED（2026-12-01，[合并记录](../upstream/merge-notes.md)）。

## 五、UNKNOWN 链接与未验证项

- 现行 UNKNOWN 登记于 [docs/research/unknowns.md](../research/unknowns.md)：U6（Linux 远端 CI 实跑，待真实 CI run 补证）、U7/U8/U9、U24（Rust 1.85 实测——用户裁决 2026-12-06 不再补证）、U25–U35（ABI 项，2026-12-09 登记）。
- 旅程阶段 6 T17（验证容器底座）受阻于本机无 docker；Linux ELF 与远端 CI 行为待有环境后补证。
- 任何未实际运行的命令、测试与发布证据一律保持 UNKNOWN 或待验证表述，不得写成通过。
