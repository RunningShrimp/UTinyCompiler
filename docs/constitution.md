# SuperProject 项目宪法

版本：0.1｜生效日期：2026-12-01｜批准人：用户

本宪法记录 UTinyCompiler 首版的不可协商原则。G2 于 2026-12-01 确认。

## C1 规格是真相源

每个功能必须有已确认规格。规格使用 EARS 或 Given-When-Then，记录范围、本期不做、技术约束、验收人和可执行验证。实现计划不可替代规格。

## C2 人工决策和 UNKNOWN

产品决策、Gate 和范围取舍由用户确认。未提供的用户证据、发布渠道、日期、团队和合规信息继续标为 UNKNOWN，并带来源日期。

## C3 纯粹编译器定位（2026-12-03 经用户修订）

UTinyCompiler **只是一个本地多语言编译器**（覆盖 C0/Go0/C11/Go1/`minilang` 及统一 `LanguageFrontend` SPI）。普通 CLI 必须能从显式源码或离线发现的工作区完成编译、静态检查、链接、生成可运行产物、依赖图分析、执行并输出像 `rustc` 一样严格、精准、确定性的诊断反馈。

本项目不内置任何 Harness Engine、Loop Engine、Agent 专用接入协议/控制信封、内存试探补丁、IDE/MCP/LSP 服务或自动改写磁盘源码能力。人类开发者与外部 Coding Agent 均通过相同的标准编译器 CLI 与纯诊断输出交互。

## C4 确定性与快照绑定

相同语言 profile、目标、显式输入和参数产生稳定规范化结果。诊断、IR、运行和验证证据绑定不可变源码快照。

## C5 正确性先于复用

增量结果必须与强制全量结果等价。缓存损坏、版本不兼容、并发不可读或依赖失效按 miss 或保守重算处理。

## C6 依赖和边界

首版使用 Rust 2024、最低 Rust 1.85、Cargo、单机 CLI 与 Rust 库。新增直接依赖必须说明具体需求并经人工批准。

## C7 生产级门禁

严格 TDD 和规格先行。格式化、Cargo 测试、Clippy 和覆盖率是合并前置条件。工作区总行覆盖率门槛为 80%。AI 不得自行新增依赖。

## C8 范围纪律

首版只承诺 C0、Go0、utiny-vm32-v1、共享类型化 CFG IR、确定性解释器、单响应 JSON v1、语义查询、文件级增量和快照证据。原生后端、标准库、包管理、网络服务、MCP、IDE 和自动修改延期。

### C8.2 0.2+ 演进范围（2026-12-02 经用户批准）

在完整冻结并保持 `c0-safe/0.1`、`go0/0.1`、`utiny.ir.v1` 与 `utiny-vm32-v1` 零回归的前提下，批准按 M0–M6 分里程碑交付 ISO C11（`c11/0.2`）与 Go 1.22+（`go1/0.2`）全量基础与复合类型、`utiny.ir.v2` 与 `utiny-vm64-v2`（确定性句柄+偏移内存模型、动态派发、单线程确定性协程与通道调度）。原生后端、系统标准库、包管理、网络服务、MCP、IDE 与自动源码修改继续延期；未经人工书面批准不得新增第三方 Cargo 依赖。

### C8.3 0.3 工程化演进范围（2026-12-03 经用户批准）

在完整冻结并保持 `0.1` 与 `0.2` 基线零回归的前提下，批准 `c11/0.3` 与 `go1/0.3` 按 M0–M6 交付：生态项目离线自动发现（`go.mod`、`compile_commands.json`、扩展工作区清单，冻结为不可变 `SnapshotId`）、C11 预处理器、Go 多包导入与 `init()` 拓扑序、一等公民依赖分析图与传递影响（`graph`、`impact --transitive`）、分模块产物（`.utmod`/`.utlib`）与确定性 IR 链接器、可编译链接的确定性虚拟标准库（零宿主系统调用泄露、VM 确定性 stdout/stderr 缓冲）、依赖图驱动并行编译（经书面批准在 M5 引入 `rayon`，`--jobs N` 与 `--jobs 1` 字节级一致）以及跨进程细粒度持久化增量缓存（Early Cutoff、≥ 512 MiB 配额）。原生机器码后端、在线包管理/远程拉包、宿主网络/文件系统/时钟系统调用、网络服务、MCP、IDE 与自动源码修改继续延期；除已书面批准的 `rayon` 外，未经人工书面批准不得新增其他第三方 Cargo 依赖。

