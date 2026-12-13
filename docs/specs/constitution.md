# SuperProject 项目宪法

版本：0.1｜生效日期：2026-12-01｜批准人：用户

本宪法记录 UTinyCompiler 首版的不可协商原则。G2 于 2026-12-01 确认。

## C1 规格是真相源

每个功能必须有已确认规格。规格使用 EARS 或 Given-When-Then，记录范围、本期不做、技术约束、验收人和可执行验证。实现计划不可替代规格。

## C2 人工决策和 UNKNOWN

产品决策、Gate 和范围取舍由用户确认。未提供的用户证据、发布渠道、日期、团队和合规信息继续标为 UNKNOWN，并带来源日期。

## C3 纯粹原生多语言编译器基础设施定位（2026-12-03 经用户修订确认）

UTinyCompiler 定位为**纯粹的本地原生多语言编译器基础设施**（上游 `LanguageFrontend` SPI 覆盖 C0/Go0/C11/Go1/C23/Go1.27/`minilang` 及开发中 `0.7` 的 Python/C++20/Rust 2024；中端演进为分层 HIR → 极简正交 SSA LIR 与优化管线；下游通过对称 `CodegenBackend` SPI 与可审计的 `ToolchainDriver` 调用本机原生 `clang`/`cc`/`ld`/`ar` 产出独立原生二进制/目标文件/静动态库）。普通 CLI 必须能从显式源码或离线发现的工作区完成静态检查、依赖图分析、跨语言链接、原生或兼容 IR 构建，并输出像 `rustc` 一样严格、精准、确定性的诊断反馈。

**架构定位红线**：
1. **不做胖虚拟机**：既有 `utiny-vm32-v1` / `utiny-vm64-v2` 仅作为向后兼容执行基线，以及面向中端优化与原生后端的内置按需验证引擎（Miri 级 UB 溯源审计、Loom 级并发调度探索与三方差分 Oracle），不再作为项目长期主运行虚拟机形态；
2. **严守纯编译器边界**：本项目不内置任何 Harness Engine、Loop Engine、Agent 专用接入协议/控制信封、内存试探补丁、IDE/MCP/LSP 服务或自动改写磁盘源码能力。人类开发者与外部 Coding Agent 均通过相同的标准编译器 CLI 与纯诊断输出交互。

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

彻底剥离所有非编译器职责的 Harness Engine、Loop Engine 与 Agent 专用协议（`loop_engine`/`action_plan`/`overlay`/`events`/`semantics`/`evidence`、`utiny.response.v1` 信封及 `capabilities`/`project inspect`/`query`/`impact`/`verify`/`suggest-verify` 子命令），统一收敛为对标 `rustc` 的纯编译器 CLI（`check`/`build`/`run`/`graph`/`--explain CODE`、`--error-format short|human|json`、`--max-errors N`、`--deny-warnings`）与纯诊断 NDJSON（`diagnostic-json.schema.json`）；按 [SPEC-CHECK-001](./specs/SPEC-CHECK-001.md) 与 [ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md) 全面强化 C11/Go1/`minilang` 严格静态检查（控制流、初始化、未使用符号、隐式风险、接口方法精准对比、指针/边界/并发静态拦截与拼写纠错）。零新增第三方依赖（维持 `serde`/`serde_json`/`sha2`/`rayon`）。

### C8.6 0.7 三语言高覆盖标准演进范围（2026-12-03 经用户书面批准）

