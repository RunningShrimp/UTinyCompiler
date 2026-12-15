# UTinyCompiler G3 技术计划（含 2026-12-03 原生编译器基础设施演进总览）

> 历史确认与现行演进说明：G3 首版技术计划于 2026-12-01 确认（作为 `0.1` C0/Go0 + `utiny-vm32-v1` 实施基线，下文保留原始 G3 确认记录以确保可追溯性）。2026-12-03 经用户先后批准纯编译器回归（[ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md)）、`0.7` 三语言扩展（[ADR-017](../decisions/adr/ADR-017-ir-v2-polyglot-extensions.md)）与 `0.8+` 原生多语言编译器基础设施六大纵深支柱（[ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)、[SPEC-NATIVE-001](../specs/SPEC-NATIVE-001.md)），项目现行技术架构演进如下：
> - **现行定位**：纯粹原生多语言编译器基础设施（上游 `LanguageFrontend` SPI × 分层 HIR / 极简正交 SSA LIR 与优化管线 × 下游 `CodegenBackend` SPI 调用本机 `clang`/`cc`/`ld`/`ar` 产出独立原生二进制与库；内置 VM 降格为兼容目标与 Miri/Loom 级验证差分 Oracle，不做胖虚拟机，严禁 Harness/Agent 协议）；
> - **Workspace 演进拓扑**：在既有 5 个核心 crate（`utiny-core`、`utiny-ir`、`utiny-frontends`、`utiny-driver`、`utiny-cli`）之上，待 `0.7` 合流后分阶段新增 `utiny-backend`（Phase 1）、`utiny-lir`（Phase 2）与 `utiny-query`（Phase 4），严格保持单向无环依赖方向（`utiny-cli -> utiny-driver -> {utiny-frontends, utiny-backend, utiny-lir, utiny-query} -> utiny-ir -> utiny-core`）及零未批新增第三方 Cargo 依赖（R5，当前仅保留经批的 `serde`/`serde_json`/`sha2`/`rayon`）。
> - **前端拓扑（2026-12-06，[ADR-019](../decisions/adr/ADR-019-frontend-crate-split-and-module-boundaries.md)）**：`utiny-frontends` 已按职责拆成九个 workspace 内部 crate——`utiny-frontend-spi`（SPI 契约、分析事实、依赖图算法）、`utiny-stdlib`（虚拟标准库数据与内建 IR 模块）、`utiny-frontend-cpreproc`（C 预处理器）与六个语言 crate `utiny-frontend-{c,go,minilang,python,cpp,rust}`；`utiny-frontends` 保留为组合根并回导出全部旧路径，上面的依赖方向不变（`utiny-frontends` 及其下的前端 crate 仍只在 `utiny-ir` 之上）。语言 crate 之间不得互相依赖、新 crate 不得依赖 `utiny-frontends`/`utiny-driver`/`utiny-cli`/`utiny-backend`/`utiny-lir`，前端 crate 的 `.rs` 文件不超过 300 行（登记豁免除外），均由 `tests/frontend_crate_layout.rs` 随全量测试强制；零新增第三方依赖。

---

## 首版 G3 技术计划记录（2026-12-01 确认基线）

## Cargo workspace

实现采用仓库根目录的 Cargo workspace。编译器能力按职责拆分为 `utiny-core`（输入、快照和诊断）、`utiny-ir`（共享 IR、产物和 VM）、`utiny-frontends`（C0 与 Go0 前端）、`utiny-driver`（统一 Driver 与协议）和 `utiny-cli`（`utiny` 命令行）。所有工程门禁从仓库根目录以 `--workspace` 运行，集成测试归属于提供公共 Driver facade 的 workspace package。

## 目标

在 Rust 2024、最低 Rust 1.85 和 Cargo 工作区内，先实现可独立使用的 C0、Go0 编译器。普通 CLI 从显式源码完成检查、构建、生成共享类型化 CFG IR、确定性解释执行并报告失败。随后在同一核心上提供结构化诊断、语义查询、增量和快照证据，支持外部 Agent Harness 集成。

## 架构决策

采用独立语言前端、共享事实与执行 IR 的方案。CLI 和 Rust 库调用同一个 Driver。Driver 先捕获不可变源码快照，再按需运行前端阶段。前端产生带来源 HIR，同时投影语义事实并 lowering 到共享 IR。IR 在解释执行前必须通过结构校验。

