# ADR-015：回归纯编译器边界、剥离 Agent/Harness/Loop 协议层与 `rustc` 级严格静态检查架构

- 状态：已批准（2026-12-03，用户确认 `approve_all_m0` / `c11_balanced_warnings` / `pure_rustc_human`）
- 关联规格：[SPEC-CHECK-001](../../specs/SPEC-CHECK-001.md)、[SPEC-DIAG-001](../../specs/SPEC-DIAG-001.md)、[SPEC-FEEDBACK-001](../../specs/SPEC-FEEDBACK-001.md)、[SPEC-SPI-001](../../specs/SPEC-SPI-001.md)
- 关联宪法：[docs/specs/constitution.md](../../specs/constitution.md)（修订 C3 / C8 / C10，新增 C8.5 纯编译器回归边界）

## 1. 背景与决策动因

此前 0.1–0.4 迭代在编译器核心之外叠加了大量面向外部 Agent 的编排协议与控制层（`loop_engine`、`action_plan`、`overlay`、`events`、`semantics`、`evidence`、`utiny.response.v1` 控制信封及 `capabilities`/`project inspect`/`query`/`impact`/`verify`/`suggest-verify` 等非编译器子命令）。这导致：
1. 核心职责膨胀，Driver 与 CLI 被大量非编译器概念（`request_id`、`coverage`、`loop_delta`、`stop_signal`、`next_actions`、`hypothetical_snapshot_id`）侵入；
2. 事实上，对标 `rustc` 的经验已经证明：人类开发者与外部 Coding Agent 只需要一个**严格、快速、确定性、诊断精准的纯编译器**，不需要任何编译器内置的 Agent 协议或编排引擎。

本 ADR 冻结 M0–M3 回归纯编译器定位的完整清理边界、CLI/JSON 契约与严格静态检查架构。

## 2. 完整资产盘点：《删除 / 精简 / 保留资产清单》

### 2.1 彻底删除（DELETE）

| 资产类型 | 路径 / 项 | 删除原因 |
|---|---|---|
| Driver 源码 | `crates/utiny-driver/src/loop_engine.rs` | Loop 进展/震荡状态机属外部 Agent 编排职责 |
| Driver 源码 | `crates/utiny-driver/src/action_plan.rs` | `action_plan` 任务规划属外部 Agent 职责 |
| Driver 源码 | `crates/utiny-driver/src/overlay.rs` | 内存试探补丁与假设快照属 Agent 试错协议 |
| Driver 源码 | `crates/utiny-driver/src/events.rs` | JSONL `utiny.events.v1` 事件流与响应字节裁剪属 Agent 协议 |
| Driver 源码 | `crates/utiny-driver/src/semantics.rs` | `query`/`impact` 属 IDE/Agent 查询服务，非纯编译器 CLI |
| Driver 源码 | `crates/utiny-driver/src/evidence.rs` | `verify --plan` 属 Harness 断言执行器 |
| CLI 子命令与参数 | `capabilities`、`project inspect`、`query`、`impact`、`verify`、`suggest-verify`、`diagnostic explain`（替换为 `--explain CODE`）、`--overlay`、`--prev-snapshot`、`--history`、`--format jsonl`、`--max-response-bytes`、`--format json` 旧信封模式 | 非纯编译器界面 |
| 协议信封与字段 | `Response` (`utiny.response.v1`)、`request_id`、`coverage`、`action_plan`、`loop_delta`、`overlay_result`、`stop_signal`、`next_actions`、`preconditions`、`hypothetical_snapshot_id`、`alternatives` | 非编译器控制信封字段 |
| Schema 文件 | `docs/detailed-design/api-contracts/events-v1.schema.json`、`docs/detailed-design/api-contracts/response-v1.schema.json`（由 `diagnostic-json.schema.json` 取代） | 旧 Agent 控制信封契约 |
| 专属测试 | `crates/utiny-cli/tests/harness.rs`、`crates/utiny-cli/tests/protocol.rs`、`tests/loop_engine_contract.rs`、`tests/v04_loop_protocol_unit.rs`、`tests/semantic_queries.rs`、`tests/verification.rs` | 专测已删除的 Harness/Loop/Query/Verify 协议 |
| 废弃规格/ADR | `SPEC-HARNESS-001`、`SPEC-LOOP-001`、`SPEC-METRIC-001`、`SPEC-CAP-001`、`SPEC-SEM-001`、`SPEC-EVID-001` 与 `ADR-004`、`ADR-013` 标记为 `DEPRECATED（2026-12-03 纯编译器回归）` 并从现行规格索引移入废弃区 | 保留历史决策可追溯性同时解除现行门禁耦合 |