在严格坚守 C3 / C8.5 / C10 纯编译器红线且保证既有 9 个内置 profile（`c0-safe/0.1`、`go0/0.1`、`c11/0.2`、`go1/0.2`、`c11/0.3`、`go1/0.3`、`c23/0.4`、`go1.27/0.4`、`minilang/0.1`）与旧产物 100% 零回归的前提下，批准按 M0–M4 交付 **Python 3.12+（`py3/0.1`，[SPEC-PY-001](./specs/SPEC-PY-001.md)）**、**ISO C++20/23（`cpp20/0.1`，[SPEC-CPP-001](./specs/SPEC-CPP-001.md)）** 与 **Rust 2024（`rust2024/0.1`，[SPEC-RUST-001](./specs/SPEC-RUST-001.md)）** 三大语言前端及确定性虚拟核心标准库：
1. 仅按 [ADR-017](../decisions/adr/ADR-017-ir-v2-polyglot-extensions.md) 对 `utiny.ir.v2` 与 `utiny-vm64-v2` 执行向后兼容的最小正交增量扩展（`TaggedEnum`、`DynValue` 含纯 `std` 确定性 `DetBigInt`、`TryPush`/`ThrowAt`/`CleanupPush` 结构化异常与确定性 RAII 清理、`Rc`/`RefCell` 句柄操作及 `verify_ir_v2` 全负例校验）；
2. 三语言前端 100% 通过 `LanguageFrontend` SPI 零侵入接入 `FrontendRegistry`，严禁向 `utiny-driver`/`utiny-cli` 注入语言特化硬编码或任何 Agent/Harness 协议字段，并统一纳入纯编译器四道发布门（全部 12 个 profile）；
3. 编译器本体在离线发现（`pyproject.toml`/`CMakeLists.txt`/`compile_commands.json`/`Cargo.toml`）、编译、链接与运行时始终完全离线确定；外部原生对照工具链自动安装与锁定 `commit SHA` 的 GitHub 真实开源仓库拉取严格隔离于独立验收脚本，严禁提交第三方源码进主仓库；全工作区维持零未批新增第三方 Rust crate（R5）。

### C8.7 0.8+ 原生多语言编译器基础设施与六大纵深演进范围（2026-12-03 经用户书面批准）

在完整保留 `0.1–0.6` 与开发中 `0.7`（全部 12 个 profile 及 `utiny.ir.v1`/`utiny.ir.v2`）100% 零回归，且继续严守 C3 / C8.5 纯编译器边界（零 Harness/Loop/Agent 协议）的前提下，批准按 [ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md) 与 [SPEC-NATIVE-001](./specs/SPEC-NATIVE-001.md) 将 `UTinyCompiler` 纵向升级为**原生多语言编译器基础设施**（于 `0.7` 合流后启动 Phase 1 M1 编码），分五阶段覆盖六大纵深支柱：
1. **双模式确定性契约**：`check` / `graph` / `--explain` / `--emit llvm-ir` / `--target utiny-vm64-v2` / 未来 `--miri` 维持 **100% 离线确定性且零外部进程**；显式 `--target native` 允许经由可审计、净化环境的 `ToolchainDriver` 调用宿主原生工具链（`clang`/`cc`/`ld`/`ar`），解除 C8.2/C8.3 中对原生代码生成与宿主链接的延期限制；
2. **Phase 1 起步范围（[SPEC-NATIVE-001](./specs/SPEC-NATIVE-001.md)）**：新增独立 crate `crates/utiny-backend`，落地对称下游 `CodegenBackend` SPI、`ToolchainDriver`、现代不透明指针 `llvm-ir`（`.ll` → `clang`/`ld`）主力后端、DWARF 源码行号与按需模块化静态运行时（纯 C11/C23 零运行时直链系统 `libc`），不再将虚拟机作为唯一主执行路径；
3. **Phase 2–5 纵深演进规划**：依次推进 HIR/SSA LIR 分层与中端优化管线 + `c11-emit` 后端（Phase 2）、`utiny.abi.v1` 跨语言混编与原生 FFI 链接（Phase 3）、Query 红绿微粒度增量引擎与前端公共层重构（Phase 4）、以及过程间分析 + 内置 Miri/Loom 审计引擎 + `wasm32`/直接 `.o` 后端评估（Phase 5）；全程维持零未批新增第三方 Rust crate（R5）。

