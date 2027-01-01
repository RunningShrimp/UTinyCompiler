<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 规格索引（v2.0，2026-12-26 经 G0-v2 签核）

状态：宪法 v2.0（[constitution.md](./constitution.md)）、`AGENTS.md` v2.0 与 [`SPEC-V2-REBUILD`](./SPEC-V2-REBUILD.md) 已于 2026-12-26 经用户 G0-v2 签核生效。本项目定位为**纯粹的本地原生多语言狭腰编译器基础设施**（零虚拟机、零内置解释器、零 MCP/Harness/Agent 协议、零虚假标准库、零入库第三方源码）。历史宪法 v0.1 已无损归档至 [constitution-v0.1-2026-12.md](../archive/constitution-v0.1-2026-12.md)。

## 现行生效规格（v2.0）

| Spec | 需求 | 定位与状态 | 范围 |
|---|---|---|---|
| [SPEC-V2-WAVE12](./SPEC-V2-WAVE12.md) | V2-WAVE12 | **已批准（2027-01-01；分支 `feat/v2-wave12`）** | Wave 12 主计划（`12A → 12B → 12C → 12D → 12E`）：零净增 Top-4 拆分（`142/150`）与 `<=2,400` 棘轮 + 7 项 TDD 修复、GlobalDCE/Jump Threading/边敏感传播/`InstCombine`/`Inline` 守卫、Stage-2 自举 7 核心 crate + `utiny-db`/`salsa`（`31/31`）+ `tinycc`/`libpng`（`15/15`）+ ARM64 Linux `40+` + Cross-LTO、覆盖率 `>= 92.5%` 与惰性热路径优化 |
| [SPEC-V2-WAVE11](./SPEC-V2-WAVE11.md) | V2-WAVE11 | **已批准并合入 main（2026-12-31）** | Wave 11 主计划（`11A → 11B → 11C → 11D → 11E`）：C11 槽位回收（`148 → 142/150`）与 `<=2,650` 棘轮 + 8 项真实缺陷修复、`Sroa`/`MemOpt`/`Inline` 升级、自举 `utiny-{abi,base,ir}` + `syn`/`parking_lot`（`29/29`）+ `pcre2`/`quickjs`（`13/13`）+ ARM64 Linux + 五语言混编、覆盖率 `>= 92.0%` 与剖析门控提速 |
| [SPEC-V2-WAVE10](./SPEC-V2-WAVE10.md) | V2-WAVE10 | **已批准并合入 main（2026-12-30）** | Wave 10 主计划（`10A → 10B → 10C → 10D → 10E`）：`builtins` 拆分（`147/150`）+ 4 项缺陷修复与微抛光、`mem_opt`（`148/150`）+ `utiny-db` 单 TU 头文件闭包、`zstd`/`lua`/ARM64 `musl`+`busybox`/离线 Rust（`25/25`）、覆盖率 `>= 91.0%` 与剖析门控性能核验 |
| [SPEC-V2-WAVE9](./SPEC-V2-WAVE9.md) | V2-WAVE9 | **已批准并合入 main（2026-12-30）** | Wave 9 主计划（`9A → 9B → 9C → 9D → 9E`）：`intrinsics`/`analyzer.go`/`const_eval`/`ast_bridge`/`sema/stmts` 拆分与棘轮收紧、`global_init` 非常量发 `E-C-INIT` 与 `InlineHint`/`P2-2`、`sqlite3`+`cpp/fmt`+`nlohmann/json`+`blake3`+`crc32fast`、干净覆盖率 `>= 90.0%`、剖析门控精准性能微冲刺 |
| [SPEC-V2-WAVE8](./SPEC-V2-WAVE8.md) | V2-WAVE8 | **已批准并合入 main（2026-12-30）** | Wave 8 主计划（`8A → 8B → 8C → 8D`）：`verify`/`lower/stmt` 拆分与 `probe_cache` 竞态根除、C11 前端 Tier 1+2+3 提速、`Inline`/`Licm`/GVN 增强、ARM64 `libuv`+`zlib`/`sqlite3`、`serde_json` `1.0.157` 与覆盖率 `>= 89.0%` |
| [SPEC-V2-WAVE7](./SPEC-V2-WAVE7.md) | V2-WAVE7 | **已批准并合入 main（2026-12-30）** | Wave 7 主计划（`7A → 7B → 7C → 7D`）：`parser`/`toolchain`/`lower` 拆分与 `OpaqueBuiltin` 守卫、字节偏移/离散切片 `SROA`+`InstCombine`+支配树 `Cse`、低覆盖加固与 ARM64 `expat`/C11+C++ ABI、`verify_ssa`/`emit` 性能攻坚 |
| [SPEC-V2-WAVE6](./SPEC-V2-WAVE6.md) | V2-WAVE6 | **已批准（2026-12-29）** | Wave 6 主计划（`6C → 6A → 6B → 6D`）：`emit.rs` 领域拆分与 C 预处理二轮提速、`utiny-ir` `SROA`/`Mem2Reg`/`SimplifyCfg` 中端、`aarch64` 直出 exe 与仓外语料实跑、`serde`+`anyhow` 全模式与 Go 多包混编 |
| [SPEC-V2-WAVE5](./SPEC-V2-WAVE5.md) | V2-WAVE5 | **已批准（2026-12-29）** | Wave 5 主计划（`5A → 5D → 5E → 5B → 5C`）：C11 UBSan/桥接防线加固、`expr.rs` 拆分与覆盖率深挖、`utiny-ir` SSA Pass 框架、工具链缓存与前端性能优化、AArch64 真机仿真与 `rustc_codegen_utiny` Cross-LTO |
| [SPEC-V2-WAVE4](./SPEC-V2-WAVE4.md) | V2-WAVE4 | **已批准（2026-12-28）** | Wave 4 主计划（`4A → 4D → 4B → 4C`）：覆盖率闭环与 `utiny-db` 桥接统一、`utiny-bridge-kit` 与热点 C11 减法、复杂聚合体 ABI/2D VLA/吞吐测速、多语言 Cross-LTO 与 `ABI-CC-10` 运行时防线 |
| [SPEC-V2-REBUILD](./SPEC-V2-REBUILD.md) | V2-REBUILD | **已批准（2026-12-26，G0-v2）** | Wave 0–3 激进重构与路线 A 6 大标杆攻坚（治理复位、VM 全线退场、DDD 狭腰重建、单一正交 SSA IR v3、`utiny-backend-llvm`、`libuv`/`TinyCore`/`Linux kernel`/`rustc`/Go/`FastAPI`） |
| [SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md) | P3-ABI | **活规格 draft.27（M0 已批准 2026-12-09）** | `utiny.abi.v1` 跨语言 ABI：类型布局、调用约定（SysV AMD64 / AAPCS64 / Wasm32）、符号可见性、链接期签名/布局校验与混编工程（在 v2.0 Wave 2 下沉为独立 `utiny-abi` crate） |

