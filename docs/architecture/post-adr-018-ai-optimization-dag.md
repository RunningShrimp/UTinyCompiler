# Post-ADR-018 AI 友好度专项优化任务 DAG 与执行计划（2026-12-08）

> **设计依据**：[UTinyCompiler 下一步优化方向与 AI 友好度演进路线图](../reviews/ai-friendly-optimization-roadmap-2026-12-08.md)
> **前置蓝图**：[ADR-018 原生多语言编译器基础设施总蓝图](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md) 与 [ADR-018 任务 DAG](./adr-018-work-dag.md)
> **工作状态源**：[docs/tasks/tasks.md](../tasks/tasks.md)（旅程阶段 6，`T14`–`T26`，29/29 已闭环）
> **2026-12-11 验收勾选（证据锚）**：Phase 1/门禁——本机全仓 152 块 968 passed（HEAD 950706d）+ 容器离线全链 exit 0（`scripts/verify-in-container.sh`，llvm-cov ≥80%）；Phase 2——`docs/acceptance/evidence/phase2-lowering-matrix.md`（12/12 profile 达 SSA LIR）+ P2.2b v1→v2 桥接；Phase 3——SPEC draft.27 M0 批准（e75073f）+ P3.1 全闭 + P3.2a–f（`tests/abi_mixed_go_c` 混编套件）；Phase 4——`docs/acceptance/evidence/adr-018-p44-phase4-exit-2026-12-09.md`（P4.1–P4.4）；Phase 5——`adr-018-p51a…p51d`（`--miri`/`--explore-concurrency`/wasm32）+ 过程间分析五类 + 容器 wasm-ld 门禁。
> **架构红线**：严格遵守 `AGENTS.md`（R1–R8）与 `docs/specs/constitution.md`（C3 / C8.5 / C8.7 / C8.8）——纯原生多语言编译器核心零 Agent 编排信封、核心 Cargo workspace 零未批新增第三方依赖。

---

## 1. 文档职责映射与同步规则

| 文件 | 唯一职责 | 更新顺序 |
| :--- | :--- | :--- |
| `docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` | 为什么做（五维差距诊断与路线图依据） | 方向变更时最先更新 |
| `docs/architecture/post-adr-018-ai-optimization-dag.md`（本文） | 怎么做与何时启动（前置门禁、DAG 依赖、写入边界、批次编排） | 拆解或依赖调整时更新 |
| `docs/tasks/tasks.md`（`T14`–`T26`） | 做什么与当前状态（勾选状态、TDD 证据、验收命令与提交锚点） | **与对应代码提交同一次 commit 同步更新** |

---

## 2. 前置启动门禁（Entry Gate：`G-OPT-0`）

本计划所有任务（`T14`–`T26`）当前状态统一为 **`blocked-by: ADR-018`**。**仅当 `ADR-018` Phase 1–5 全部完成并留存绿态验证证据后，才解锁 Wave 1 启动执行。**

### 2.1 解锁检查清单（全部满足方可启动）

- [x] **ADR-018 Phase 1**：原生后端（`llvm-ir` + DWARF + 模块化静态运行时）维持全绿，无回归。
- [x] **ADR-018 Phase 2**：全部 12 个内置 profile 统一经 `HIR → LIR → verify_lir_ssa → PassManager → native`（含 `c11-emit` 扩展），完成 `VM == Native -O0 == Native -O2` 三方差分。
- [x] **ADR-018 Phase 3**：`utiny.abi.v1` 完整落地，`C+++C`、`C+Go`、`Rust+C` 三组真实混编工程与 `-L/-l` FFI 验收全绿。
- [x] **ADR-018 Phase 4**：`crates/utiny-query` 红绿微粒度增量查询引擎与 `utiny-frontends/common` 公共层落地，暖增量与 `--full --jobs 1` 字节等价。
- [x] **ADR-018 Phase 5**：过程间静态分析、`utiny check --miri`、`utiny check --explore-concurrency`（有界 DPOR）、`wasm32` 与直接 `.o` 输入验收完成。
- [x] **基线门禁全绿**：`cargo build --locked --workspace`、`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace --all-targets`、`bash scripts/self-check.sh` 全部 exit 0。

### 2.2 与优化文档的去重映射（已由 ADR-018 承担，本批次不重复立项）

