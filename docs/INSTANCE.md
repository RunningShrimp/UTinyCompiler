<!-- SuperProject template v0.1.0 -->
# 实例记录（INSTANCE.md）— 活体状态首页

本文件是项目的活体状态首页：只保留当前版本与各阶段状态、Gate 审批表、现行生效规格索引、活跃约束与 UNKNOWN 链接，章节号唯一。完整历史验收流水（原第一~四十一节，981 行 / 212,054 字符）已于 2026-12-09 经 T15（ADR-018 DAG OPT-02）无损归档至 [instance-ledger-2026-12.md](./archive/instance-ledger-2026-12.md)；查阅历史决策、逐里程碑验收数字与过程证据以归档件为准，本文件不再承载历史流水。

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
| 旅程阶段 6 | AI 友好化 DAG：T14 CI 发布门、T16 harness 防护、T15 本任务 | 进行中（T14/T16 已闭；T17 受阻本机无 docker；T18+ 未启） | `docs/design/post-adr-018-ai-optimization-dag.md`、`docs/tasks.md` |

现行分支 `refactor/driver-process-launcher`；全量门禁基线 143 结果块 / 892 passed / 0 failed / 1 ignored（2026-12-09 实测）；fmt、clippy `-D warnings`、双布局测试、self-check 全绿。

## 二、八道 Gate 审批表（G1 / G1.5 / G2 / G3 / G3.5 / G4 / G5 / G5.5，原编号不重排）

| Gate | 产出 | 状态 | 确认人 | 确认时间 |
|---|---|---|---|---|
| G1 | ./research/ 调研摘要、四层记录、竞品证据矩阵、UNKNOWN 清单 | 已确认 | 用户 | 2026-12-01 |
| G1.5 | `./product/` 十份产出（定位 / 价值主张 / 战略三段 / 主题路线图 / PRD / 指标树 / 实验设计 / GTM / 前置映射 / README） | 已确认 | 用户 | 2026-12-01 |
| G2 | ./constitution.md + ./specs/ 规格树（EARS / Given-When-Then / 五层 / 本期不做 / 验收人 / OMTM） | 已确认 | 用户 | 2026-12-01 |
| G3 | ./plan.md（技术方案 / 依赖方向 / 限界上下文） | 已确认 | 用户 | 2026-12-01 |
| G3.5 | `./detailed-design/` 七份产出 + 可追溯矩阵 | 已确认 | 用户 | 2026-12-01 |
| G4 | ./tasks.md + Analyze 核对结果 + AGENTS.md + 工具适配 + 技能裁剪 + validation-matrix + 书单映射核对 + 背诵测试 | 已确认 | 用户 | 2026-12-01 |
| G5 | CI + Hooks + pre-commit + lint / 静态分析 / 测试 / 覆盖率阈值 | 已确认 | 用户 | 2026-12-01 |
| G5.5 | `./coding/` 九份产出 + 运行时技能挂载 | 已确认 | 用户 | 2026-12-01 |

各 Gate 按用户确认结果推进。G5.5 已确认后允许进入实现阶段，业务代码仍须遵守已确认规格、详细设计、TDD 和门禁要求。未实际运行的命令、测试和发布证据不得写成通过。

### c11-native/0.5 内联汇编 profile 批准记录（2026-12-14）

L2 全树探针（docs/acceptance/kernel-l2-tree-report.md，2026-12-14）实测 24,218/33,272 TU 终止于内联汇编的结构性拒绝（`asm_inline (ALTERNATIVE(...))` 经 `<linux/bitops.h>` 链），L3 门不可达需产品范围变化——经用户裁决批准新增 `c11-native/0.5` profile：文法接受 `asm`/`__asm__`/`__asm`/`asm_inline`（含 `__volatile__`）与 GNU 扩展内联汇编语法，IR 以 `AsmAt` 不透明叶透传（中端禁折叠/DCE/重排），VM 以 `E-VM-ASM` 拒绝执行，llvm-ir 后端以 `E-NATIVE-ASM` 结构化拒绝，`c11-emit` 后端原样打印 `__asm__` 语句交本机 clang 作为下游。反作弊红线不变：每个 TU 真实过 utiny 前端/中端，clang 只作 CodegenBackend 下游。Profile 注册为 V2 IR/workspace/stdlib/parallel 全能力（镜像 c11/0.3），版本号顺延 0.2→0.3→0.4→0.5。红绿证据 `tests/c11_native_asm.rs`（5 用例：basic/extended/dunder/asm-goto/c11 回归护栏），e2e 实测 c11-emit 产物 C 文本经 clang 编译执行结果正确（asm `mov` 生效）。

### FIX-01..11 修复批准记录（2026-12-13 补录）