### 2.2 精简重构（SLIM / REFACTOR）

| 资产 | 精简内容 |
|---|---|
| `crates/utiny-core/src/diagnostic.rs` | 移除 `next_actions`、`alternatives`、`preconditions`、`snapshot_id`（Suggestion 改为简洁 `DiagnosticSuggestion { message, file, byte_start, byte_end, replacement, applicability }`）；保留 `code`、`severity`（`error`/`warning`/`note`）、`stage`、`message`、`primary`、`location`、`related`（含宏展开回溯）、`expected`、`actual`、`help`、`note`、`suggestion`、`fingerprint`、`suppressed_cascade_count`、`DiagnosticLimits`、`LineIndex` |
| `crates/utiny-core/src/diagnostic_explain.rs` | 移除 `ExplainRule.next_actions`，保留 `code`/`summary`/`rule`/`applicable_profiles`/`examples`（正反例） |
| `crates/utiny-driver/src/lib.rs` & `artifact_io.rs` & `diagnostics.rs` & `graph.rs` | 移除 `Request`/`Response` 协议信封，收敛为纯编译器 Rust API：`Session::check`、`Session::build`、`Session::run_artifact`、`Session::graph`、`explain_code(code)`；新增 `deny_warnings: bool`；清理 `facts.rs` 若无剩余调用方或精简为静态检查内部辅助 |
| `crates/utiny-frontends/src/{spi.rs, registry.rs, minilang/mod.rs}` | 移除 `LanguageFrontend::capabilities()` 与 `FrontendCapabilities`、`AnalysisFacts` 外部查询耦合，保留 `ProfileDescriptor`、依赖提取、单元/项目编译（支持 `DiagnosticBag` 多错误 + 警告）、`stdlib_archives`、`explain_rules`、`build_suggestions` |
| `crates/utiny-cli/src/main.rs` & `render.rs` | 固化纯编译器 CLI：`check`、`build`、`run`、`graph`、`--explain CODE`，支持 `--error-format short|human|json`、`--max-errors N`、`--deny-warnings`、`--jobs N`、`--full`、`--cache-dir`、`--cache-max-bytes`、`--manifest|--root|--compile-commands`；`render.rs` 输出干净的 `rustc` 风格 `short`/`human`/`json`（逐条 NDJSON，严格匹配 `diagnostic-json.schema.json`） |
| `src/lib.rs` | 移除所有 Agent/Harness/Loop 公开重导出，仅导出纯编译器库类型 |
| 测试迁移 | 迁移 `tests/m1_scalars.rs`..`tests/m6_parity_compat.rs`、`tests/v03_m1..m5.rs`、`tests/frontend_spi_contract.rs`、`tests/rustc_diagnostics_parity.rs`、`tests/v04_diagnostics_unit.rs`、`tests/v04_frontend_recovery.rs`、`tests/snapshot.rs`、`tests/incremental_parity.rs`、`tests/diagnostic.rs`、`crates/utiny-cli/tests/m6_cli.rs` 中对旧 `Request::Verify`/`Capabilities`/`ProjectInspect`/`Query`/`Response` 的调用，改为直接调用纯编译器 `Session::check`/`build`/`graph`/`explain_code` 与 `utiny-ir` 执行器，确保 100% 语言/类型/增量/并发/SPI 测试覆蓋零丢失 |
| 治理与门禁 | 修订 `docs/specs/constitution.md`（C3/C8/C10，新增 C8.5）、`AGENTS.md`（≤ 100 行，R3/R4/R8 改为纯编译器门禁）、`scripts/self-check.sh`（将 `response-v1.schema.json` 校验改为校验 `diagnostic-json.schema.json` 且断言不含编排字段）、`validators/validation-matrix.md`、`docs/specs/README.md` |

### 2.3 完整保留（KEEP — 严禁破坏）