| 优化路线图编号 | 内容 | 归属 | 说明 |
| :--- | :--- | :--- | :--- |
| P1-4（`--miri` 部分） | `utiny check --miri` 内存安全审计 | ADR-018 Phase 5（支柱 5） | `G-OPT-0` 解锁时已就绪；本计划仅在 `T17` 交付可复现验证容器 |
| P2-1 | 12 profile 非平凡三方差分 + `c11-emit` 扩展 | ADR-018 Phase 2（支柱 1/2/3） | `G-OPT-0` 解锁时已就绪 |
| P2-2 | Go/Rust 接入 `ModularV2` 与 C+Go / Rust+C 混编 | ADR-018 Phase 3（支柱 4） | `G-OPT-0` 解锁时已就绪 |
| P2-3 | `crates/utiny-query` 红绿查询引擎 + `utiny-frontends/common` | ADR-018 Phase 4（支柱 6） | `G-OPT-0` 解锁时已就绪；`T22`（`utiny query` CLI）直接构建在其之上 |
| P3-2 | `--explore-concurrency`、`wasm32`、直接 `.o` 输入、过程间分析 | ADR-018 Phase 5（支柱 5/3） | `G-OPT-0` 解锁时已就绪 |

---

## 3. 任务依赖 DAG 与并行批次

```text
[G-OPT-0: ADR-018 Phase 1–5 全部完成验收]
 │
 ├── Wave 1（门禁止血与上下文减噪，4 任务互不写同一文件，可全并行）
 │    ├─> T14 (OPT-01) 修复 CI 断裂门禁 + Linux/Rust 1.85 矩阵
 │    ├─> T15 (OPT-02) 瘦身 INSTANCE.md 活体索引 + 清理上下文噪音
 │    ├─> T16 (OPT-03) 升级 .claude/settings.json 内环秒级门禁
 │    └─> T17 (OPT-04) 可复现容器验证底座 (Dockerfile.verify)
 │
 ├── Wave 2（纯编译器 ACI 契约补完与架构边界加固，依赖 Wave 1，注意 CLI 子目录写入隔离）
 │    ├─> T18 (OPT-05) JSON 截断/级联 note + json-compact + Usage/IO JSON 化 + Schema 对齐
 │    ├─> T19 (OPT-06) utiny info 自省 + CLI 参数统一 + E-ABI-* 100% --explain
 │    ├─> T20 (OPT-07) 全工作区 crate 依赖白名单 + 纯 Rust self-check
 │    └─> T21 (OPT-08) 高频机械拆分文件语义重命名 + 拆分器命名约束  [建议排在 T18 之后避免重命名冲突]
 │
 ├── Wave 3（语义代码智能开放与零幻觉机器文档，依赖 T18 + T19 + T21 + ADR-018 Phase 4）
 │    ├─> T22 (OPT-09) 基于 utiny-query / AnalysisFacts 开放只读 utiny query CLI
 │    └─> T23 (OPT-10) 生成并由 CI 门禁守护 llms.txt / llms-full.txt  [依赖 T19 + T22 CLI 冻结]
 │
 └── Wave 4（外部薄壳 MCP、多 Agent 协作规范与 6 大指标评测闭环，依赖 Wave 3）
      ├─> T24 (OPT-11) 核心外独立薄壳 MCP Server (tools/utiny-mcp/)
      ├─> T25 (OPT-12) 固化 git worktree + Doer/Reviewer 协作协议并清理临时规则
      └─> T26 (OPT-13) 质量趋势快照 JSONL + 6 大 AI 友好度量基准评测
```

> **防写冲突提醒**：Wave 2 中 `T18` 会修改 `crates/utiny-cli/src/render/tab_width.rs` 与 `crates/utiny-core/src/diagnostic/`，而 `T21` 会将其重命名为语义文件名（如 `formats.rs`、`types.rs`）。因此同一批次内应**先合并 `T18` 再执行 `T21`**，避免无意义的跨文件合并冲突；`T23`（`llms.txt`）应在 `T19`（`utiny info`）和 `T22`（`utiny query`）CLI 形态冻结后再定稿。

---

## 4. 任务总览与写入边界矩阵