`docs/acceptance/repair-task-list-2026-12-11.md` 的 FIX-01..11（FIX-01 C11 `<stdalign.h>`、FIX-02 C++ `<iosfwd>`、FIX-03 Rust crate 名与模块名同名自环、FIX-04 `#if` 整数上限 i64→u64、FIX-05 `<cerrno>`/`<new>`、FIX-06 C11 结构体不完整类型字段、FIX-07 Go 标准库包误分类、FIX-08 Python 相对导入误判、FIX-09 Rust 语句级 `#[cfg]`、FIX-10 Python 内置异常与纯计算模块虚拟化、FIX-11 混合语言工程接入 utiny 构建）已随提交 `4d83b22` 入库，当时 Gate 表未登记批准（R2-23/R1 缺口，见 docs/reviews/2026-12-13-multiagent-readonly-review-r2.md:309）。补录：用户 2026-12-13 对审查 R2 裁决 24 选择「(a) 向前修」——批准该批修复保留入库，由后续提交把 8 个红测修绿并出提交说明勘误（docs/reviews/2026-12-13-corrections-commit-4d83b22.md）。各项任务的验收状态以 repair-task-list-2026-12-11.md 及 docs/acceptance/evidence/ 下的证据文档为准，本表只登记批准事实，不替代逐项验收。

### R2-01/R2-02 可变全局止损批准记录（2026-12-13）

 审查 R2 裁决 27（docs/reviews/2026-12-13-multiagent-readonly-review-r2.md）经用户确认：R2-01..08 各项在正确实现落地前，先以 `E-UNSUPPORTED-FEATURE` 硬拒绝已知错值的输入面。首项落地为 R2-01/R2-02（C/C++ 文件作用域可变全局与 static 局部——VM 逐函数入口物化全局导致跨函数读到每函数私有副本的静默错值）：C 侧拒绝点在 c11 顶层解析（`parse_top_level.rs` 捕获 `extern` 后由 `variable_decl.rs` 判定）与 static 局部声明（`parse_local_decl_with_attrs.rs`），C++ 侧拒绝点在 `sema/collect_item.rs` 文件作用域收集与 `check/var_decl.rs` static 局部判定；`extern` 纯声明（无初始化）按 C11 6.9.2 属接口非存储，与 const/constexpr 全局一并放行，虚拟 `<name.h>` 标准库头因此不受影响（`tests/r2_mutable_globals_gate.rs` 8 用例）。其余 R2-03..08 仍按裁决 27 节奏逐项处理。动作 8（裁决 30，2026-12-13）：`acceptance/lang-fixtures/c-expat` 与 `c-lz4` 以已知红登记入门禁——棘轮 `tests/fixture_known_red_ratchet.rs` 只拦「变多」，修复只许把基线常量下调；基线以新鲜 cache 实测与报告口径一致（c-expat = 5：4×E-C11-CALL-TYPE + 1×E-TYPE-ASSIGN；c-lz4 = 2：E-IR-AGGREGATE-SIZE）。实测发现 R2-01 gate 误伤 expat 的 17 个函数试探声明（`static Processor x;`，`Processor` 为函数类型 typedef，C11 6.9.2）：`variable_decl.rs` 豁免该形态——文件作用域 `FuncPtr` 无初始化声明不入 globals（无数据存储），仅注册签名进 `visible` 表（`parse_file_scope_variables` 新增参数）供调用点解析；豁免后基线回落至报告口径（`tests/r2_mutable_globals_gate.rs` 9 用例含试探声明放行）。动作 9（裁决 28(a)，2026-12-13）：R2-10 落地 C11 6.5.16.1p1——字符串字面量类型由 const char* 修回 char 数组衰减 char*（C11 6.4.5p5，const 建模属 C++ 式偏差；字面量只读强制保留在 VM MarkReadonly 层，写穿指针是 UB 非类型错误），隐式指针转换新增 qualifier-add 合法方向 char*→const char* 放行，而 char* = const char*（丢弃方向）与 char** = const char** 继续由 E-TYPE-QUALIFIER-DISCARD 拒绝（tests/c11_qualifier_conversion.rs 4 用例 + strict_static_checks 回归护栏）。 动作 10（2026-12-13）：裁决 31(a) 将 MAX_BY_VALUE_AGGREGATE_BYTES 由 64 KiB 上调至 16 MiB（16_777_216，SPEC-TYPE-002 REV 与 ABI-LAYOUT-06 同步），全部 E-IR-AGGREGATE-SIZE 发射点（C 数组/struct/union、Go 数组/具名 struct、minilang、IR type-table 访问）更新文案并补 help；超限仍带位置拒绝；c-lz4 两条 E-IR-AGGREGATE-SIZE 消失，且 16 MiB 放开揭开被原超限整体中止掩盖的 10 条函数体层错误（lz4hc.c:811-854 块作用域 typedef/块内限定 struct 声明暂不支持），棘轮基线按动作 8「止损后完整错误数」口径重锚 2→10、exit=1 断言保留（tests/aggregate_size_limit.rs 3 用例、tests/fixture_known_red_ratchet.rs、tests/m1_scalars.rs 20 MB 用例）。 动作 11 首批（2026-12-13）：R2-06 落地 [over.match.best]——同名函数模板此前不进候选池，f(1) 经转换静默选中 f(long)；call_named 以新增只读 best_overload_rank 探测非模板最优转换秩，秩非零时先直调 instantiate_func_template 推导模板特化，精确匹配特化胜过需转换的非模板（tests/r2_overload_resolution.rs 3 用例）。R2-07 修正成员函数决胜键——tie_break_by_recv_const 由接收者值类别（原判定恒反）改为接收者 const 限定（[over.match.funcs] 隐式对象参数携带接收者 const 性），局部对象 const 性从符号表 VInfo.is_const 恢复、this 镜像 this_const。R2-03 按裁决 27 在 instantiate_class_or_alias_template 统一拒绝 std::conditional / make_unsigned(_t) / remove_reference / is_unsigned 四个近似 trait 的实例化（虚拟 <type_traits> 占位体恒错值，E-UNSUPPORTED-FEATURE 覆盖 ::type/::value/别名形态；is_same/is_pointer 真特化保持可用，tests/r2_type_traits_gate.rs 5 用例）。 动作 11 二批（2026-12-13）：R2-04 落地浮点打印——Rust lexer FloatLit.value_bits 恒为 f64 位型致 F32 常量错值，lower_lit.rs 按目标类型重铸位型，display_value_of.rs 补 float 臂（emit_cast F64 + FormatF64）修 Vec 元素与薄 Ref 路径的 `<value>`（tests/rust_fmt_float_display.rs 2 用例）；Go `__utiny_fmt_one` 补 int8/int16/float32 臂（tests/go_fmt_scalar_printing.rs 2 用例）。R2-05 修 native llvm-ir slice append——grow 条件 ule→sge（镜像 VM oracle len>=cap||null）、realloc→malloc+memcpy copy-on-grow（realloc 移动共享 backing 使二次 append 经 stale header SIGABRT，tests/r2_go_native_append.rs 2 用例）。R2-08 落地 %llu 无符号渲染——libc shim utiny_sprintf_i/iii 对 spec u 走新增 utiny_append_u64（原 fall-through 有符号渲染输出 真值−2^64；%x/%llx hex 路径不动，tests/c_llu_printf.rs 4 用例含 %ld 有符号钉住）。