### C8.8 前端 crate 拆分与 300 行文件规则（2026-12-05 经用户批准拆分计划）

在完整保持全部 12 个内置 profile 的可观察行为、诊断与产物零回归，且 `utiny_frontends::*` 全部对外路径不变的前提下，批准按 [ADR-019](../decisions/adr/ADR-019-frontend-crate-split-and-module-boundaries.md) 把 `crates/utiny-frontends` 按职责拆成九个 workspace 内部 crate（`utiny-frontend-spi`、`utiny-stdlib`、`utiny-frontend-cpreproc`、`utiny-frontend-c`、`utiny-frontend-go`、`utiny-frontend-minilang`、`utiny-frontend-python`、`utiny-frontend-cpp`、`utiny-frontend-rust`），`utiny-frontends` 保留为组合根：
1. **依赖边界由测试强制**：`tests/frontend_crate_layout.rs`（`TEST-LAYOUT-01…06`）随全量运行——新 crate 不得依赖 `utiny-frontends`、`utiny-driver`、`utiny-cli`、`utiny-backend`、`utiny-lir`，语言 crate 之间不得互相依赖；
2. **零新增第三方 Cargo 依赖**（R5）：`Cargo.lock` 只由 cargo 写入，新增条目仅为上述 workspace 内部 crate；
3. **300 行文件规则**：前端十个 crate 的 `src/` 下每个 `.rs` 文件不超过 300 行（[docs/coding/style-and-naming.md](./coding/style-and-naming.md) L6）；函数体或 trait impl 本身超限的文件按 ADR-019 登记行数上限，只能变短。登记豁免条目的真正拆分是另一轮工作，本条不承诺；
4. **纯编译器边界不变**（C3 / C8.5）：拆分只重排代码位置与依赖方向，不引入任何 Harness、Loop 或 Agent 协议，也不等同于 ADR-018 Phase 4 规划的「前端公共层重构」。

## C9 Gate 顺序

严格按 G1 → G1.5 → G2 → G3 → G3.5 → G4 → G5 → G5.5。未确认的 Gate 不产生下一阶段产物。G2、G3.5 和 G5.5 确认前不写业务代码，G5.5 确认后按实现合约进入实现阶段。

## C10 追溯与纯编译器发布门（2026-12-03 经用户修订）

以**纯编译器发布门**替代旧 Harness OMTM（`0.1–0.7` 执行前四道门，`0.8+` Phase 1 起同步启用第五道 Native Backend Oracle）：
1. **Compiler Oracle**：全部受支持语言 profile 的编译、链接与确定性验证执行正确性；
2. **Diagnostics Quality Oracle**：`rustc` 级严格静态检查（`error` + `warning` + `--deny-warnings`）、多错恢复、毒化抑制、`short`/`human`/`json` 纯诊断输出与 100% `--explain` 覆盖；
3. **Incremental & Parallel Parity**：`--jobs 1/2/4/8` 与跨进程暖增量（Early Cutoff / 未来 Query 增量）同 `--full --jobs 1` 严格等价；
4. **Frontend SPI Contract**：`LanguageFrontend` 通用契约与零侵入多语言接入端到端验证；
5. **Native Backend & Optimizer Oracle（0.8+ 启用）**：`CodegenBackend` SPI 契约、`ToolchainDriver`（`clang`/`cc`/`ld`）原生产物脱离 `utiny` 独立运行，以及 `VM(Oracle) == Native(-O0) == Native(-O2) == 上游参考编译器` 逐字节等价。
产品决策、规格、测试 ID 与验收证据通过稳定 ID 互相引用。

## G2 确认记录

本文件与 ./docs/specs/ 目录已于 2026-12-01 经用户确认，作为 G2 产物。同日按用户反馈明确 C3 的产品主体和验收顺序。G3 及后续阶段以本宪法和已确认规格为依据。