| 任务 ID | 路线图映射 | 批次 | 优先级 | 依赖 | 主要写入边界（严格隔离） | 计划提交标题（Conventional Commit） |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **T14** | P0-1 | Wave 1 | P0 | `G-OPT-0` | `.github/workflows/ci.yml` | `ci: replace removed harness test with pure-compiler release gates and platform matrix` |
| **T15** | P0-2 | Wave 1 | P0 | `G-OPT-0` | `docs/project/INSTANCE.md`、`docs/archive/`、`docs/specs/deprecated/`、`AGENTS.md`、清理噪音文件 | `docs: slim INSTANCE.md to live status index and archive legacy specs` |
| **T16** | P0-3 | Wave 1 | P0 | `G-OPT-0` | `.claude/settings.json`、`scripts/pretool-protect.py`、`scripts/posttool-rust-gate.py` | `chore(harness): protect Cargo.toml and add fast PostToolUse rust gate` |
| **T17** | P1-4(容器) | Wave 1 | P0 | `G-OPT-0` | `Dockerfile.verify`、`scripts/verify-in-container.sh`、`docs/quickstart.md` | `chore(ci): add reproducible offline verification container with llvm-cov and wasm-ld` |
| **T18** | P0-4 + P1-2(compact) | Wave 2 | P0 | `T14`, `T16` | `crates/utiny-core/src/diagnostic/`、`crates/utiny-cli/src/render/`、`crates/utiny-cli/src/command_line.rs`、`crates/utiny-cli/tests/` | `feat(cli): emit structured truncation/usage json and add json-compact format` |
| **T19** | P1-1(info/explain) | Wave 2 | P1 | `T14`, `T16` | `crates/utiny-cli/src/{main,options,abi_commands}.rs`、`crates/utiny-core/src/diagnostic_explain.rs`、`tests/abi_*` | `feat(cli): add read-only utiny info command and complete E-ABI explain coverage` |
| **T20** | P1-3(边界/自检) | Wave 2 | P1 | `T14`, `T15` | `tests/crate_file_layout.rs`、`tests/schema_self_check.rs`、`scripts/self-check.sh` | `test(layout): enforce workspace crate dependency matrix and pure-rust schema checks` |
| **T21** | P1-3(重命名) | Wave 2 | P1 | `T18`, `T20` | `crates/utiny-{core,cli,driver,frontend-cpreproc}/src/`、`scripts/refactor/split_files.py` | `refactor: rename mechanically split core files to semantic module names` |
| **T22** | P1-2(query) | Wave 3 | P1 | `T18`, `T19`, `T21` | `crates/utiny-driver/src/`、`crates/utiny-cli/src/`、`tests/query_cli.rs` | `feat(cli): expose read-only semantic utiny query command over utiny-query` |
| **T23** | P1-1(llms.txt) | Wave 3 | P1 | `T19`, `T22` | `llms.txt`、`llms-full.txt`、`tests/llms_txt_sync.rs` | `docs: add machine-readable llms.txt and llms-full.txt with drift tests` |
| **T24** | P3-1 | Wave 4 | P2 | `T22`, `T23` | `tools/utiny-mcp/`（核心 workspace 外独立目录） | `feat(tools): add zero-invasion thin MCP adapter wrapping headless utiny CLI` |
| **T25** | P3-3(协作) | Wave 4 | P2 | `T15`, `T16` | `docs/coding/commit-and-pr.md`、`docs/coding/self-repair.md`、`.deja/live_rules.jsonl` | `docs(coding): standardize git worktree isolation and Doer/Reviewer workflow` |
| **T26** | P3-3(度量) | Wave 4 | P2 | `T17`, `T22`, `T24` | `docs/verification/quality-snapshots.jsonl`、`benchmarks/ai-eval/`、`docs/verification/ai-eval-report.md` | `chore(eval): add quality snapshot ledger and six-metric AI harness benchmark` |

---

## 5. 逐任务详细规格（TDD 步骤、验收标准与验证命令）

### Wave 1：门禁止血与上下文减噪