## 已废弃规格（DEPRECATED (v2.0) — 历史 v0.1–v0.7 与 VM 时代规格，保留留痕）

以下规格属于宪法 v0.1 时代（[constitution-v0.1-2026-12.md](../archive/constitution-v0.1-2026-12.md)）的 VM / IR v1 / IR v2 / 玩具 profile / 假标准库 / 旁路方案；2026-12-26 经 G0-v2 统一标记为 `DEPRECATED (v2.0)`，现行架构与替代范围以 [SPEC-V2-REBUILD.md](./SPEC-V2-REBUILD.md) 为准。本任务暂不删除以下历史文件以保留追溯链接：

| Spec | 需求 | 状态 | 历史范围 |
|---|---|---|---|
| [SPEC-IR-001](./SPEC-IR-001.md) | P0-IR | `DEPRECATED (v2.0)` | C0、Go0、共享类型化 CFG IR v1、VM32、Compiler oracle |
| [SPEC-TYPE-001](./SPEC-TYPE-001.md) | P0/P1-TYPE | `DEPRECATED (v2.0)` | 数值、复合类型兼容边界与增量 parity（0.1/0.2） |
| [SPEC-TYPE-002](./SPEC-TYPE-002.md) | P2-TYPE | `DEPRECATED (v2.0)` | `c11/0.2`、`go1/0.2` 类型系统、`utiny.ir.v2`、`utiny-vm64-v2` |
| [SPEC-MOD-001](./SPEC-MOD-001.md) | P3-MOD | `DEPRECATED (v2.0)` | `c11/0.3`、`go1/0.3` 离线生态发现、旧预处理器、Go 多包导入 |
| [SPEC-LINK-001](./SPEC-LINK-001.md) | P3-LINK | `DEPRECATED (v2.0)` | `.utmod`/`.utlib`、IR 链接器与虚拟标准库、VM stdout/stderr |
| [SPEC-GRAPH-001](./SPEC-GRAPH-001.md) | P3-GRAPH/PAR | `DEPRECATED (v2.0)` | 依赖分析图、波次并行与旧跨进程缓存（由 `utiny-db` 取代） |
| [SPEC-INC-001](./SPEC-INC-001.md) | P0/P3-INC | `DEPRECATED (v2.0)` | 旧增量与并行等价规格（由 `SPEC-V2-REBUILD` AC-V2-04 取代） |
| [SPEC-DIAG-001](./SPEC-DIAG-001.md) | P0-DIAG | `DEPRECATED (v2.0)` | 旧结构化诊断基础契约（由 `SPEC-V2-REBUILD` AC-V2-12 取代） |
| [SPEC-FEEDBACK-001](./SPEC-FEEDBACK-001.md) | P4-FEEDBACK | `DEPRECATED (v2.0)` | 旧诊断渲染与分散 `ExplainRegistry`（由声明式诊断表取代） |
| [SPEC-SPI-001](./SPEC-SPI-001.md) | P4-SPI | `DEPRECATED (v2.0)` | 旧 `LanguageFrontend` SPI 与 `minilang/0.1` 参考语言 |
| [SPEC-CHECK-001](./SPEC-CHECK-001.md) | P5-STRICT-CHECK | `DEPRECATED (v2.0)` | 旧 C11/Go1/`minilang` 严格静态检查矩阵 |
| [SPEC-STD-001](./SPEC-STD-001.md) | P6-STD-ALIGN | `DEPRECATED (v2.0)` | `c11/go1/c23/go1.27` 版本化 profile 标准对齐 |
| [SPEC-PY-001](./SPEC-PY-001.md) | P7-POLYGLOT-PY | `DEPRECATED (v2.0)` | 自研 `py3/0.1` 前端与虚拟 stdlib（由 Track 3B.4 CPython 桥接取代） |
| [SPEC-CPP-001](./SPEC-CPP-001.md) | P7-POLYGLOT-CPP | `DEPRECATED (v2.0)` | 自研 `cpp20/0.1` 前端与虚拟 STL（由 Track 3B.3 Clang AST 桥接取代） |
| [SPEC-RUST-001](./SPEC-RUST-001.md) | P7-POLYGLOT-RUST | `DEPRECATED (v2.0)` | 自研 `rust2024/0.1` 前端与虚拟 `core`/`std`（由 Track 3B.1 `rustc_codegen_utiny` 取代） |
| [SPEC-NATIVE-001](./SPEC-NATIVE-001.md) | P8-NATIVE-P1 | `DEPRECATED (v2.0)` | 原生编译 Phase 1（由 `SPEC-V2-REBUILD` Task 2.3 `utiny-backend-llvm` 与 SSA IR v3 取代） |

## 已废弃规格（DEPRECATED — 2026-12-03 纯编译器回归，保留历史留痕）

以下规格涉及 Harness Engine、Loop Engine、能力/语义查询与验证计划编排，已依据宪法 C3 / C8.5 / C10 与 [ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md) 彻底剥离并移出现行门禁；2026-12-09（T15）其中四份移入 [./deprecated/](./deprecated/) 目录，历史留痕不变：
- [`SPEC-HARNESS-001.md`](./deprecated/SPEC-HARNESS-001.md)（DEPRECATED）
- [`SPEC-LOOP-001.md`](./deprecated/SPEC-LOOP-001.md)（DEPRECATED）
- [`SPEC-METRIC-001.md`](./deprecated/SPEC-METRIC-001.md)（DEPRECATED）
- [`SPEC-EVID-001.md`](./deprecated/SPEC-EVID-001.md)（DEPRECATED）
- [`SPEC-CAP-001.md`](./SPEC-CAP-001.md)（DEPRECATED）
- [`SPEC-SEM-001.md`](./SPEC-SEM-001.md)（DEPRECATED）
