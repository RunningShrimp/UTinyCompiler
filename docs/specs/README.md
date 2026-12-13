<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 规格索引（纯编译器版，2026-12-03 修订）

状态：纯编译器边界（C3 / C8.5 / C10）已于 2026-12-03 经用户书面批准。本仓库**只是一个本地多语言编译器**，不内置 Harness Engine、Loop Engine 或任何 Agent 专用编排协议。

## 现行纯编译器规格

| Spec | 需求 | 定位与状态 | 范围 |
|---|---|---|---|
| [SPEC-IR-001](./SPEC-IR-001.md) | P0-IR | 已验收（0.1 基线） | C0、Go0、共享类型化 CFG IR v1、IR 校验、确定性 VM32、Compiler oracle |
| [SPEC-TYPE-001](./SPEC-TYPE-001.md) | P0/P1-TYPE | 已验收（0.1/0.2 兼容） | 数值、复合类型兼容边界与增量 parity |
| [SPEC-TYPE-002](./SPEC-TYPE-002.md) | P2-TYPE | 已验收（0.2 基线） | `c11/0.2`、`go1/0.2` 全量基础与复合类型、`utiny.ir.v2`、`utiny-vm64-v2` |
| [SPEC-MOD-001](./SPEC-MOD-001.md) | P3-MOD | 已验收（0.3 基线） | `c11/0.3`、`go1/0.3` 离线生态发现（`go.mod`、`compile_commands.json`）、C11 预处理器、Go 多包导入与 `init()` |
| [SPEC-LINK-001](./SPEC-LINK-001.md) | P3-LINK | 已验收（0.3 基线） | 分模块 `.utmod`/`.utlib`、确定性 IR 链接器与可编译链接虚拟标准库、VM 确定性 stdout/stderr |
| [SPEC-GRAPH-001](./SPEC-GRAPH-001.md) | P3-GRAPH/PAR | 已验收（0.3 基线） | 一等公民依赖分析图（`utiny graph` `text|json|dot`）、波次并行（`--jobs N`）、跨进程 Early Cutoff 缓存（512 MiB） |
| [SPEC-INC-001](./SPEC-INC-001.md) | P0/P3-INC | 已验收 | 增量与并行结果必须与 `--full --jobs 1` 字节级等价 |
| [SPEC-DIAG-001](./SPEC-DIAG-001.md) | P0-DIAG | 0.5 精简修订 | 结构化诊断基础契约、`utiny --explain CODE` 与失败不发布产物 |
| [SPEC-FEEDBACK-001](./SPEC-FEEDBACK-001.md) | P4-FEEDBACK | 0.5 精简修订 | `rustc` 级多错误恢复、毒化防级联、纯 ASCII 源码渲染、`short`/`human`/`json` 与全量 `ExplainRegistry` |
| [SPEC-SPI-001](./SPEC-SPI-001.md) | P4-SPI | 0.5 精简修订 | 语言无关 `LanguageFrontend` SPI、`FrontendRegistry` 与参考第三语言 `minilang/0.1` 零侵入证明 |
| [SPEC-CHECK-001](./SPEC-CHECK-001.md) | P5-STRICT-CHECK | 已验收（2026-12-03） | C11/Go1/`minilang` `rustc` 级严格静态检查矩阵（`error` + `warning` + `--deny-warnings` + 拼写纠错 + 纯诊断 NDJSON） |
| [SPEC-STD-001](./SPEC-STD-001.md) | P6-STD-ALIGN | 已验收（2026-12-03） | `c11/0.3`/`go1/0.3` 核心合规补齐 + `c23/0.4`（ISO/IEC 9899:2024）与 `go1.27/0.4`（Go 1.22–1.27）最新语言标准对齐 |
| [SPEC-PY-001](./SPEC-PY-001.md) | P7-POLYGLOT-PY | **M0 已批准（2026-12-03）** | Python 3.12+（`py3/0.1`）高覆盖前端（缩进词法、渐进严格类型检查、装饰器/生成器/C3 MRO/异常、`pyproject.toml` 离线发现与 8 个虚拟核心 stdlib） |
| [SPEC-CPP-001](./SPEC-CPP-001.md) | P7-POLYGLOT-CPP | **M0 已批准（2026-12-03）** | ISO C++20/23（`cpp20/0.1`）核心标准前端（命名空间、移动语义、RAII 逆序析构、虚函数、重载与模板偏特化、异常栈展开、`CMakeLists.txt` 发现与虚拟 STL） |
| [SPEC-RUST-001](./SPEC-RUST-001.md) | P7-POLYGLOT-RUST | **M0 已批准（2026-12-03）** | Rust 2024（`rust2024/0.1`）核心标准前端（所有权 Move 与借用/生命周期检查、代数 `enum` 穷尽 `match`、Trait/`dyn Trait`、`Drop`/`Rc`/`RefCell`、`macro_rules!`、`Cargo.toml` 发现与虚拟 `core`/`std`） |
| [SPEC-NATIVE-001](./SPEC-NATIVE-001.md) | P8-NATIVE-P1 | **M0 已批准（2026-12-03，待 0.7 合流后启动 M1）** | 原生编译基础设施 Phase 1：`CodegenBackend` SPI、`ToolchainDriver`（`clang`/`cc`/`ld`/`ar`）、`llvm-ir`（`.ll`）主力后端、DWARF 行表与模块化按需静态运行时 |
| [SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md) | P3-ABI | **草案（2026-12-08 draft.26，未批准，待 M0 裁决；ABI-CC-02/03/04/05/07/12 与 ABI-LAYOUT-05 已按 clang 实测或实现修订；`utiny abi header`、`utiny abi dump`、layout 差分、ABI-CC-02 自动差分、小整型类聚合强转、导出方向 sret wrapper（模块与整程序 exports）、ABI-CC-07 变参越边界拒绝、ABI-CC-12 并行字节一致、ABI-SYM-01/02 导出名校验、ABI-SYM-04 符号可见性、ABI-SYM-06 双 span 冲突（含 codegen emit_module 面）、ABI-CC-10 导出静态 unwind 校验（模块 verify 与链接双面）、ABI-LAYOUT-05 over-aligned 按值校验、ABI-BOUND-01/02 跨语言签名/布局分类（双侧 span）、ABI-BOUND-06/09 栈逃逸与分配器混用（值溯源）、导出方向 C ABI 类型面校验（ABI-BOUND-10/SLICE-02/ABI-LAYOUT-07/ABI-CC-06）、工作区清单 schema v2（BOUND-13/14/15）、混编模块编译引擎（BOUND-16，`examples/abi-cpp-c`）与 ABI 版本记录/兼容矩阵（ABI-VER-01/02/04/05 + P3.1y 补 ABI-VER-03/06/07：矩阵外默认不兼容由链接器同名类型合并按字段/载荷标量类判定，`.utmod`/`.utlib` 头）、编译器生成导出 source span 补齐（P3.1ab）、ABI-CC-05 导出方向互调变体覆盖（P3.1ac）、--explain 全码覆盖（TEST-ABI-EXPLAIN）已实现）** | `utiny.abi.v1` 跨语言 ABI：类型布局、调用约定、符号可见性、链接期签名/布局校验与混编工程；3 个待裁决决策见文首 |

## 已废弃规格（DEPRECATED — 2026-12-03 纯编译器回归，保留历史留痕）

以下规格涉及 Harness Engine、Loop Engine、能力/语义查询与验证计划编排，已依据宪法 C3 / C8.5 / C10 与 [ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md) 彻底剥离并移出现行门禁；2026-12-09（T15）其中四份移入 [./deprecated/](./deprecated/) 目录，历史留痕不变：
- [`SPEC-HARNESS-001.md`](./deprecated/SPEC-HARNESS-001.md)（DEPRECATED）
- [`SPEC-LOOP-001.md`](./deprecated/SPEC-LOOP-001.md)（DEPRECATED）
- [`SPEC-METRIC-001.md`](./deprecated/SPEC-METRIC-001.md)（DEPRECATED）
- [`SPEC-EVID-001.md`](./deprecated/SPEC-EVID-001.md)（DEPRECATED）
- `SPEC-CAP-001.md`（DEPRECATED）
- `SPEC-SEM-001.md`（DEPRECATED）