## 三、现行生效规格索引

完整定义见 [docs/specs/README.md](./specs/README.md)：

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

已废弃规格 SPEC-HARNESS-001、SPEC-LOOP-001、SPEC-METRIC-001、SPEC-EVID-001（涉及 Harness/Loop Engine、能力查询与验证编排，违宪 C3/C8.5/C10）已于 2026-12-09 移至 [docs/specs/deprecated/](./specs/deprecated/)，留痕说明见 specs README。

## 四、活跃约束

- **技术栈**（轮 3 已确认）：Rust 2024、最低 1.85、单机 CLI + 同进程 Rust 库、无网络服务；纯编译器边界（C3/C8.5/C10）2026-12-03 用户书面批准。
- **质量档位**（轮 4 已确认）：production、严格 TDD、规格先行、AI 不得自行新增依赖、SKILL.md ≤300 行、工作区总行覆盖率 ≥80%（`cargo llvm-cov --fail-under-lines 80`）。
- **文件纪律**：`crates/*/src` 下 `.rs` ≤300 行；唯一登记豁免 `crates/utiny-ir/src/v2/inst/instruction.rs`（419 行，`enum InstructionV2` 405 行须整体定义，ADR-020 登记，只可变短）。T12 拆分（2026-12-13，review r2 裁决 25）：原 733 行单文件 `inst.rs` 拆为 `inst/{mod.rs 11, program.rs 205, instruction.rs 419, ops.rs 131}`，`mod.rs` 显式 re-export 保持 `v2::inst::X` 公开路径不变。
- **ABI 三决策**（M0 全取 A，2026-12-09）：宿主 `clang` 为布局/调用约定唯一事实源；校验器为 `utiny-driver` 子模块、清单 `schema_version: 2`；仅显式 C 名可导出。
- **冲突裁决序**：用户本轮确认 > 探测事实 > 上游沉淀 > 书单原则 > 模板默认值；无法裁决时单独询问用户，不静默选择。
- **书单矩阵**：主体 9 + L/D/P/C 各 6 组共 225 本的启用状态（L-B/L-C/L-F/D-C/P-E 关闭、C-F 强制）见归档件第五节，不再在此重复。
- **上游状态**：UPSTREAM_STATUS: MERGED（2026-12-01，[合并记录](./upstream/merge-notes.md)）。

## 五、UNKNOWN 链接与未验证项

- 现行 UNKNOWN 登记于 [docs/research/unknowns.md](./research/unknowns.md)：U6（Linux 远端 CI 实跑，待真实 CI run 补证）、U7/U8/U9、U24（Rust 1.85 实测——用户裁决 2026-12-06 不再补证）、U25–U35（ABI 项，2026-12-09 登记）。
- 旅程阶段 6 T17（验证容器底座）受阻于本机无 docker；Linux ELF 与远端 CI 行为待有环境后补证。
- 任何未实际运行的命令、测试与发布证据一律保持 UNKNOWN 或待验证表述，不得写成通过。