### C8.4 0.4 平台化演进（历史记录；Loop/Harness 部分已于 C8.5 剥离）

保留 0.4 中属于纯编译器核心的两大支柱：`rustc` 级多错误诊断引擎（`DiagnosticBag` 恢复、毒化防级联、纯 ASCII 源码渲染、全量 `ExplainRegistry`、`SPEC-FEEDBACK-001` / `ADR-012`）与通用多语言前端 SPI（`LanguageFrontend`、`FrontendRegistry`、`minilang/0.1`、`SPEC-SPI-001` / `ADR-014`）；原 `SPEC-LOOP-001` / `ADR-013` 的 Harness/Loop 协议层于 C8.5 彻底移除。

### C8.5 0.5 纯编译器回归与严格静态检查范围（2026-12-03 经用户批准）

彻底剥离所有非编译器职责的 Harness Engine、Loop Engine 与 Agent 专用协议（`loop_engine`/`action_plan`/`overlay`/`events`/`semantics`/`evidence`、`utiny.response.v1` 信封及 `capabilities`/`project inspect`/`query`/`impact`/`verify`/`suggest-verify` 子命令），统一收敛为对标 `rustc` 的纯编译器 CLI（`check`/`build`/`run`/`graph`/`--explain CODE`、`--error-format short|human|json`、`--max-errors N`、`--deny-warnings`）与纯诊断 NDJSON（`diagnostic-json.schema.json`）；按 [SPEC-CHECK-001](./specs/SPEC-CHECK-001.md) 与 [ADR-015](./design/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md) 全面强化 C11/Go1/`minilang` 严格静态检查（控制流、初始化、未使用符号、隐式风险、接口方法精准对比、指针/边界/并发静态拦截与拼写纠错）。零新增第三方依赖（维持 `serde`/`serde_json`/`sha2`/`rayon`）。

## C9 Gate 顺序

严格按 G1 → G1.5 → G2 → G3 → G3.5 → G4 → G5 → G5.5。未确认的 Gate 不产生下一阶段产物。G2、G3.5 和 G5.5 确认前不写业务代码，G5.5 确认后按实现合约进入实现阶段。

## C10 追溯与纯编译器发布门（2026-12-03 经用户修订）

以**纯编译器四道发布门**替代旧 Harness OMTM：
1. **Compiler Oracle**：C0/Go0/C11/Go1/`minilang` 编译、链接与确定性 VM 执行正确性；
2. **Diagnostics Quality Oracle**：`rustc` 级严格静态检查（`error` + `warning` + `--deny-warnings`）、多错恢复、毒化抑制、`short`/`human`/`json` 纯诊断输出与 100% `--explain` 覆盖；
3. **Incremental & Parallel Parity**：`--jobs 1/2/4/8` 与跨进程暖增量（Early Cutoff）同 `--full --jobs 1` 字节级等价；
4. **Frontend SPI Contract**：`LanguageFrontend` 通用契约与参考第三语言 `minilang/0.1` 零侵入端到端验证。
产品决策、规格、测试 ID 与验收证据通过稳定 ID 互相引用。

## G2 确认记录

本文件与 ./docs/specs/ 目录已于 2026-12-01 经用户确认，作为 G2 产物。同日按用户反馈明确 C3 的产品主体和验收顺序。G3 及后续阶段以本宪法和已确认规格为依据。