#### `T14`（`OPT-01`）：修复外环 CI 断裂门禁并补齐 Linux / Rust 1.85 跨平台矩阵
- **目标**：消除 `.github/workflows/ci.yml:68-69` 残留的失效 `--test harness` 步骤，把 CI 与 `AGENTS.md` R8 四道纯编译器发布门及 ADR-018 阶段门禁完全对齐，并将 Linux x86_64（U19）与 Rust 1.85 MSRV（U24）从 `UNKNOWN` 转为实证绿态。
- **TDD / 变更前验证**：静态校验或 dry-run 确认当前 `ci.yml` 引用了不存在的 `--test harness` 目标；修改后核对 `ci.yml` 中每一个 `--test <target>` 均对应真实的 Cargo integration test target。
- **验收标准**：
  1. `.github/workflows/ci.yml` 不再引用 `--test harness`；
  2. 显式运行 `compiler_oracle`、`pure_compiler_cli_contract`、`rustc_diagnostics_parity`、`frontend_spi_contract`、`crate_file_layout`、`frontend_crate_layout`、`phase2_exit_matrix` 及 ABI / Query / Miri 门禁；
  3. 矩阵覆盖 `ubuntu-latest` + `macos-latest` 与 `1.85.0` MSRV，CI 运行全绿。
- **验证命令**：`cargo test --locked --workspace --test compiler_oracle --test pure_compiler_cli_contract --test rustc_diagnostics_parity --test frontend_spi_contract && bash scripts/self-check.sh`

#### `T15`（`OPT-02`）：瘦身 `docs/project/INSTANCE.md` 为活体状态首页并清理仓库上下文噪音
- **目标**：解决 `docs/project/INSTANCE.md` 膨胀超 100KB（44 节且章节号重复）污染 Agent 上下文窗口的问题，同时归档废弃规格与过程性临时文件。
- **TDD / 变更前验证**：记录改造前 `wc -l docs/project/INSTANCE.md`（>960 行）与仓内 `*.suggested.md`、`docs/temp.md`、`docs/acceptance/evidence/.mimosa/`、`DEPRECATED` 规格清单。
- **验收标准**：
  1. `docs/project/INSTANCE.md` ≤200 行，仅保留当前版本与各阶段状态、Gate 审批表、现行生效规格索引、活跃约束与 `UNKNOWN` 链接，无重复章节号；
  2. 完整历史验收流水无损归档至 `docs/archive/instance-ledger-2026-12.md`；
  3. `SPEC-HARNESS-001`、`SPEC-LOOP-001`、`SPEC-METRIC-001`、`SPEC-EVID-001` 移至 `docs/specs/deprecated/`（同步更新 `docs/specs/README.md` 链接）；清理 `*.suggested.md`、`docs/temp.md` 与 `docs/acceptance/evidence/.mimosa/`；
  4. `AGENTS.md` 仍满足 ≤100 行且总字符 <3,000，保留 R1–R8 与极简“复现→定位→修改→验证”过程约束。
- **验证命令**：`test "$(wc -l < docs/project/INSTANCE.md)" -le 200 && test "$(wc -l < AGENTS.md)" -le 100 && bash scripts/self-check.sh`

#### `T16`（`OPT-03`）：升级 `.claude/settings.json` 内环秒级确定性门禁
- **目标**：补齐 `AGENTS.md` R5 的 `Cargo.toml` 机械保护，增加 `Bash` 高危命令拦截，并建立 `PostToolUse (Edit|Write)` 秒级内环检查，在编辑当下拦截超 300 行与格式偏差。
- **TDD**：先在 `scripts/` 新增 Python 单元测试（覆盖：修改 `Cargo.toml` 被阻断、执行 `git reset --hard` 被阻断、写入 305 行未豁免 `.rs` 文件触发 `PostToolUse` 失败、合法修改通过），确认红态后实现钩子转绿。
- **验收标准**：
  1. `.claude/settings.json` 的 `PreToolUse` 同时覆盖 `Edit|Write`（保护 `.env`、`Cargo.lock`、`Cargo.toml`）与 `Bash`（阻断破坏性 git 与非审批依赖变更）；
  2. `PostToolUse (Edit|Write)` 在 <1 秒内对刚修改的 `crates/*/src/**/*.rs` 检查 300 行棘轮与 `rustfmt --check`，输出含明确修复指向的错误文案；
  3. 全套钩子脚本单测与 `bash scripts/self-check.sh` 通过。
- **验证命令**：`python3 -m unittest discover -s scripts -p 'test_*protect*.py' && python3 -m unittest discover -s scripts -p 'test_*posttool*.py' && bash scripts/self-check.sh`