- Workspace 5-crate 分层与 4 个直接第三方依赖：`serde`、`serde_json`、`sha2`、`rayon`（零新增）。
- 全部语言前端与特性：`c0-safe/0.1`、`go0/0.1`、`c11/0.2`、`go1/0.2`、`c11/0.3`、`go1/0.3`、`minilang/0.1`（`LanguageFrontend` SPI + `FrontendRegistry`）。
- 全部 0.3 工程化核心：离线生态发现（`workspace.rs`：`go.mod`、`compile_commands.json`、`-I`/`-D`）、C11 预处理器（`preproc.rs`）、Go 多包导入与 `init()`（`packages.rs`）、确定性虚拟标准库（`stdlib/`）、分模块 `.utmod`/`.utlib` 与 IR 链接器（`module.rs`、`linker.rs`）、IR v1/v2 校验与确定性 VM（`verify.rs`、`vm.rs`）、一等公民依赖分析图（`graph.rs`：`text`/`json`/`dot`）、波次并行编译（`parallel.rs`）与跨进程持久化 Early Cutoff 缓存（`cache.rs`）。
- 全部真实项目差分验收脚本：`scripts/acceptance/real-language-binaries.sh`、`scripts/acceptance/github-real-projects.sh`。

## 3. 备选方案对比

| 方案 | 做法 | 优点 | 缺点 | 裁决 |
|---|---|---|---|---|
| 方案 A（推荐） | 彻底剥离 Harness/Loop/Query/Verify/Response 信封，统一 `rustc` 风格 CLI 与纯诊断 NDJSON（`diagnostic-json.schema.json`），将全部既有语言测试无缝迁移至纯 `Session` API | 边界彻底干净、代码量显著减少、无死代码与协议维护债、对标 `rustc` 体验最佳 | 需在 M1 同步迁移既有测试辅助函数与更新 `compiler_cli`/`compiler_oracle` 渲染格式断言 | **采用** |
| 方案 B | 在 CLI 隐藏 Agent 子命令但保留 `utiny-driver` 内部 `Response`/`loop_engine`/`semantics`/`evidence` 模块以兼容旧测试 | M1 改动少 | 违背“彻底剥离非编译器职责”原则，长期留下数千行死代码并拉低覆盖率 | 拒绝 |

## 4. 治理与门禁修订草案摘要

- **`docs/specs/constitution.md`**：
  - **C3（纯粹编译器定位）**：`UTinyCompiler` 只是本地多语言编译器（C0/Go0/C11/Go1/`minilang` + SPI），不内置任何 Harness Engine、Loop Engine、Agent 编排信封或 IDE/MCP/LSP 服务；对外只提供严格静态/运行检查、链接、确定性执行、依赖图与 `rustc` 级诊断反馈。
  - **C8.5（0.5 纯编译器回归与严格静态检查范围）**：记录本次彻底剥离与 `SPEC-CHECK-001` 严格静态检查矩阵。
  - **C10（发布门与新 OMTM）**：以**纯编译器发布门（Compiler Oracle + Diagnostics Quality Oracle + Incremental/Parallel Parity + Frontend SPI Contract）**取代旧 Harness OMTM。
- **`AGENTS.md`**（严格保持 ≤ 100 行）：
  - R3：先验证普通 CLI 冷缓存构建、VM 运行、依赖图与 `rustc` 级诊断（`compiler_cli`、`compiler_oracle`、`rustc_diagnostics_parity`），再验证通用前端 SPI（`frontend_spi_contract`）。
  - R4：只执行经校验的 IR，增量/并行须与 `--full --jobs 1` 严格字节级等价（`ir_vm`、`incremental_parity`、`v03_m5_parallel_incremental`）。
  - R8：发布前核对纯编译器四道门（Compiler Oracle + Diagnostics Quality + Incremental/Parallel Parity + SPI Contract）及 `cargo llvm-cov --fail-under-lines 80`。
- **`scripts/self-check.sh`**：
  - 将第 21–29 行 `response-v1.schema.json` 检查替换为校验 `docs/design/api-contracts/diagnostic-json.schema.json`（确认包含 `code`/`level`/`stage`/`message`/`spans`/`rendered` 且禁止存在 `request_id`/`action_plan`/`loop_delta`/`stop_signal`/`next_actions`）。

## 5. 验证方式

- M1：`cargo build --locked --workspace`、`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace --all-targets`、`cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`、`bash scripts/self-check.sh`、`bash scripts/acceptance/github-real-projects.sh`。
- M2–M3：新增严格静态检查与 `rustc` 诊断精度/100% `--explain` 覆盖/三格式渲染/并行与增量等价测试套件，全量门禁与 6 个真实 GitHub 项目零回归。
