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
| [SPEC-CHECK-001](./SPEC-CHECK-001.md) | P5-STRICT-CHECK | **M0 已批准（2026-12-03）** | C11/Go1/`minilang` `rustc` 级严格静态检查矩阵（`error` + `warning` + `--deny-warnings` + 拼写纠错 + 纯诊断 NDJSON） |
| [SPEC-STD-001](./SPEC-STD-001.md) | P6-STD-ALIGN | **M0 已批准（2026-12-03）** | `c11/0.3`/`go1/0.3` 核心合规补齐 + `c23/0.4`（ISO/IEC 9899:2024）与 `go1.27/0.4`（Go 1.22–1.27）最新语言标准对齐 |

## 已废弃规格（DEPRECATED — 2026-12-03 纯编译器回归，保留历史留痕）

以下规格涉及 Harness Engine、Loop Engine、能力/语义查询与验证计划编排，已依据宪法 C3 / C8.5 / C10 与 [ADR-015](../design/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md) 彻底剥离并移出现行门禁：
- `SPEC-HARNESS-001.md`（DEPRECATED）
- `SPEC-LOOP-001.md`（DEPRECATED）
- `SPEC-METRIC-001.md`（DEPRECATED）
- `SPEC-CAP-001.md`（DEPRECATED）
- `SPEC-SEM-001.md`（DEPRECATED）
- `SPEC-EVID-001.md`（DEPRECATED）