#### `T17`（`OPT-04`）：构建零配置可复现验证容器底座（含 `cargo-llvm-cov` 与 `wasm-ld`）
- **目标**：消除本地缺少 `cargo-llvm-cov` 与 `wasm-ld` 导致的覆盖率与跨平台 `UNKNOWN`，为人类与后台 Agent 提供一键复现 CI 的沙箱底座。
- **TDD / 验收验证**：先记录本机运行官方覆盖率命令缺失情况；构建镜像后在断网容器（`--network=none`）内完整跑通 `AGENTS.md` 命令区全套验证。
- **验收标准**：
  1. `Dockerfile.verify` 锁定 Rust 1.85.0、`rustfmt`、`clippy`、`llvm-tools-preview`、`cargo-llvm-cov`、`clang`、`lld`、`wasm-ld`；
  2. 容器内运行 `cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80` 与全量测试退出码为 0；
  3. `docs/quickstart.md` 补充单行调用命令。
- **验证命令**：`bash scripts/verify-in-container.sh`

---

### Wave 2：纯编译器 ACI 契约补完与架构边界加固

#### `T18`（`OPT-05`）：补齐 `--error-format=json` 截断/级联提示、`json-compact`、Usage/IO JSON 化与 Schema 强一致
- **目标**：在不引入任何 Agent 编排信封（严守 `diagnostic-json.schema.json` 的 `additionalProperties: false` 与禁用字段表）的前提下，消除 JSON 模式下信息丢失、Token 冗余与异常路径非 JSON 化三大缺陷。
- **TDD**：在 `crates/utiny-cli/tests/compiler_cli.rs` 与 `pure_compiler_cli_contract.rs` 先写失败用例：
  1. `--max-errors 1 --error-format=json` 触发截断时必须输出含 `N-DIAG-TRUNCATED` 的合法 JSON note 行；
  2. `--error-format=json-compact` 省略重复多行 ASCII `rendered`（或空串/按 Schema v1.1 明确声明）且实测多错误输出字节数降低 ≥35%；
  3. 传非法参数或不存在文件并带 `--error-format=json` 时，stderr 输出可解析的 JSON 错误而非纯文本 `USAGE`；
  4. 非字符串 `expected`/`actual` 经 `to_pure_json` 规范化为 canonical string，100% 匹配 `diagnostic-json.schema.json`。
- **验收标准**：上述新增测试由红转绿；`pure_compiler_cli_contract`、`rustc_diagnostics_parity`、`compiler_cli` 全部通过；严禁出现任何禁用编排字段。
- **验证命令**：`cargo test --locked --workspace --test compiler_cli --test pure_compiler_cli_contract --test rustc_diagnostics_parity`

#### `T19`（`OPT-06`）：交付只读能力自省命令 `utiny info`、统一 CLI 参数形态与补齐 `E-ABI-*` 100% `--explain`
- **目标**：消除 Agent 调用 CLI 前的盲猜成本，实现能力矩阵自省与 100% 错误码解释覆盖。
- **TDD**：先写集成测试验证 `utiny info --format json` 返回 12 profile、target triples、backends、emit forms 与 schema 版本；验证 `utiny abi header` 省略 `--out` 时输出到 stdout；验证 `utiny explain <CODE>` 与 `utiny --explain <CODE>` 等价；补写 `TEST-ABI-EXPLAIN` 遍历全部 `E-ABI-*` 码断言均有非空 `summary`/`rule`/`bad`/`good`。
- **验收标准**：所有新增用例红转绿；`utiny info` 为只读零副作用、确定性字节输出；`utiny <subcmd> --help` 输出对应子命令精炼帮助；全部错误码（含 `E-ABI-*` 与 ADR-018 新增诊断码）`--explain` 覆盖率 100%。
- **验证命令**：`cargo test --locked --workspace --test compiler_cli --test abi_header_cli --test abi_dump_cli --test rustc_diagnostics_parity`

#### `T20`（`OPT-07`）：扩展全工作区 Crate 依赖方向白名单并将 `self-check` 纯 Rust 化
- **目标**：把前端 9 crate 的架构边界纪律推广至全工作区所有 crate（含 ADR-018 新增 `utiny-query` 等），并移除 `scripts/self-check.sh` 对 `node` 的隐式外部依赖。
- **TDD**：在 `tests/crate_file_layout.rs` 新增 `TEST-LAYOUT-09`（全工作区依赖方向白名单，禁止反向或跨层依赖）与 `tests/schema_self_check.rs`（纯 Rust 校验 `diagnostic-json.schema.json`、CI 中 `--test` 目标存在性、`docs/project/INSTANCE.md` ≤250 行、仓库无残留 `*.suggested.md`），先确认测试可拦截人为注入的越界边与坏配置，再精简 `scripts/self-check.sh` 调用该纯 Rust 测试。
- **验收标准**：全工作区所有成员 crate 受机器化依赖方向约束；`scripts/self-check.sh` 在无 `node` 环境下 exit 0；`TEST-LAYOUT-07..09` 全绿。
- **验证命令**：`cargo test --locked --workspace --test crate_file_layout --test frontend_crate_layout --test schema_self_check && bash scripts/self-check.sh`