## 限界上下文

| 上下文 | 负责 | 依赖 |
|---|---|---|
| Source / Project | 显式清单、字节捕获、快照摘要、路径和输入错误 | std、sha2 |
| Frontend C0 | C0 词法、语法、声明可见性、类型和 lowering | Source、共享诊断、IR |
| Frontend Go0 | Go0 词法、分号、同包绑定、类型和 lowering | Source、共享诊断、IR |
| Semantic Facts | 符号、类型、引用、调用、依赖、来源映射 | 两个 HIR、快照 |
| Shared IR / VM | 类型化 CFG、验证、预算和解释执行 | HIR、快照、目标 |
| Driver / Protocol | 操作编排、单响应 JSON v1、退出码、结果聚合 | 全部公开上下文 |
| Incremental / Cache | 解析缓存、Session 复用、失效、回退和全量等价 | Source、Frontend、Semantic |
| Evidence / Verify | 检查计划、状态聚合、产物摘要和证据引用 | Driver、IR、VM |

依赖方向从 CLI/Driver 指向阶段模块。前端不依赖 CLI，VM 不依赖源语言 AST，缓存不改变阶段语义，协议不复制内部对象。

## 共享契约

- Session::execute(Request) -> Response
- ProjectInput 捕获为 SnapshotId
- Diagnostic 使用稳定 code、category、stage、primary、related、expected、actual 和 constraint ID
- ProgramIr 由 verify_ir 转为 VerifiedIr
- run(VerifiedIr, EntryPoint, args, RunLimits) -> RunOutcome
- VerificationPlan 聚合为 OverallStatus
- JSON 信封版本为 utiny.response.v1

## 交付阶段

1. 基础输入、快照、诊断、Driver 和 IR 类型。
2. IR 验证、.utir 产物限制和 VM。
3. C0 前端、C0 负例和语义 lowering。
4. Go0 前端、Go0 负例和语义 lowering。
5. Driver 集成、普通 CLI 的 build/run、静态检查和 Compiler oracle。
6. 语义查询和直接影响。
7. 验证证据和状态聚合。
8. 解析缓存、Session 复用和全量等价。
9. 在同一 CLI 与 Rust 库上扩展 Agent 操作及 JSON v1。
10. 在 Compiler oracle 通过后接入两语言 Harness、规范符合性、增量基线和发布报告。

详细文件分工和测试顺序沿用 P0 实现计划（../superpowers/plans/2026-12-01-utinycompiler-p0.md）。该计划的 10 个任务是实现阶段输入，不能绕过 G3.5 详细设计和 G5.5 编码合约。

## 依赖策略

直接依赖限定为 serde/serde_json、sha2、num-bigint 和 clap。新增依赖需要写出需求、影响面、替代方案和兼容 Rust 1.85 的证据，并由用户批准。

## 缓存与一致性边界

CLI 磁盘缓存只保存文件级词法和解析结果，默认路径为 .utiny/cache/parse-v1，目录软上限 64 MiB。Rust Session 最多保留两份已提交分析基线。任何缓存命中先验证内容摘要和依赖环境。损坏、不兼容、并发不可读和未完成结果按 miss 或回退处理。

## 风险与回滚

| 风险 | 触发 | 回滚 |
|---|---|---|
| IR 契约变化 | 字段、类型、终结符或来源规则变化 | 提升格式版本，保留旧读取拒绝并更新黄金样例 |
| 增量不等价 | 任一固定编辑步骤与全量结果不同 | 关闭复用路径，强制全量，修复失效边界后重测 |
| 诊断范围不稳定 | 同一输入排序或范围变化 | 固定排序和字节偏移，增加黄金诊断 |
| 缓存污染 | 摘要、版本或临时条目不一致 | 删除条目并按 miss 重建，不发布未完成条目 |
| 工具链不可用 | Rust 或覆盖率工具缺失 | 在实现前安装并记录版本，禁止宣称构建通过 |

## 验证命令

- cargo build --locked --workspace
- cargo test --locked --workspace --all-targets
- cargo fmt --all -- --check
- cargo clippy --locked --workspace --all-targets -- -D warnings
- cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80

## G3 确认记录

架构、限界上下文、依赖约束、缓存边界和验证命令已确认，详见 [G3.5 详细设计](../design/README.md)。