#### `T21`（`OPT-08`）：高频机械拆分核心文件的语义化重命名与拆分器命名约束
- **目标**：修复 300 行自动化拆分遗留的反直觉文件名（如 `tab_width.rs` → `formats.rs`、`default_max_diagnostics.rs` → `types.rs`、`max_include_depth.rs` → `limits.rs` 等），恢复目录树的语义导航局部性，并加固拆分器防止再产出常量命名文件。
- **TDD**：先在 `scripts/refactor/test_split_files.py` 新增用例禁止以纯常量名或无语义单函数前缀命名多职责模块文件（红态），再更新 `split_files.py` 并按 crate 分批次重命名高频核心文件（每次提交保持 `crates/*/src` 全部 ≤300 行且公共 API 零变化）。
- **验收标准**：`utiny-core`、`utiny-cli`、`utiny-driver`、`utiny-lir`、`utiny-backend`、`utiny-frontend-cpreproc` 中无常量名承载核心入口的文件；全量 Rust 测试与 Python 重构套件 100% 通过。
- **验证命令**：`cargo test --locked --workspace --all-targets && python3 -m unittest discover -s scripts/refactor -p 'test_*.py'`

---

### Wave 3：语义代码智能开放与零幻觉机器文档

#### `T22`（`OPT-09`）：基于 `utiny-query` 与 `AnalysisFacts` 开放纯编译器只读语义查询 `utiny query`
- **目标**：把 ADR-018 支柱 6 的 `crates/utiny-query` 红绿查询引擎与已持久化的 `AnalysisFacts`/`DependencyGraph` 转化为外部工具与 Agent 可直接消费的只读语义查询接口，替代低效全仓文本 grep。
- **TDD**：先写 `tests/query_cli.rs` 覆盖：
  1. `utiny query symbols`、`refs --symbol NAME`、`calls --symbol NAME`、`impact --changed-file PATH`；
  2. `--limit N`（默认 50，上限 500）强制截断并返回 `truncated` 计数与缩窄查询提示；
  3. 跨 `--jobs 1/4` 与冷/暖缓存查询输出字节级一致；
  4. 零副作用（绝不修改源码），不含任何 Agent 编排控制字段。
- **验收标准**：`tests/query_cli.rs` 与 `pure_compiler_cli_contract`、`incremental_parity` 全绿；覆盖至少 C11/C++20/Go1.27/Rust2024/Py3 五种语言的符号与影响查询。
- **验证命令**：`cargo test --locked --workspace --test query_cli --test pure_compiler_cli_contract --test incremental_parity`

#### `T23`（`OPT-10`）：生成并由 CI 门禁守护 `llms.txt` 与 `llms-full.txt` 机器可读单源文档
- **目标**：为外部 Agent 提供零噪声、单源真理的离线能力参考，彻底消除 `project.json` v1/v2、12 profile、ABI 与 CLI 参数幻觉。
- **TDD**：先写 `tests/llms_txt_sync.rs` 断言：
  1. `llms.txt` 存在且 ≤3,000 字符，包含核心命令与文档导航；
  2. `llms-full.txt` 包含 `FrontendRegistry::builtin()` 全部 12 个 profile、`USAGE` 中的全部子命令（含 `info`/`query`/`abi`/`check --miri`/`--explore-concurrency`）、`diagnostic-json.schema.json` 核心字段与 C+++C / C+Go / Rust+C 最小清单示例；
  3. 任何未同步的废弃旧参数（如 `--overlay`）若出现在推荐用法中即导致测试失败。
- **验收标准**：`llms.txt`、`llms-full.txt` 与 `tests/llms_txt_sync.rs` 全绿并接入 CI。
- **验证命令**：`cargo test --locked --workspace --test llms_txt_sync && bash scripts/self-check.sh`

---

### Wave 4：外部薄壳 MCP、多 Agent 协作规范与 6 大指标评测闭环

#### `T24`（`OPT-11`）：在核心 Workspace 之外构建零侵入独立薄壳 MCP Server
- **目标**：实现“核心纯 CLI + 外部解耦 MCP”双接口生态，使 Claude Code / Cursor / OpenHands 零摩擦调用 UTinyCompiler，同时 100% 遵守宪法 C3 / C8.5 / R5（核心 `Cargo.toml`/`Cargo.lock` 零改动）。
- **前置审批**：若 `tools/utiny-mcp/` 引入外部 SDK（如 TypeScript/Python/Rust MCP SDK），需按 R5 明确保持其独立于根 Cargo workspace，并在目录 `README.md` 声明边界与锁文件隔离。
- **TDD**：先写针对 stdio MCP 工具的端到端契约测试（覆盖 `utiny_info`、`utiny_check`、`utiny_build`、`utiny_query`、`utiny_graph`、`utiny_explain`、`utiny_abi_dump`、错误码透传与输出上限截断），再实现薄壳适配层。
- **验收标准**：
  1. `git diff HEAD -- Cargo.toml Cargo.lock` 为空（零污染核心 workspace）；
  2. 薄壳 MCP Server 仅通过子进程调用无头 `utiny` CLI（`--error-format=json-compact` / `--format json`），端到端契约测试全绿。
- **验证命令**：`git diff --exit-code -- Cargo.toml Cargo.lock && cargo test --locked --workspace --test pure_compiler_cli_contract`（外加 `tools/utiny-mcp/` 独立测试命令）

#### `T25`（`OPT-12`）：固化多 Agent `git worktree` 隔离协作与 Doer/Reviewer 审查协议
- **目标**：把多 Agent 并行纪律固化为可执行的工程流程，消除 `.deja/live_rules.jsonl` 中的临时手工并发补丁。
- **验收标准**：
  1. `docs/coding/commit-and-pr.md` 与 `docs/coding/self-repair.md` 明确“DAG 写入边界 + `git worktree` 分支隔离 + Doer/Reviewer 独立上下文审查 + Constrain-Inform-Verify-Correct-Escalate + Parallelize Last”闭环；
  2. 清理 `.deja/live_rules.jsonl` 中过时的单文件临时互斥规则；
  3. 同步更新 `validators/validation-matrix.md` 与 `bash scripts/self-check.sh` 通过。
- **验证命令**：`bash scripts/self-check.sh`

#### `T26`（`OPT-13`）：建设质量趋势快照与 6 大 AI 友好度量指标对照评测基准
- **目标**：以实证数据量化检验所有优化是否真正降低人类验证税、防止规则过约束。
- **TDD / 交付内容**：
  1. 建立追加式 `docs/verification/quality-snapshots.jsonl`（脚本自动采集：提交 SHA、测试总数、行覆盖率、300 行豁免数、冷/暖构建耗时、增量缓存命中率）；
  2. 在 `benchmarks/ai-eval/` 构建 20–30 个跨 C/C++/Go/Python/Rust 的真实多文件修复与排障任务集；
  3. 输出首份 `docs/verification/ai-eval-report.md`，覆盖 6 大核心指标（任务解决率、Pass@1、代码翻修率、验证税、底座约束效应 A/B 消融、缺陷逃逸率），无真实采集数据的项严格标 `UNKNOWN`（R6）。
- **验收标准**：快照脚本可复现生成合法 JSONL；基准任务集全部可一键校验基线（初始故障态全部失败、参考补丁态全部通过）；评测报告落盘并绑定日期与工具版本。
- **验证命令**：`bash scripts/self-check.sh`（外加 `benchmarks/ai-eval/` 基线自检脚本）

---

## 6. 漂移检查与提交耦合规则

1. **单源真理**：设计理由只维护在 `docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md`，批次编排只维护在本文，任务勾选与验证证据只维护在 `docs/tasks/tasks.md`（`T14`–`T26`）。
2. **提交耦合**：每完成一项 `T14`–`T26`，必须在**同一个逻辑 commit** 中同步勾选 `docs/tasks/tasks.md` 对应条目并填写实测证据与验证输出，禁止把状态更新留到后续无关提交。
3. **单任务门禁**：任一涉及 Rust 源码的任务收尾前必须执行 `AGENTS.md` 命令区全套验证，并确认四道纯编译器发布门零回归。
