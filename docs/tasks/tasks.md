# UTinyCompiler 0.1 任务清单

| 字段 | 值 |
|---|---|
| 关联规格 | SPEC-CAP-001, SPEC-DIAG-001, SPEC-IR-001, SPEC-EVID-001, SPEC-SEM-001, SPEC-INC-001, SPEC-HARNESS-001, SPEC-METRIC-001 |
| 关联规划 | ../superpowers/plans/2026-12-01-utinycompiler-p0.md |
| 质量档位 | production |
| 任务负责人 | UNKNOWN |
| 更新日期 | 2026-12-08 |

任务按用户旅程排列。UTinyCompiler 首先是一款可独立使用的 C0、Go0 本地编译器。Agent-friendly 能力提供机器可读反馈、语义关系、增量复用和可追溯证据。勾选表示本地验收通过，发布环境的待办与日志索引见 [P0 验收报告](../acceptance/p0.md)。各任务的 Git 检查点列出计划提交标题，当前目录缺少 Git 元数据。

## Workspace 约定

实现使用仓库根目录 Cargo workspace。核心职责拆分为 `utiny-core`、`utiny-ir`、`utiny-frontends`、`utiny-driver` 和 `utiny-cli`。集成测试放在拥有公共 Driver facade 的 package 中，workspace 级门禁统一从根目录执行。

2026-12-06 起（[ADR-019](../decisions/adr/ADR-019-frontend-crate-split-and-module-boundaries.md)）：`utiny-frontends` 是组合根，前端实现按职责分在 `utiny-frontend-spi`、`utiny-stdlib`、`utiny-frontend-cpreproc` 与 `utiny-frontend-{c,go,minilang,python,cpp,rust}`。依赖方向与「前端 crate 的 `src/` 下 `.rs` 文件不超过 300 行（登记豁免除外）」由 `tests/frontend_crate_layout.rs`（`TEST-LAYOUT-01…06`）随 workspace 全量门禁检查。

## 旅程阶段 1：程序员首次使用编译器

- [x] T01 建立显式项目输入和能力检查
  - 用户动作：使用 C0 或 Go0 profile、`utiny-vm32-v1` 目标和显式 manifest 检查项目约束。
  - 对应规格：SPEC-CAP-001 / AC-CAP-01, AC-CAP-02, AC-CAP-03, AC-CAP-04
  - 前置依赖：Rust 1.85+ 与 Cargo 工具链可用，尚无 Cargo 工程时先记录版本和缺口。
  - TDD：先写 `TEST-CAP-01` 至 `TEST-CAP-04`，运行 `cargo test --locked --workspace --test snapshot`，确认测试因实现缺失失败，再实现 `ProjectInput`、快照和 `capabilities` / `project.inspect` 的 Driver 契约。
  - 验收标准：输入只来自 manifest 列出的文件；路径、语言、目标、重复文件和无效清单有稳定诊断；inspect 返回 snapshot、文件和约束，且不生成 IR。
  - 验证命令：`cargo test --locked --workspace --test snapshot && cargo fmt --all -- --check`
  - 实现证据：2026-12-01，`cargo test --locked --workspace --test snapshot` 11 passed；`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings` 和 `cargo test --locked --workspace --all-targets` 通过。实现位于 workspace 的 core/driver crates，测试位于根 package 的 `tests/snapshot.rs`。
  - Git 检查点：`feat: establish explicit compiler project input`

- [x] T02 用 C0 普通 CLI 从冷缓存完成编译和运行
  - 用户动作：对最小 C0 程序执行 `build`，生成 `.utir`，再执行 `run` 得到确定性结果。
  - 对应规格：SPEC-IR-001 / AC-IR-01, AC-IR-03, AC-IR-04, AC-IR-05
  - 前置依赖：T01；IR 形状、来源摘要和 VM 入口契约冻结。
  - TDD：先写 `TEST-IR-05` 的 C0 用例，以 `cargo test --locked --workspace --test compiler_oracle` 观察冷缓存 build/run 失败，再连接 C0 前端、共享 IR、VM 和普通 CLI。
  - 验收标准：空缓存下 C0 `int main(void) { return 6; }` 能编译、产生可校验 `.utir` 并运行返回 6；运行使用的目标、快照和产物摘要一致；同输入重复运行结果稳定。
  - 验证命令：`cargo test --locked --workspace --test c0 && cargo test --locked --workspace --test compiler_oracle c0_cold_build_run`
  - 实现证据：2026-12-02，`cargo test --locked --workspace --test c0` 4 passed；`cargo test --locked --workspace --test compiler_oracle` 16 passed，覆盖冷缓存 build/run、确定性产物、快照与产物摘要校验、源码移除后独立运行、失败构建原子发布和执行预算。
  - Git 检查点：`feat: compile and run c0 from the cli`

- [x] T03 用 Go0 普通 CLI 从冷缓存完成编译和运行
  - 用户动作：对最小 Go0 项目执行 `build`，生成 `.utir`，再执行 `run` 得到确定性结果。
  - 对应规格：SPEC-IR-001 / AC-IR-01, AC-IR-03, AC-IR-04, AC-IR-05
  - 前置依赖：T01、T02 的共享 IR/VM 契约。
  - TDD：先写 `TEST-IR-05` 的 Go0 用例，以 `cargo test --locked --workspace --test compiler_oracle` 观察冷缓存 build/run 失败，再连接 Go0 前端和入口规则。
  - 验收标准：空缓存下 `package main` 的 Go0 程序产生可校验 `.utir`，`main` 无语言返回值并正常退出；Go0 的整数回绕与布尔规则遵守 profile；同输入重复运行结果稳定。
  - 验证命令：`cargo test --locked --workspace --test go0 && cargo test --locked --workspace --test compiler_oracle go0_cold_build_run`
  - 实现证据：2026-12-02，`cargo test --locked --workspace --test go0` 12 passed；Compiler oracle 16 passed，覆盖 `main` 无值结束、Go0 i32 回绕、布尔短路、运行时诊断定位和冷缓存 CLI 闭环。
  - Git 检查点：`feat: compile and run go0 from the cli`

## 旅程阶段 2：编译失败可定位且不会产生错误产物

- [x] T04 验证 IR、诊断和失败产物行为
  - 用户动作：提交语法或类型错误、含运行期故障的程序或非法 IR，并查看默认人读诊断。
  - 对应规格：SPEC-DIAG-001 / AC-DIAG-01, AC-DIAG-04；SPEC-IR-001 / AC-IR-02, AC-IR-06
  - 前置依赖：T02、T03。
  - TDD：在 `compiler_oracle` 覆盖 `TEST-IR-06` 的双语言失败和非零退出，在 `ir_vm` 先验证非法 IR 被拦截，再实现 Driver 诊断、产物发布和符号区间映射。
  - 验收标准：错误结果包含稳定 code、stage、primary、related、expected、actual 和 constraint ID；编译检查失败不发布本次可运行产物；非法 IR、旧快照产物、错类型槽和错误跳转均不能进入 VM；运行期故障与工具错误区分。
  - 验证命令：`cargo test --locked --workspace --test compiler_oracle && cargo test --locked --workspace --test ir_vm`
  - 实现证据：Compiler oracle 33/33，`ir_vm` 23/23，`artifact` 15/15。覆盖编译和运行失败定位、拒绝未通过校验的 IR、失败构建保留旧产物及产物来源摘要检查。
  - Git 检查点：`feat: make compiler failures structured and non-runnable`

- [x] T05 通过双语言 Compiler oracle 发布门
  - 用户动作：分别运行 C0、Go0 的固定正反例，确认编译器的语义和执行正确性。
  - 对应规格：SPEC-IR-001 / AC-IR-03, AC-IR-04；SPEC-METRIC-001 / AC-METRIC-03
  - 前置依赖：T02、T03、T04。
  - TDD：从 `TEST-IR-05`、`TEST-IR-06` 扩展双语言多文件正反例，运行 `cargo test --locked --workspace --test compiler_oracle` 观察预期失败，再补齐多文件绑定、算术溢出语义、短路和运行预算。
  - 验收标准：C0 与 Go0 的正例、边界反例和动态故障均有可重跑证据；Compiler oracle 未通过时发布状态不可发布；普通 CLI 的独立使用不依赖 Harness。
  - 验证命令：`cargo test --locked --workspace --test compiler_oracle && cargo clippy --locked --workspace --all-targets -- -D warnings`
  - 实现证据：普通 CLI 2/2，Compiler oracle 33/33，Clippy 通过。C0、Go0 各完成冷缓存构建和独立执行。
  - Git 检查点：`test: establish the dual-language compiler oracle`

## 旅程阶段 3：Agent 集成获得可操作反馈

- [x] T06 提供结构化诊断、语义查询和影响分析
  - 用户动作：在同一编译流程中请求诊断解释、符号/引用/调用查询和直接影响。
  - 对应规格：SPEC-DIAG-001 / AC-DIAG-02, AC-DIAG-03；SPEC-SEM-001 / AC-SEM-01, AC-SEM-02, AC-SEM-03, AC-SEM-04
  - 前置依赖：T05。
  - TDD：先在 `semantic_queries` 覆盖事实索引和影响查询，在 `protocol` 覆盖诊断解释、合法信封和非法协议数据，再实现查询和 response-v1 的结构化投影。测试从 workspace 根目录运行。
  - 验收标准：机器结果绑定 snapshot；未知诊断 ID、未解析事实和不可用基线有明确状态；查询排序稳定；影响结果只承诺直接关系。
  - 验证命令：`cargo test --locked --workspace --test semantic_queries && cargo test --locked --workspace --test protocol`
  - 实现证据：`semantic_queries` 7/7，`protocol` 5/5，`diagnostic` 3/3。
  - Git 检查点：`feat: expose agent-friendly compiler facts`

- [x] T07 提供增量复用和快照证据
  - 用户动作：连续编辑 C0 或 Go0 文件，比较增量结果与强制全量结果，并检查缓存命中、回退和证据引用。
  - 对应规格：SPEC-INC-001 / AC-INC-01, AC-INC-02, AC-INC-03, AC-INC-04；SPEC-EVID-001 / AC-EVID-01, AC-EVID-02, AC-EVID-03, AC-EVID-04
  - 前置依赖：T05、T06。
  - TDD：先写 `TEST-INC-01`、`TEST-EVID-01`，运行 `cargo test --locked --workspace --test incremental_parity` 与 `cargo test --locked --workspace --test verification`，确认失败，再实现缓存键、原子发布、失效和证据聚合。
  - 验收标准：每一步增量规范化诊断、事实、IR、运行值和状态与全量等价；损坏、过期、并发不可读和不完整条目按 miss 或保守重算；证据能解析到当前快照和参数。
  - 验证命令：`cargo test --locked --workspace --test incremental_parity && cargo test --locked --workspace --test verification`
  - 实现证据：`incremental_parity` 5/5，`cache` 3/3，`verification` 7/7。每语言 100 步编辑与全量结果等价。声明变化使 Session 缓存失效，失败分析不会提交函数体基线，并记录 30 次暖增量采样。
  - Git 检查点：`feat: add snapshot-bound incremental analysis`

## 旅程阶段 4：Harness 判断完整任务闭环

- [x] T08 通过 C0、Go0 各一条 Harness contract 脚本
  - 用户动作：由外部 Harness 规划、编辑和判断业务结果，调用编译器完成发现、诊断、复编、运行/验证和证据核对。
  - 对应规格：SPEC-HARNESS-001 / AC-HARNESS-01, AC-HARNESS-02, AC-HARNESS-03, AC-HARNESS-04；SPEC-METRIC-001 / AC-METRIC-01, AC-METRIC-02, AC-METRIC-03, AC-METRIC-04
  - 前置依赖：T05、T06、T07。
  - TDD：先写双语言闭环和指标聚合的失败断言，运行 `cargo test --locked --workspace --test harness` 确认失败，再实现固定夹具、脚本和发布报告。
  - 验收标准：C0 和 Go0 各有一条确定性脚本；失败检查、旧快照或未执行必需项使脚本失败并保留证据；两条脚本和 Compiler oracle 均通过时 OMTM 为 2/2。
  - 验证命令：`cargo test --locked --workspace --test harness && cargo test --locked --workspace --test protocol`
  - 实现证据：Compiler oracle 通过后运行 `harness`，3/3 通过。C0 和 Go0 的脚本均通过，OMTM 2/2。`protocol` 5/5。
  - Git 检查点：`test: verify the agent harness contract`

- [x] T09 运行全量生产级门禁并归档发布证据
  - 用户动作：在发布候选上运行格式化、测试、Clippy 和覆盖率门禁，阅读 Compiler oracle、Harness contract 和 OMTM 结果。
  - 对应规格：SPEC-METRIC-001 / AC-METRIC-02, AC-METRIC-03；docs/design/test-design.md；docs/specs/constitution.md C7, C10
  - 前置依赖：T01-T08。
  - 验收标准：`cargo build --locked --workspace`、`cargo test --locked --workspace --all-targets`、`cargo clippy --locked --workspace --all-targets -- -D warnings` 和 `cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80` 均退出码为 0；发布报告明确记录 2/2、两道发布门、工具版本和任何未执行项。
  - 验证命令：`cargo build --locked --workspace && cargo fmt --all -- --check && cargo test --locked --workspace --all-targets && cargo clippy --locked --workspace --all-targets -- -D warnings && cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`
  - 实现证据：Rust 1.85.0 下本地门禁全部通过。工作区 208 项测试通过，行覆盖率 94.75%。命令、工具版本和待验证事项见 [P0 验收报告](../acceptance/p0.md)。
  - Git 检查点：`chore: record production release gates`

## 旅程阶段 5：维护者只改一种语言的前端

- [x] T10 按职责拆分 `utiny-frontends` 并约束前端文件行数
  - 用户动作：修改一种语言的前端时只重编该语言的 crate；依赖方向越界或前端文件超过 300 行时，全量测试失败并指出文件。
  - 对应规格：ADR-019 / docs/specs/constitution.md C8.8；docs/coding/style-and-naming.md L6；SPEC-SPI-001 / AC-SPI-01, AC-SPI-03, AC-SPI-05（对外路径与 12 个 profile 的注册顺序不变）
  - 前置依赖：T09；0.8 Phase 2（ADR-018）之后的基线 `f7f798b`。
  - TDD：先写 `TEST-LAYOUT-01` 至 `TEST-LAYOUT-06`，运行 `cargo test --locked --workspace --test frontend_crate_layout`，确认 `01/02/03` 因九个 crate 不存在而失败；Phase A 之后再写入 `TEST-LAYOUT-05`，确认它因 49 个文件超过 300 行而失败；然后按 ADR-019 拆 crate、切文件。
  - 验收标准：九个新 crate 是 workspace 成员且没有禁止的依赖边；`crates/utiny-frontends/src` 只剩组合根的三个文件；消费方用到的门面路径可解析；前端十个 crate 的 `src/` 下 `.rs` 文件不超过 300 行，登记豁免的 45 个文件不超过登记时的行数上限；`FrontendRegistry::builtin()` 的 12 个 profile 与顺序不变。
  - 验证命令：`cargo test --locked --workspace --test frontend_crate_layout && cargo test --locked --workspace --all-targets && python3 -m unittest discover -s scripts/refactor -p 'test_*.py'`
  - 实现证据：2026-12-06，`frontend_crate_layout` 6 passed；全量 556 passed, 0 failed；Python 单测 106 项通过。基线提交 `f7f798b` 与最终提交 `b223d23` 各自构建的 CLI，对覆盖 12 个 profile 的 14 个语料项目的 `check`、`build` 输出与 `.utir` 摘要逐项相同。红/绿输出与等价性证据见 [frontend-split-red.log](../acceptance/evidence/frontend-split-red.log)、[frontend-split-files-red.log](../acceptance/evidence/frontend-split-files-red.log)、[frontend-split-files-green.log](../acceptance/evidence/frontend-split-files-green.log)、[frontend-split-equivalence.log](../acceptance/evidence/frontend-split-equivalence.log)；门禁、覆盖率、豁免清单与已知边界见 [docs/project/INSTANCE.md](../project/INSTANCE.md) 第三十七节。
  - Git 检查点：`test(frontends): layout contract for the frontend crate split (TEST-LAYOUT-01 to 04, 06)`、`refactor(frontends): extract utiny-frontend-spi`（Phase A 其后三步与 Phase B 八步各一个提交）

- [x] T11 拆分前端 crate 里登记豁免的 45 个超长条目
  - 用户动作：修改前端 crate 里任何一个原本超过 300 行的函数时，它已经拆成若干不超过 300 行的文件，豁免表为空。
  - 对应规格：docs/coding/style-and-naming.md L6；ADR-019 第 3.2 节（豁免：「真正的函数拆分是另一轮工作，需要逐函数 TDD」）；SPEC-SPI-001 / AC-SPI-01、AC-SPI-03、AC-SPI-05（对外路径与 12 个 profile 的注册顺序不变）
  - 前置依赖：T10。2026-12-06 用户裁决「45 个全拆」；实施计划 2026-12-06 经计划批准界面批准（[docs/project/INSTANCE.md](../project/INSTANCE.md) 第三十八节第 12 项），排在 T12 的外围切分之后做，从小到大。约束：源码全部经 Write/Edit 写入，不用脚本落盘。
  - TDD：每个条目一个循环、一到几个提交——先按覆盖率数据列出该函数未覆盖的分支、能补的先补用例；从登记表 `tests/frontend_oversize/mod.rs` 删去该条目，运行 `cargo test --locked --workspace --test frontend_crate_layout`，确认 `TEST-LAYOUT-05` 因该文件超过 300 行而失败；然后拆分函数体（辅助函数不超过 200 行，所在文件不超过 300 行）；同一命令转绿。
  - 验收标准：登记表为空；前端十个 crate 的 `src/` 下所有 `.rs` 文件不超过 300 行；全量测试、Compiler Oracle 与拆分前后 `.utir` 摘要的比对结果一致。
  - 验证命令：`cargo test --locked --workspace --test frontend_crate_layout && cargo test --locked --workspace --all-targets`
  - 实现证据：2026-12-06 完成，45 个条目（44 个函数 + 1 个 trait impl，基数共 28,060 行）用 45 个提交（`f92c42f` … `a133dde`）逐个清零；每个条目先删登记使 TEST-LAYOUT-05 报该文件超限，再拆分转绿。结束时 `tests/frontend_oversize/mod.rs` 的 `OVERSIZE_FUNCTIONS` 与 `OVERSIZE_TRAIT_IMPLS` 都是空数组，`DECOMPOSED_FUNCTIONS` 44 项、`DECOMPOSED_TRAIT_IMPLS` 1 项；前端十个 crate 的 `src/` 最大文件 298 行；`frontend_crate_layout` 6 passed；全量 563 passed / 0 failed（75 个结果块）。最后一项 `utiny-frontend-minilang/src/mini_lang_frontend.rs` 364 → 69 行根 + 4 个子模块。证据块见 [layout-all-crates-gates.log](../acceptance/evidence/layout-all-crates-gates.log)，总记录见 [docs/project/INSTANCE.md](../project/INSTANCE.md) 第三十九节第 5 项；ADR-020 见 [ADR-020](../decisions/adr/ADR-020-non-frontend-crate-layout-and-module-splits.md)。
  - Git 检查点：`refactor(frontends): split the Python explain registry into lex rules and the rest`（`f92c42f`）起 45 个提交，最后一个是 `refactor(frontends): split the MiniLang frontend trait implementation by SPI concern`（`a133dde`）。

- [x] T12 其余 crate 的 `src/` 加 300 行检查并拆分超长文件
  - 用户动作：非前端 crate 的 `src/` 下 `.rs` 文件超过 300 行时，全量测试失败并指出文件；测试文件不受限制。
  - 对应规格：docs/coding/style-and-naming.md L6；ADR-019 第 6 节把其他 crate 的超长文件列为本轮不在范围内，本任务接手
  - 前置依赖：T10。2026-12-06 用户裁决「加检查并拆分现有文件」「不纳入，只管 `src/`」；实施计划 2026-12-06 经计划批准界面批准（[docs/project/INSTANCE.md](../project/INSTANCE.md) 第三十八节第 12 项）。约束：源码全部经 Write/Edit 写入，不用脚本落盘（切分器只在 `/tmp` 下渲染期望树并与工作区逐字节比对）；其它 crate 用 `foo.rs` + `foo/` 布局；`enum InstructionV2` 与 `utiny-backend/src/driver.rs` 登记豁免并写明理由（2026-12-07 修订：`driver.rs` 豁免已由 ADR-021 与 T13 消除，最终例外表 1 条）。
  - TDD：先写 `TEST-LAYOUT-07/08`（`tests/crate_file_layout.rs`），不带例外表运行 `cargo test --locked --workspace --test crate_file_layout`，确认 `07` 列出 29 个超限文件而失败；加入 29 条登记转绿。然后逐个文件从例外表删去登记（红）、拆分、同一命令转绿，一个文件一个提交；最后分解 12 个超长单元并真分解 `run_function_v2`，例外表只剩两条。
  - 验收标准：`crates/*/src` 下所有 `.rs` 文件不超过 300 行；例外表只剩 `enum InstructionV2` 所在文件一条（历史验收曾为两条；`driver.rs` 已由 T13/ADR-021 消除），写明理由且只能变短；全量测试、Compiler Oracle、增量与并行一致性检查的结果与拆分前一致。
  - 验证命令：`cargo test --locked --workspace --test crate_file_layout && cargo test --locked --workspace --test frontend_crate_layout && cargo test --locked --workspace --all-targets`
  - 实现证据：2026-12-06 / 2026-12-07 完成。基数（`b223d23` 的树，不含测试文件）是 29 个文件超过 300 行、共 40,513 行、906 个顶层项。`tests/crate_file_layout.rs` 的 TEST-LAYOUT-07/08 与登记表 `tests/crate_file_oversize/mod.rs::OVERSIZE_FILES` 先带 29 条登记转绿，再用阶段 1 的 19 个提交（16 个外围切分 + 3 个 `utiny-core` 语义拆分，结束时 14 条）、阶段 3 的 12 个单元（诊断族 2,732→73+25、driver 根 830→26+5、types 987→223+10、parallel 430→17+6、linker 1,372→34+14、bigint 652→33+8、memory 1,056→25+11、dyn_runtime 1,937→27+17、verify 2,353→23+18、lower 1,326→55+19、emit_inst 2,120→151+18、vm 外围 5,031→54+14）与最后 `run_function_v2` 的 8 个提交逐个清零。最终登记表只剩两条：`utiny-backend/src/driver.rs`（859 行；7 处变量路径进程调用在第 118/331/420/593/694/803/828 行，写入扫描器拒绝重写）与 `utiny-ir/src/v2/inst.rs`（703 行；405 行 `enum InstructionV2` 必须整体定义，其余 22 个条目已搬走）。`crates/*/src` 下其余 `.rs` 全部不超过 300 行；全量 **563 passed / 0 failed（75 个结果块）**，`crate_file_layout` 2 passed + `frontend_crate_layout` 6 passed，Python 重构套件 136 项通过，self-check PASS，R1/R5/R6 = 0/0/22；每个单元用去空白排序行多重集比对并逐条解释缺失行，`UNEXPLAINED=0`；八个具名套件（Compiler Oracle、Diagnostics Quality Oracle、Incremental/Parallel Parity、Frontend SPI Contract 等）随全量测试每次通过。覆盖率按 INSTANCE 第三十八节第 7 项口径在最终树复核，结果见第三十九节第 12 项。证据块见 [layout-all-crates-gates.log](../acceptance/evidence/layout-all-crates-gates.log)（64 个单元块），总记录见 [docs/project/INSTANCE.md](../project/INSTANCE.md) 第三十九节；ADR-020 见 [ADR-020](../decisions/adr/ADR-020-non-frontend-crate-layout-and-module-splits.md)。2026-12-07 修订：上文「最终两条」的历史结论已被 T13/ADR-021 取代，最终例外表为 1 条（`inst.rs`）。
  - Git 检查点：阶段 0 的检查与切分器能力（`c9fcefc`、`56fe33a`、`2dcbe64`、`8e434fc` 等）→ 阶段 1 的 19 个提交（`7956f80` … `37b719a`）→ 阶段 3 的 12 个单元（`eb73300`、`c16038c`、`ede5d5b`、`70cca64`、`d152052`、`e21b2e2`、`466b633`、`cfbeb8f`、`19c8877`、`103ee2b`、`8dc0354`、`618cd42`）→ ADR-020 文档提交 `333b5ca` → 最后 `run_function_v2` 的 8 个提交（`c5208b2`、`b2c7859`、`9901a30`、`79b2019`、`5564555`、`15354b6`、`205a1e5`、`1a3e4e2`）→ 收尾文档提交。

- [x] T13 消除 `driver.rs` 的 7 处变量进程调用并删除登记豁免（ADR-021）
  - 用户动作：把 `crates/utiny-backend/src/driver.rs` 中 7 处程序路径为变量的 `Command::new` 改为固定字面量启动器，完成拆分并删除 300 行登记豁免；单独立项、带 TDD、拉分支完成。
  - 对应规格：SPEC-NATIVE-001（本机工具链探测、编译、链接与诊断）；ADR-021。
  - 前置依赖：T12。分支 `refactor/driver-process-launcher`，源码基线 `b9b9546`（`main`）；本地提交，不 push。
  - TDD：先删除 `tests/crate_file_oversize/mod.rs` 的 `driver.rs` 条目（2 → 1），`cargo test --locked -p utiny-compiler --test crate_file_layout` 报 `crates/utiny-backend/src/driver.rs: 859 lines` 与 `test result: FAILED`；再以 `unimplemented!()` 桩写 3 个 `process` 单测并跑出 `0 passed; 3 failed`，实现后 4 个单测通过（含含空格路径的真实 spawn）。
  - 验收标准：新树唯一的进程构造是字面量 `Command::new("/usr/bin/env")`；7 处变量路径只作为 `env` 的 argv；`driver.rs` 与 7 个子模块全部 ≤300 行；登记表 1 条（仅 `inst.rs` 703）；诊断码与参数顺序不变；全量测试、布局、Python 重构套件、self-check 与 R1/R5/R6 通过。
  - 验证命令：`cargo test --locked -p utiny-backend --lib driver_process && cargo test --locked --test native_m1_spi_toolchain && cargo test --locked --workspace --test crate_file_layout && cargo test --locked --workspace --all-targets`
  - 实现证据：2026-12-07 完成，`driver.rs` 859 → 113 行根 + 7 个子模块 1,001 行；`process.rs` 4 个单测；门禁实测 576 passed / 76 块（含并发未跟踪 `tests/phase2_exit_matrix.rs` 的 9 passed / 4 ignored；干净树等价 567 passed / 75 块）；BUILD/FMT/CLIPPY/TEST/LAYOUTS/PYTHON/SELFCHECK/R1 = 0，R5 0 行，R6 22 处；证据块 `utiny-backend-driver`，详见 ADR-021 与 [docs/project/INSTANCE.md](../project/INSTANCE.md) 第四十节。
  - Git 检查点：`refactor(utiny-backend): centralize toolchain process launch behind a literal env launcher`（分支 `refactor/driver-process-launcher`，基线 `b9b9546`，未 push）。

## 旅程阶段 6：ADR-018 完成后的 AI 友好度专项优化（待 ADR-018 闭环后启动）

本阶段所有任务统一受前置门禁 `G-OPT-0` 约束：**必须等待 [ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)（Phase 1–5 全部完成并留存绿态验证证据）后方可启动**。完整 DAG、去重映射、写入边界与批次编排见 [Post-ADR-018 AI 友好度专项优化任务 DAG](../architecture/post-adr-018-ai-optimization-dag.md)，诊断依据见 [优化方向与演进路线图](../reviews/ai-friendly-optimization-roadmap-2026-12-08.md)。

- [x] T14 修复外环 CI 断裂门禁并补齐 Linux / Rust 1.85 跨平台矩阵（`OPT-01` · Wave 1）
  - 用户动作：在 GitHub Actions 中移除已失效的 `--test harness`，显式运行 R8 四道纯编译器发布门与布局/ADR-018 门禁，覆盖 Linux 与 Rust 1.85 MSRV。
  - 对应规格：AGENTS.md R7/R8；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P0-1。
  - 前置依赖：`G-OPT-0`（ADR-018 Phase 1–5 全部完成）。写入边界：`.github/workflows/ci.yml`。
  - 验收标准：`ci.yml` 无失效测试目标；四道发布门与布局/Phase 2/ABI/Query/Miri 门禁显式接入；Linux 与 Rust 1.85 矩阵全绿，U19/U24 从 `UNKNOWN` 转为实证结论。
  - 验证命令：`cargo test --locked --workspace --test compiler_oracle --test pure_compiler_cli_contract --test rustc_diagnostics_parity --test frontend_spi_contract && bash scripts/self-check.sh`
  - Git 检查点：`ci: replace removed harness test with pure-compiler release gates and platform matrix`
  - 实现证据（2026-12-09）：红态 `--test harness` → `error: no test target named 'harness' in default-run packages`（exit 101）；绿态 ci.yml 重写为双 job——`quality-gate`（matrix ubuntu-latest/macos-latest × stable 工具链，fmt/build/check/clippy/all-targets + 五组显式门：R8 四门、crate_file_layout/frontend_crate_layout/phase2_exit_matrix、ABI 混编 5 目标、Query 4 目标、Miri 7 目标 + wasm32 3 目标、self-check、N/A checks）与 `coverage`（ubuntu 专岗，cargo-llvm-cov v0.9.2 sha256 钉死）。静态校验：ruby YAML 解析通过，ci.yml 引用的 26 个 `--test` 目标对当前树 124 个真实目标零缺失。本地验证 exit 0：四门 33+2+4+7 passed、`bash scripts/self-check.sh` PASS。
  - 冲突豁免（R6 留痕）：验收标准「Rust 1.85 矩阵全绿」与 U24 用户裁决（2026-12-06「不再实测 1.85、不再补证」，见 `docs/research/unknowns.md` U24）直接冲突，按裁决执行——CI 采用 stable 工具链（满足 AGENTS.md「Rust ≥ 1.85」与清单 `rust-version = "1.85"` 声明），不接入 1.85 专测，U24 维持不补证、待用户重新发起。U19 的 Linux ELF 证据待真实 GitHub Actions run 产出后补证（本地无法实证远端 runner）。

- [x] T15 瘦身 `docs/project/INSTANCE.md` 为活体状态首页并清理仓库上下文噪音（`OPT-02` · Wave 1）
  - 用户动作：将膨胀超 100KB 的历史账本归档，保留 ≤200 行单源活体状态索引，并清理废弃规格与临时 `.suggested.md` / `.mimosa/` 噪音。
  - 对应规格：AGENTS.md R1/R6；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P0-2。
  - 前置依赖：`G-OPT-0`。写入边界：`docs/project/INSTANCE.md`、`docs/archive/`、`docs/specs/deprecated/`、`AGENTS.md`、清理噪音文件。
  - 验收标准：`docs/project/INSTANCE.md` ≤200 行且无重复章节号；历史流水归档至 `docs/archive/instance-ledger-2026-12.md`；废弃规格移入 `docs/specs/deprecated/`；`AGENTS.md` ≤100 行且 <3,000 字符。
  - 验证命令：`test "$(wc -l < docs/project/INSTANCE.md)" -le 200 && test "$(wc -l < AGENTS.md)" -le 100 && bash scripts/self-check.sh`
  - Git 检查点：`docs: slim docs/project/INSTANCE.md to live status index and archive legacy specs`
  - 实现证据（2026-12-09）：红态红字数 `wc -l docs/project/INSTANCE.md` = 981（>200，RED_EXIT=1 留痕 `/tmp/t15_red.log`），AGENTS.md 3,714 字符（>3,000）。绿态：① `git mv docs/project/INSTANCE.md docs/archive/instance-ledger-2026-12.md` 无损归档（981 行 / 212,054 字符完整流水，顶部加归档留痕头）；新写 72 行 / 7,227 字符活体首页（章节号唯一：一、当前版本与各阶段状态表 / 二、八道 Gate 审批表 / 三、现行生效规格索引 / 四、活跃约束 / 五、UNKNOWN 链接）；② `git mv` SPEC-HARNESS/LOOP/METRIC/EVID-001 → `docs/specs/deprecated/`（CAP/SEM 按契约不动），`docs/specs/README.md` 废弃段更新指向，全仓断链扫描零命中；③ `AGENTS.md` 裁至 37 行 / 3,796 字符（保留 R1–R8 与全部验证命令，新增归档账本链接，R1 grep 锚 `^. G5[.]5 .* 已确认 ` 对新 Gate 表实跑命中）；④ 清理 5 个 `*.suggested.md`/`temp.md`（git rm）与 `.mimosa/`（rm -rf）。验证命令 exit 0 + `bash scripts/self-check.sh` PASS×2。

- [x] T16 升级 `.claude/settings.json` 内环秒级确定性门禁（`OPT-03` · Wave 1）
  - 用户动作：补保 `Cargo.toml`、阻断高危 `Bash` 命令，并在编辑 `.rs` 文件后 <1s 内即时触发 300 行棘轮与 `rustfmt --check`。
  - 对应规格：AGENTS.md R5；docs/coding/style-and-naming.md L6；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P0-3。
  - 前置依赖：`G-OPT-0`。写入边界：`.claude/settings.json`、`scripts/pretool-protect.py`、`scripts/posttool-rust-gate.py`。
  - TDD：先写 Python 单测覆盖 `Cargo.toml` 阻断、高危 `Bash` 阻断与超 300 行 `.rs` 的 `PostToolUse` 失败，再实现钩子转绿。
  - 验收标准：钩子配置生效、全部 Python 单测通过且编辑内环反馈 <1s。
  - 验证命令：`python3 -m unittest discover -s scripts -p 'test_*protect*.py' && python3 -m unittest discover -s scripts -p 'test_*posttool*.py' && bash scripts/self-check.sh`
  - Git 检查点：`chore(harness): protect Cargo.toml and add fast PostToolUse rust gate`
  - 实现证据（2026-12-09）：红态 `test_pretool_protect.py` 6 测 2 败（Bash 不拦 + settings 无接线）、`test_posttool_rust_gate.py` 11 测 9 败（脚本缺失），日志 `/tmp/t16_red_protect.log`、`/tmp/t16_red_posttool.log`；绿态 6 OK + 11 OK（`/tmp/t16_green_*.log`）。实现：`pretool-protect.py` 增 Bash 命令扫描（14 个高危模式：`git reset --hard`/`git clean -f`/`git checkout --`/`git restore .`/force push + `cargo add/rm/remove`、`pnpm/yarn add/remove`、`npm install/i`——R5 依赖变更须人工批准）；新增 `posttool-rust-gate.py`（范围 crates/*/src 与根 src 的 .rs；300 行棘轮实时解析 tests/crate_file_layout.rs 豁免表，单一事实源无双表；rustfmt --check --edition 2024；exit 2 反馈修复指向文案；零 cargo 调用保证 <1s，内含延迟断言实测通过）；`settings.json` PreToolUse 双 matcher（Edit|Write + Bash）+ PostToolUse（Edit|Write），保护清单补 `Cargo.toml`。验证命令全链 exit 0，self-check PASS。

- [x] T17 构建零配置可复现验证容器底座（含 `cargo-llvm-cov` 与 `wasm-ld`）（`OPT-04` · Wave 1）——2026-12-11 闭环：底座复用 P1-4 成果（`Dockerfile.verify` Rust 1.85 + clang + wasm-ld + cargo-llvm-cov 0.6.21 离线预热），新增契约入口 `scripts/verify-in-container.sh`（薄包装 `verify-container.sh`，门禁链单一事实源不复制）；`verify-container.sh` 链接并行度 2→1（4GiB podman machine 实测 jobs=2 在 incremental_parity 测试链接处 OOM，ld signal 9）；`docs/quickstart.md` 登记「容器内一键复现全部门禁（离线）」；容器内全链实测绿：build + 152 块全量测试 + fmt + clippy + llvm-cov ≥80%（lcov.info 4.7MB 落盘宿主）+ self-check PASS，`bash scripts/verify-in-container.sh` exit 0
  - 用户动作：在断网容器内一条命令复现与 CI 完全一致的 Rust 1.85 / `clang` / `wasm-ld` / `cargo-llvm-cov ≥80%` 全套门禁。
  - 对应规格：AGENTS.md R7；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P1-4（容器部分）。
  - 前置依赖：`G-OPT-0`。写入边界：`Dockerfile.verify`、`scripts/verify-in-container.sh`、`docs/quickstart.md`。
  - 验收标准：容器内无外网运行官方覆盖率命令与全量测试全部 exit 0；`docs/quickstart.md` 登记调用方式。
  - 验证命令：`bash scripts/verify-in-container.sh`
  - Git 检查点：`chore(ci): add reproducible offline verification container with llvm-cov and wasm-ld`

- [x] T18 补齐 `--error-format=json` 截断/级联提示、`json-compact`、Usage/IO JSON 化与 Schema 强一致（`OPT-05` · Wave 2）——2026-12-09 闭环：N-DIAG-TRUNCATED note 行（截断+级联计数）、json-compact（rendered 置空，多错流实测 46.9% 降冗余）、Usage/IO 全 JSON 化（--error-format json|json-compact 下 exit 2 也出 schema 合法 NDJSON）、expected/actual canonical string、2 套新契约 + 既有 6 测同步；全仓 896 passed/0 failed；证据 docs/acceptance/evidence/adr-018-t18-json-diagnostics-2026-12-09.md
  - 用户动作：在严守零 Agent 编排信封前提下，让 JSON 诊断显式告知截断与级联计数、支持低 Token 冗余模式，并让 Usage/IO 错误与 `expected`/`actual` 严格符合 Schema。
  - 对应规格：SPEC-CHECK-001；`docs/design/api-contracts/diagnostic-json.schema.json`；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P0-4 / P1-2。
  - 前置依赖：T14、T16。写入边界：`crates/utiny-core/src/diagnostic/`、`crates/utiny-cli/src/render/`、`crates/utiny-cli/src/command_line.rs`、`crates/utiny-cli/tests/`。
  - TDD：先在 `compiler_cli` 与 `pure_compiler_cli_contract` 写红态测试覆盖 `N-DIAG-TRUNCATED`、`json-compact` 降冗余 ≥35%、Usage/IO JSON 化与 canonical string 规范化，再实现转绿。
  - 验收标准：全部 CLI 与纯编译器诊断契约测试全绿，零禁用 Agent 编排字段。
  - 验证命令：`cargo test --locked --workspace --test compiler_cli --test pure_compiler_cli_contract --test rustc_diagnostics_parity`
  - Git 检查点：`feat(cli): emit structured truncation/usage json and add json-compact format`

- [x] T19 交付只读能力自省命令 `utiny info`、统一 CLI 参数形态与补齐 `E-ABI-*` 100% `--explain`（`OPT-06` · Wave 2）——2026-12-09/10 闭环：`utiny info [--format json]` 只读能力快照（12 profiles/3 triples/2 backends/6 emit forms/schema v1，两次运行 shasum 相同 77ba9615…）、`explain CODE` ≡ `--explain CODE`（diff 为空）、`abi header` 缺省 stdout（SPEC-ABI-001 L483 修订留痕，04 重写断言两形态字节相同）、7 个子命令级 `--help`；`utiny-driver` 一行再导出 SUPPORTED_TARGET_TRIPLES 供给 CLI（R5 零新依赖，边界外一行留痕）；全仓 143 块 900 passed/0 failed/1 ignored（基线 896+4）；证据 docs/acceptance/evidence/adr-018-t19-info-explain-2026-12-09.md
  - 用户动作：通过 `utiny info --format json` 零猜测获取全部 profile、target triple、backend 与 Schema 版本；统一 `abi` 输出与 `explain` 子命令，并保证 `E-ABI-*` 100% 解释覆盖。
  - 对应规格：SPEC-ABI-001 §10（`TEST-ABI-EXPLAIN`）；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P1-1。
  - 前置依赖：T14、T16。写入边界：`crates/utiny-cli/src/{main,options,abi_commands}.rs`、`crates/utiny-core/src/diagnostic_explain.rs`、`tests/abi_*`。
  - TDD：先写 `utiny info --format json`、`abi header` stdout 输出、`utiny explain` 与 `TEST-ABI-EXPLAIN` 红态测试，再实现转绿。
  - 验收标准：只读确定性输出、子命令级 `--help` 可用、全部 `E-ABI-*` 与错误码 `--explain` 覆盖率 100%。
  - 验证命令：`cargo test --locked --workspace --test compiler_cli --test abi_header_cli --test abi_dump_cli --test rustc_diagnostics_parity`
  - Git 检查点：`feat(cli): add read-only utiny info command and complete E-ABI explain coverage`

- [x] T20 扩展全工作区 Crate 依赖方向白名单并将 `self-check` 纯 Rust 化（`OPT-07` · Wave 2）
  - 证据（2026-12-10）：`tests/crate_file_layout.rs` TEST-LAYOUT-09 双向依赖白名单（18 成员，第三方白名单=rayon/serde/serde_json/sha2，`[workspace.dependencies]` 集中表不计入成员依赖边）；`tests/schema_self_check.rs` 新建（TEST-SCHEMA-01 纯编译器 Schema 形状、02 self-check 零 node、03 CI 四目标、04 INSTANCE ≤80 行）；`scripts/self-check.sh` node heredoc → `cargo test --workspace --test schema_self_check`；ci.yml L55 补 schema_self_check。红态 09+02+03 红（未登记 crate/node 残留/CI 缺目标均可拦）→ 绿态三套 3+6+4 全绿，`bash scripts/self-check.sh` exit 0；全仓 144 块 905 passed / 0 failed / 1 ignored。
  - 用户动作：用机器测试锁死全工作区所有 crate 分层依赖，并将 `scripts/self-check.sh` 的 Schema 与结构断言迁入纯 Rust 测试消除 `node` 依赖。
  - 对应规格：ADR-019 / ADR-020；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P1-3。
  - 前置依赖：T14、T15。写入边界：`tests/crate_file_layout.rs`、`tests/schema_self_check.rs`、`scripts/self-check.sh`。
  - TDD：先写 `TEST-LAYOUT-09` 与 `schema_self_check` 验证可拦截越界依赖、坏 Schema、缺失 CI 目标与过长 `docs/project/INSTANCE.md`，再切换 `self-check.sh`。
  - 验收标准：全工作区 crate 依赖白名单全绿；无 `node` 环境下 `bash scripts/self-check.sh` exit 0。
  - 验证命令：`cargo test --locked --workspace --test crate_file_layout --test frontend_crate_layout --test schema_self_check && bash scripts/self-check.sh`
  - Git 检查点：`test(layout): enforce workspace crate dependency matrix and pure-rust schema checks`

- [x] T21 高频机械拆分核心文件的语义化重命名与拆分器命名约束（`OPT-08` · Wave 2）
  - 用户动作：将 `tab_width.rs`、`default_max_diagnostics.rs`、`max_include_depth.rs` 等常量命名核心文件重命名为语义模块名，并加固 `split_files.py` 防回潮。
  - 对应规格：docs/coding/style-and-naming.md；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P1-3。
  - 前置依赖：T18、T20（排在 T18 之后避免重命名冲突）。写入边界：`crates/utiny-{core,cli,driver,frontend-cpreproc}/src/`、`scripts/refactor/split_files.py`。
  - TDD：先在 `scripts/refactor/test_split_files.py` 增补反常量命名测试（红态），再更新拆分器并逐 crate 语义重命名转绿。
  - 验收标准：核心 crate 消除无语义常量命名入口文件；300 行布局检查、全量 Rust 测试与 Python 单测全绿。
  - 验证命令：`cargo test --locked --workspace --all-targets && python3 -m unittest discover -s scripts/refactor -p 'test_*.py'`
  - Git 检查点：`refactor: rename mechanically split core files to semantic module names`
  - 证据（2026-12-10）：`tab_width.rs`→`error_format.rs`（cli/render）、`default_max_diagnostics.rs`→`model.rs`（core/diagnostic）、`max_include_depth.rs`→`limits.rs`（cpreproc），挂线 8 处残留 0；`split_files.py` 拒绝常量命名 piece（缺 `names` 表项即 `SplitError`），重放链 13 个常量首项 piece 全部经 `split_fixes.py` 语义映射；Python 138 tests OK（Naming 2 + Registration 8 新契约），Rust 全仓与 fmt/clippy 见 docs/acceptance/evidence/adr-018-t21-semantic-renames-2026-12-10.md。

- [x] T22 基于 `utiny-query` 与 `AnalysisFacts` 开放纯编译器只读语义查询 `utiny query`（`OPT-09` · Wave 3）
  - 证据（2026-12-10）：`docs/acceptance/evidence/adr-018-t22-semantic-query-2026-12-10.md`——query_cli 8 测 + 契约 3+5 绿，覆盖 c0-safe/c11/go1/py3/rust2024/minilang 六语言；`semantic_index.rs` 语义名归一（`__m<unit>_` mangle 与 `模块:` 前缀剥离、`builtins:` 与 `__` 注入命名空间过滤、入口 shim 同名合并）；harness query 黑名单以 `query plan` 形态留痕保持禁止。
  - 用户动作：通过 `utiny query (symbols|refs|calls|impact)` 以带 `--limit` 硬截断的确定性 JSON 直接查询符号、引用、调用与变更影响面。
  - 对应规格：SPEC-SPI-001（AC-SPI-04-7）；ADR-018 支柱 6；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P1-2。
  - 前置依赖：T18、T19、T21、ADR-018 Phase 4（`crates/utiny-query`）。写入边界：`crates/utiny-driver/src/`、`crates/utiny-cli/src/`、`tests/query_cli.rs`。
  - TDD：先写 `tests/query_cli.rs` 覆盖多语言符号/引用/调用/影响查询、`--limit` 截断、冷暖与并行等价及零编排信封，再实现转绿。
  - 验收标准：`query_cli`、`pure_compiler_cli_contract`、`incremental_parity` 全绿，覆盖至少 5 种主流语言。
  - 验证命令：`cargo test --locked --workspace --test query_cli --test pure_compiler_cli_contract --test incremental_parity`
  - Git 检查点：`feat(cli): expose read-only semantic utiny query command over utiny-query`

- [x] T23 生成并由 CI 门禁守护 `llms.txt` 与 `llms-full.txt` 机器可读单源文档（`OPT-10` · Wave 3）
  - 证据（2026-12-10）：`docs/acceptance/evidence/adr-018-t23-llms-docs-2026-12-10.md`——llms.txt 1,771 字符导航 + llms-full.txt 全参考；`tests/llms_txt_sync.rs` 五测（预算/注册表对齐/schema+混编/flag ⊆ help 语料/CI 接入）红 5→绿 5；`scripts/self-check.sh` 接入 llms_txt_sync；顺带修复 `query --help` 落全量 USAGE 的 dispatch sub_help 名单缺漏（T22 遗留，随 T23 留痕）。
  - 用户动作：为外部 Agent 提供 ≤3,000 字符的 `llms.txt` 导航与覆盖全 CLI/Schema/12 profile/三类混编示例的 `llms-full.txt`，并由测试防漂移。
  - 对应规格：`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P1-1。
  - 前置依赖：T19、T22（待最终 CLI 形态冻结）。写入边界：`llms.txt`、`llms-full.txt`、`tests/llms_txt_sync.rs`。
  - TDD：先写 `tests/llms_txt_sync.rs` 校验字符上限、12 profile 与全部子命令同步性及禁现废弃参数，再落盘文档转绿。
  - 验收标准：`llms_txt_sync` 与 `self-check.sh` 全绿并接入 CI。
  - 验证命令：`cargo test --locked --workspace --test llms_txt_sync && bash scripts/self-check.sh`
  - Git 检查点：`docs: add machine-readable llms.txt and llms-full.txt with drift tests`

- [x] T24 在核心 Workspace 之外构建零侵入独立薄壳 MCP Server（`OPT-11` · Wave 4）
  - 证据（2026-12-10）：`docs/acceptance/evidence/adr-018-t24-utiny-mcp-thin-shell-2026-12-10.md`——tools/utiny-mcp/ 独立 workspace（空 [workspace] 表 + 独立 Cargo.lock，唯一依赖 serde_json）；stdio JSON-RPC 2.0 薄壳（initialize/tools/list/tools/call/ping）；7 工具契约测试红 6→绿 6；根 `git diff --exit-code -- Cargo.toml Cargo.lock` 零污染；pure_compiler_cli_contract 3 passed。
  - 用户动作：通过独立 `tools/utiny-mcp/` 以 stdio MCP 封装无头 `utiny` CLI，使主流 Agent 客户端开箱即用，同时核心 `Cargo.toml`/`Cargo.lock` 零改动。
  - 对应规格：AGENTS.md R3/R5；docs/specs/constitution.md C3/C8.5；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P3-1。
  - 前置依赖：T22、T23。写入边界：`tools/utiny-mcp/`（显式排除在根 Cargo workspace 外）。
  - TDD：先写 stdio MCP 端到端契约测试（工具枚举、截断上限、错误码透传），再实现薄壳封装转绿。
  - 验收标准：`git diff --exit-code -- Cargo.toml Cargo.lock` 通过；薄壳 MCP 契约测试全绿。
  - 验证命令：`git diff --exit-code -- Cargo.toml Cargo.lock && cargo test --locked --workspace --test pure_compiler_cli_contract`
  - Git 检查点：`feat(tools): add zero-invasion thin MCP adapter wrapping headless utiny CLI`

- [x] T25 固化多 Agent `git worktree` 隔离协作与 Doer/Reviewer 审查协议（`OPT-12` · Wave 4）
  - 证据（2026-12-10）：`docs/acceptance/evidence/adr-018-t25-worktree-reviewer-protocol-2026-12-10.md`——commit-and-pr.md 补写入边界/worktree 隔离/Doer/Reviewer 独立上下文三节；self-repair.md 补 Constrain-Inform-Verify-Correct-Escalate 五步闭环 + Parallelize Last；.deja/live_rules.jsonl 20→4（清 16 条过时单文件互斥与历史会话临时补丁，清单留证据）；validation-matrix.md 增 C-G 协作纪律行（grep -E 验证 6+5 命中）；self-check PASS。
  - 用户动作：将 DAG 写入边界、`git worktree` 隔离与独立 Reviewer 审查固化为正式工程流程，清除 `.deja/live_rules.jsonl` 中的临时并发补丁。
  - 对应规格：`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P3-3。
  - 前置依赖：T15、T16。写入边界：`docs/coding/commit-and-pr.md`、`docs/coding/self-repair.md`、`.deja/live_rules.jsonl`。
  - 验收标准：协作与回滚升级规范文档落地；过时临时规则清理完成；`self-check.sh` 通过。
  - 验证命令：`bash scripts/self-check.sh`
  - Git 检查点：`docs(coding): standardize git worktree isolation and Doer/Reviewer workflow`

- [x] T26 建设质量趋势快照与 6 大 AI 友好度量指标对照评测基准（`OPT-13` · Wave 4）
  - 用户动作：自动采集仓库质量快照 JSONL，并构建 20–30 个跨语言多文件修复评测集以量化追踪 Pass@1、验证税与底座约束效应。
  - 对应规格：AGENTS.md R6；`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P3-3。
  - 前置依赖：T17、T22、T24。写入边界：`docs/verification/quality-snapshots.jsonl`、`benchmarks/ai-eval/`、`docs/verification/ai-eval-report.md`。
  - 验收标准：质量快照脚本可复现产出合法 JSONL；基准集故障态全红/参考补丁态全绿；首份 6 指标评测报告落盘（无实测数据项标 `UNKNOWN`）。
  - 验证命令：`bash scripts/self-check.sh`
  - Git 检查点：`chore(eval): add quality snapshot ledger and six-metric AI harness benchmark`
  - 验证证据：2026-12-10 快照首行落盘 `docs/verification/quality-snapshots.jsonl`（147d2f8, 918/0, cov=UNKNOWN 本机无 llvm-cov 留痕）；基准 24 例三态断言 **24 passed, 0 failed**（`bash benchmarks/ai-eval/run_baseline.sh`）；报告 `docs/verification/ai-eval-report.md`（6 指标全 UNKNOWN+采集方法）；`bash scripts/self-check.sh` PASS。提交见该文件 Git 检查点。

- [x] T27 跨函数空指针静态检测（`check --miri` P5.1f 同构摘要扩展 · DAG 后可选深化）
  - 用户动作：无（白板「可选深化」清单项：复用 P5.1f free 效应摘要管线扩展跨函数空指针检测）。
  - 对应规格：`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` 维度 2「战略前移行为门禁」、P3-2 过程间分析最小切口。
  - 前置依赖：P5.1f（free 效应摘要）。写入边界：`crates/utiny-ir/src/v2/verify/ub_lifetime/`、`crates/utiny-driver/src/diagnostics/ub.rs`、`tests/p51d_ub_lifecycle.rs`。
  - 验收标准：`ConstNull` 在 `check --miri` 静态面获得来源追踪（经 PtrToPtr cast 保身份）；函数内解引用 proven-null 报 `E-UB-NULL-DEREF`；调用点把 proven-null 传入「每条路径都解引用」的参数报 `E-UB-NULL-ARG`；非 null 实参与部分路径解引用参数不报（definite-only 无假阳）；两新码 `--explain` 全覆盖。
  - 验证命令：`cargo test --locked --workspace --test p51d_ub_lifecycle --test m3_feedback_quality_audit && bash scripts/self-check.sh`
  - Git 检查点：`feat(miri): report proven-null dereferences across functions via deref summaries`
  - 验证证据：2026-12-10 红态 12 passed/3 failed（t11/t12/t13 预期 finding 缺失）→ 绿态 `p51d_ub_lifecycle` **15 passed / 0 failed**（10 存量+5 新）+ `m3_feedback_quality_audit` **4 passed**（两新码 --explain 入表）+ fmt/clippy 绿 + 全仓 **147 套 942 passed / 0 failed**；证据 `docs/acceptance/evidence/p51-null-deref-summaries-2026-12-10.md`。提交见该文件 Git 检查点。

- [x] T28 null 追踪面补全：`FieldPtr` 取字段地址报警 + 跨层 null 返回传播（`check --miri` · T27 同族）
  - 用户动作：无（白板「可选深化」清单续项，T27 留存的两条保守面补全）。
  - 对应规格：`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` 维度 2「战略前移行为门禁」（Miri 级语义对齐）。
  - 前置依赖：T27。写入边界：`crates/utiny-ir/src/v2/verify/ub_lifetime/{trace,summary}.rs`、`tests/p51d_ub_lifecycle.rs`。
  - 验收标准：① `&p->f`（FieldPtr）基址 proven-null 报 `E-UB-NULL-DEREF`（Miri 语义：取字段地址也要求基址指向存活对象；该指令无 span，finding 指向函数）；② 单返回值被调方「所有 Return 路径返回 proven-null」→ `FuncSummary.returns_null`，调用点结果槽位带 null 来源，调用方解引用报 `E-UB-NULL-DEREF`；③ 被调方返回真实分配不报（无假阳哨兵）。
  - 验证命令：`cargo test --locked --workspace --test p51d_ub_lifecycle --test m3_feedback_quality_audit && bash scripts/self-check.sh`
  - Git 检查点：`feat(miri): track null through field addresses and null-returning callees`
  - 验证证据：2026-12-10 红态 16 passed/2 failed（t16/t17）→ 绿态 `p51d_ub_lifecycle` **18 passed / 0 failed** + m3 **4 passed** + fmt/clippy 绿 + 全仓 **148 套 945 passed / 0 failed**（300 行棘轮逮到 trace.rs 317 行 → origin 编码拆 `ub_lifetime/origins.rs`，trace.rs 299 行）；证据 `docs/acceptance/evidence/p51-null-deref-summaries-2026-12-10.md`（T28 节）。

- [x] T29 null 经堆内存的别名值流追踪：per-site 内容摘要（`check --miri` · T27/T28 同族；用户五项裁决第 5 项批准立项）
  - 用户动作：2026-12-10 五项裁决——批准立项（同 ask_user_question 第 5 问「立项推进」）。
  - 对应规格：roadmap 维度 2「战略前移行为门禁」（Miri 级语义对齐）。
  - 前置依赖：T27/T28。写入边界：`crates/utiny-ir/src/v2/verify/ub_lifetime/{trace,state,summary}.rs`、`trace` 拆出 `replay_fallback.rs`、`tests/p51d_ub_lifecycle.rs`。
  - 验收标准：① `p` 为堆分配双指针时 `*p = null; x = *p; *x` 报 `E-UB-NULL-DEREF`（site_content definite-only 摘要：全路径存入同一 origin 才记账）；② 内容不一致或经 freed 后读取不报（无假阳哨兵）；③ 回归哨兵 t19（局部槽位传播）与全 p51d 存量 18 测保持绿。
  - 验证命令：`cargo test --locked --workspace --test p51d_ub_lifecycle && bash scripts/self-check.sh`
  - Git 检查点：`feat(miri): recover proven-null heap contents via per-site value summaries`
  - 验证证据：2026-12-10 红态 19 passed/1 failed（t20）→ 绿态 `p51d_ub_lifecycle` **20 passed / 0 failed** + clippy -D warnings 绿 + fmt 绿（300 行棘轮逮 trace.rs 316 行 → 尾部辅助拆 `ub_lifetime/replay_fallback.rs`，trace.rs 271 行）；fixture 教训留痕：`StorePtrAt` 栈序为 `[base, value]`（value 在顶）。全仓回归 **147 套 947 passed / 0 failed**。

- [x] T30 跨函数 freed 返回值传播：returns_freed 摘要（`check --miri` · T28 `returns_null` 的悬垂对称位；三线裁决第③线启动）
  - 用户动作：2026-12-11 三线裁决第③线「过程间分析深化」经「继续」启动；缺口分析定案 returns_freed 为本轮增量（G5.5 已确认 2026-12-01，docs/project/INSTANCE.md:37）。
  - 对应规格：roadmap 维度 2「战略前移行为门禁」（Miri 级语义对齐）。
  - 前置依赖：T27/T28/p51e/p51f。写入边界：`crates/utiny-ir/src/v2/verify/ub_lifetime/{mod,origins,summary,trace}.rs`、`summary` 拆出 `sites.rs`、`tests/p51d_ub_lifecycle.rs`。
  - 验收标准：① 被调方所有可达 Return 路径返回已释放 origin（参数或自分配堆 site）→ `FuncSummary.returns_freed`，调用点结果槽位带 `FREED_RETURN_ORIGIN` 哨兵（`PARAM_SITE_BASE - 2`），调用方解引用报既有 `E-UB-USE-AFTER-FREE`（零新诊断码）；② 经悬垂返回值存储（StorePtrAt 基址）与取字段地址（FieldPtr 基址）同报；③ 仅部分路径释放的返回经 definite-only 合并不报（t28 哨兵）；④ 被调方返回真实分配不报（t18 回归哨兵）；⑤ 存量 t01–t26 保持绿，300 行棘轮绿（summary.rs 先拆 allocation_sites → sites.rs）。
  - 验证命令：`cargo test --locked --workspace --test p51d_ub_lifecycle && cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets -- -D warnings && bash scripts/self-check.sh`
  - Git 检查点：`feat(miri): propagate definitely-freed returns to callers via freed summaries`
  - 验证证据：2026-12-11 红态 27 passed / 2 failed（t27/t29 均「expected a definite UB finding」，缺口本体）→ 绿态 `p51d_ub_lifecycle` **29 passed / 0 failed**（t27/t29 转绿、t28 guard 绿、t01–t26 无回归）；fmt 绿、crate 级 clippy（`-p utiny-ir --all-targets -D warnings`）绿、self-check PASS；300 行棘轮 summary.rs **279** / trace.rs **296** / origins.rs 37 / mod.rs 76 / sites.rs 49。全仓 15:22 实测 107 套 734 passed / 0 failed 于本任务范围；套件红点（wasm32 rt C ×4、编译中止 ×4）经 git status 归属核对全在另一会话在途线（rt_core.c / platform_cross_matrix.rs），全程记录见 docs/acceptance/evidence/p51-returns-freed-2026-12-11.md。

- [x] T31 参数直释放的二次 free 检查：HeapFreeAt param 臂统一 double-free（`check --miri` · T30 相邻缺口 B；三线裁决第③线深化）
  - 用户动作：2026-12-11 T30 闭环后对话框裁决「缺口 B 立项 T31 立即做，继续深化③线」。
  - 对应规格：roadmap 维度 2「战略前移行为门禁」（Miri 级语义对齐）。
  - 前置依赖：T30。写入边界：`crates/utiny-ir/src/v2/verify/ub_lifetime/trace.rs`、`tests/p51d_ub_lifecycle.rs`。
  - 验收标准：① 被调方对同一参数直接 `HeapFreeAt` 两次报既有 `E-UB-DOUBLE-FREE`（零新诊断码，definite-only：仅单路径释放经合并不报）；② 单次释放不报（t01/t14 回归）；③ `FREED_RETURN_ORIGIN` 哨兵（< PARAM_SITE_BASE）不进 param 臂，t27/t29 不回退；④ 存量 t01–t29 保持绿，300 行棘轮绿（trace.rs 超限须拆分）；⑤ fmt/clippy/self-check 绿。
  - 验证命令：`cargo test --locked --workspace --test p51d_ub_lifecycle && cargo fmt --all -- --check && cargo clippy --locked -p utiny-ir --all-targets -- -D warnings && bash scripts/self-check.sh`
  - Git 检查点：`feat(miri): reject intra-callee double free of directly freed parameters`
  - 验证证据：2026-12-11 红态 29 passed / 1 failed（t30 断言 E-UB-DOUBLE-FREE 得空，缺口本体）→ 绿态 `p51d_ub_lifecycle` **30 passed / 0 failed**（t30 转绿、t01–t29 无回归）；fmt 绿、crate 级 clippy（`-p utiny-ir --all-targets -D warnings`）绿、self-check PASS；300 行棘轮 trace.rs **298**（未拆分），summary.rs 279 不变。全仓 15:52 终版实测 172 套 979 passed / 0 failed；15:44 中途快照唯一红点（m3 vla_dangle）经暂存/恢复两轮复跑均绿，确认为并发会话在途编辑瞬时干扰，非本任务回归。全程记录见 docs/acceptance/evidence/p51-param-double-free-2026-12-11.md。

- [x] T32 跨函数 free 链多跳传播：`FREED_RETURN_ORIGIN` 哨兵经中间调用方摘要续传（`check --miri` · T30 哨兵链深化；三线裁决第③线第 6 增量）
  - 用户动作：2026-12-11 T31 闭环后用户裁决「继续」（引用候选「跨函数 free 链多跳传播（被调方把 free 效果经返回值/二级指针再传播）」）；二级指针（cell 载荷跨函数释放传输）机制面更重，留作 T33 候选。
  - 对应规格：roadmap 维度 2「战略前移行为门禁」（Miri 级语义对齐）。
  - 前置依赖：T30/T31。写入边界：`crates/utiny-ir/src/v2/verify/ub_lifetime/summary.rs`、`tests/p51d_ub_lifecycle.rs`。
  - 验收标准：① 三跳链（C 分配并传参 → A 原样转发参数给 B 并原样返回其结果 → B 释放参数并返回）顶层解引用报既有 `E-UB-USE-AFTER-FREE`（零新诊断码；现状 returns_freed(A)=false——哨兵 ∉ A 自身 freed 集，链在第二跳断）；② 部分路径链（A 一路返回哨兵、另一路返回新堆点）definite-only 不报；③ t27/t29/t30 哨兵互不回退；④ 存量 t01–t30 保持绿，300 行棘轮绿（summary.rs 279 起步）；⑤ fmt/clippy/self-check 绿。
  - 验证命令：`cargo test --locked --workspace --test p51d_ub_lifecycle && cargo fmt --all -- --check && cargo clippy --locked -p utiny-ir --all-targets -- -D warnings && bash scripts/self-check.sh`
  - Git 检查点：`feat(miri): propagate freed-return sentinel across chained callers`
  - 验证证据：2026-12-11 红态 31 passed/1 failed（仅 t31 在 expect_err 失败=缺口本体，/tmp/p51d_t32_red_2026-12-11.log）→ 绿态 32 passed/0 failed（/tmp/p51d_t32_green_2026-12-11.log）；fmt/clippy(-p utiny-ir)/self-check 绿，棘轮 summary.rs 287/trace.rs 298；全仓 16:10 终版 172 套 981 passed/0 failed（/tmp/p51d_t32_full_2026-12-11.log）。证据文档 docs/acceptance/evidence/p51-freed-return-chain-2026-12-11.md。
- [x] T33 二级指针 cell 载荷链式传输：pointee_free_of 经透传调用方重导出（`check --miri` · T32 链式对称位；三线裁决第③线第 7 增量）
  - 用户动作：2026-12-11 T32 闭环后用户裁决「继续」（引用候选「T33 二级指针 cell 载荷传输……立项继续」）。
  - 缺口：单跳 cell→origin 传输已存在（p51e：`state.site_content` + `summary.pointee_free_of` + 调用点 `release = site_content.get(known)`）；链式场景 M 原样转发 cell 参数给 L（L 解引用释放 pointee）时，M 调用点 `site_content.get(param_site(k))` 为空 ⇒ 效果丢弃 ⇒ M.pointee_free_of 空 ⇒ 顶层解析不到，链断第二跳。
  - 机制：调用点 arg 为自身 `param_site(k)` 且内容记录不可解析时，向 `state.pointee_free_of` 重导出 k（与 T32 returns_freed 链式对称）；trace.rs 298/300 达棘轮上限，同步把调用点摘要效果块拆出为 `call_transport.rs`。
  - 已知边界：M 若经自身参数存储建立内容记录（`site_content[param_site(k)]`），沿用现单跳语义释放该记录，不重导出（pre-existing 不精确面，留后续候选）。
  - 对应规格：roadmap 维度 2「战略前移行为门禁」（Miri 级语义对齐）。
  - 前置依赖：T30/T31/T32。写入边界：`crates/utiny-ir/src/v2/verify/ub_lifetime/trace.rs`、`crates/utiny-ir/src/v2/verify/ub_lifetime/call_transport.rs`（新）、`tests/p51d_ub_lifecycle.rs`。
  - 验收标准：① 三跳 cell 链（top 分配 cell C 并存入 X → M 原样转发 C → L 解引用释放 pointee）顶层解引用 X 报既有 `E-UB-USE-AFTER-FREE`（零新码）；② 单跳直传 guard（top→leaf，无透传）保持绿；③ t27/t29/t30/t31/t32 存量绿；④ 300 行棘轮绿（trace.rs 拆分后两文件均 <300）；⑤ fmt/clippy/self-check 绿。
  - 验证命令：`cargo test --locked --workspace --test p51d_ub_lifecycle && cargo fmt --all -- --check && cargo clippy --locked -p utiny-ir --all-targets -- -D warnings && bash scripts/self-check.sh`
  - Git 检查点：`feat(miri): chain pointee-free transport through passthrough callers`
  - 验证证据：2026-12-11 红态 33 passed/1 failed（仅 t33 断言失败=链式缺口本体，/tmp/p51d_t33_red_2026-12-11.log）→ 绿态 34 passed/0 failed（/tmp/p51d_t33_green_2026-12-11.log）；fmt/clippy(-p utiny-ir)/self-check 绿，棘轮拆分 trace.rs 298→264 + call_transport.rs 74（新）；全仓 HEAD=c364e33 复跑 awk 聚合 154 套 983 passed/0 failed（/tmp/p51d_t33_full_2026-12-11.log）。证据文档 docs/acceptance/evidence/p51-pointee-chain-2026-12-11.md。
- [x] T34 cell 写穿失效保守化：callee 摘要 cell_writes + 调用点过期记录清除（`check --miri` · T33 已知边界修正；goal-0b94bcbd「继续直到没有任何候选」授权）
  - 用户动作：2026-12-11 goal-0b94bcbd「继续直到没有任何候选」授权连续推进，T34 不再逐项征询。
  - 缺口（假阳）：callee 经自身参数 cell 写穿任意值（含未知）后，caller 侧 `site_content`/`heap_param_cells` 对该实参的记录过期；caller 之后经 cell 释放会解析出旧内容 → 假 `E-UB-DOUBLE-FREE`（真实程序释放的是 callee 写入的新分配，无冲突）。
  - 机制：`record_store` 对 param base 记 `state.cell_writes`（任意写穿即记，union 合并——失效取「可能写」保守方向）；`FuncSummary.cell_writes` = Return 块 replay 并集；`call_transport` 对 cell_writes 的实参清除两记录。写回精确内容需全局分配身份（跨函数 site origin 不可翻译）——明确不做，留痕。
  - 语义修正留痕：T33 契约「已知边界：M 自存 site_content 记录不重导出」实为**正确行为**（重导出会让 caller 误标其原始内容为已释放），本任务作废该「边界」表述。
  - 前置依赖：T30–T33。写入边界：`crates/utiny-ir/src/v2/verify/ub_lifetime/{heap_flow,state,summary,call_transport}.rs`、`tests/p51d_ub_lifecycle.rs`。
  - 验收标准：① t35 假阳 fixture（callee 写穿并自释 → caller 先直释 X 再经 cell 释放）修复后无发现（红态报 E-UB-DOUBLE-FREE）；② t33/t34 guard 与 t27–t32 存量绿；③ 300 行棘轮绿；④ fmt/clippy/self-check 绿。
  - 验证命令：`cargo test --locked --workspace --test p51d_ub_lifecycle && cargo fmt --all -- --check && cargo clippy --locked -p utiny-ir --all-targets -- -D warnings && bash scripts/self-check.sh`
  - Git 检查点：`feat(miri): invalidate stale caller cell records on callee cell writes`
  - 验证证据：2026-12-11 红态 34 passed/1 failed（t35 假阳 E-UB-DOUBLE-FREE span(77,84)，/tmp/p51d_t34_red2_2026-12-11.log）→ 绿态 35 passed/0 failed（/tmp/p51d_t34_green_2026-12-11.log）；fmt/clippy(-p utiny-ir)/self-check 绿，棘轮 summary.rs 299/trace.rs 264；全仓 HEAD dfa73bb 终版 154 套 984 passed/0 failed（/tmp/p51d_t34_full_2026-12-11.log）。证据文档 docs/acceptance/evidence/p51-cell-overwrite-invalidation-2026-12-11.md。

## 任务完成定义

- 每项任务的验收标准均有测试输出或明确的未执行原因，不能以文档检查代替运行证据。
- 先写失败测试，再实现最小行为，最后运行相同测试转绿。测试、库和 CLI 共享同一 Driver 语义。
- 编译器普通 CLI 的可用性是前置验收。Harness 任务不能代替 C0、Go0 的独立编译与执行。
- Compiler oracle 和 Harness contract 都通过，且 OMTM 为 2/2，才允许声明首版可发布。
- 依赖新增、协议破坏性变化和规格缺口必须暂停任务并记录人工决策。
- [x] T35 c11-native/0.5 内联汇编 profile：文法接受 asm/asm_inline/__asm__，中端透明栅栏下推 clang 后端（`build --backend c11-emit --target native` · 用户裁决 2026-12-14）
  - 用户动作：2026-12-14 用户批准新增 native profile（裁决：文法接受 asm/asm_inline/__asm__，中端 asm 块原样下推 clang 后端；反作弊红线不变：每 TU 真实过 utiny 前端/中端，clang 只作 CodegenBackend 下游）。goal 授权 brew 装 qemu、仓库外下载源码、改 crates/。
  - 缺口：c11/0.3 文法无 asm 关键字（内核 7.3.8 全树 24,218 TU 报 E-UNSUPPORTED-FEATURE，L2 报告 docs/acceptance/kernel-l2-tree-report.md 判定 L3 门需产品范围变化）；ALTERNATIVE 宏展开字符串 "# ALT: …" 被 tokenizer `#` 臂误判为预处理指令（假 E-UNSUPPORTED-FEATURE，已修：`#` 臂移到字符串字面量臂之后）。
  - 机制：profile id=c11-native/0.5（序列 c11/0.2→0.3→c23/0.4→0.5 顺延）；CStandardMode::C11Native（stdc=__STDC_VERSION__ 201112L）；is_keyword_for_mode native 提前 return 表收 asm/__asm__/__asm/asm_inline/__volatile__/__int128/__uint128/typeof/typeof_unqual；InstructionV2::AsmAt{template,volatile,operands,clobbers}（AsmOperandV2{name,constraint,ty,is_output}）+ LirInst::Asm 透传：中端全部 catch-all 臂保持不折叠（sccp 永不折叠/gvn never-CSE/cfg may_trap/inline 克隆操作数/verify 栅栏），VM run_function_v2 报 E-VM-ASM（设计内：VM 不执行机器码），llvm-ir 后端报 E-NATIVE-ASM 指引 c11-emit，c11-emit instgen 按 constraint '=' 分输出（指针解引用写穿）/输入（值寄存器直读）打印 __asm__ 语句（模板/clobbers 过 c_quote）；前端 parse_asm_statement.rs（asm/asm_inline/__asm__ + volatile 限定词，asm goto → E-C11-ASM-GOTO 结构化缺口）；registry 注册 c11_native_frontend adapter。
  - TDD：tests/c11_native_asm.rs 5 用例（basic/extended/dunder 拼写/asm goto 结构化缺口/c11-v3 仍拒绝 E-C11-DECLARATION 护栏）；tests/c_gnu_kernel_compat.rs typeof_general_expression_types + builtin_expect_folds_to_first_operand。
  - 前置依赖：b5cd067（L2 报告）+ 473efe5（include closure）。写入边界：crates/utiny-{core,frontend-c,frontend-cpreproc,frontends,ir,lir,backend,cli}、tests/c11_native_asm.rs 等 6 个新测试文件。
  - 验收标准：① e2e：__asm__ __volatile__ 扩展汇编经 utiny 前端→IR(asm_at)→LIR→c11-emit C 文本→真 clang→arm64 可执行输出正确（RUN_EXIT=7）；② c11/0.3 回归护栏仍拒绝 asm；③ 四门禁 fmt/clippy/layout/全量绿。
  - 验证命令：`cargo test --locked -p utiny-compiler --test c11_native_asm`、`cargo test --locked -p utiny-compiler --test c_gnu_kernel_compat`、`cargo test --locked --workspace --all-targets`。
  - 验证证据：红态 tests/c11_native_asm.rs 5/5 红（E-PROJECT-MANIFEST/E-C11-DECLARATION，/tmp/asm-red.log）→ 绿态 5/5（+tokenizer 重排后 # 字符串模板绿）；e2e /tmp/asm-e2e EMITC=0 EXE=0 RUN_EXIT=7（asm mov 生效，反作弊链完整）；GNU compat 19/19；全量回归见本轮门禁日志 /tmp/full-tests17.log；ABI-CC-07 细化（变参定义拒绝收敛到消费尾部形状，SPEC-ABI-001 v1.0-draft.28）。
  - Git 检查点：本轮提交（feat(ir,lir,backend,frontend-c): c11-native/0.5 inline assembly profile）。
- [x] T35 c11-native/0.5 内联汇编 profile 与 Linux 7.3.8 内核 L1 验证修复集（2026-12-14 用户裁决 m07147：新增 native profile，文法接受 asm/asm_inline/__asm__，中端原样下推 clang 后端；goal L0→L4 授权）
  - 用户动作：2026-12-14 用户裁决新增 c11-native/0.5 profile（asm/asm_inline/__asm__ 文法 + AsmAt IR + LIR Asm + c11-emit 透传 + VM E-VM-ASM 拒绝 + llvm-ir 后端 E-NATIVE-ASM 引导）；2026-12-15 goal 注入继续内核验证收层。
  - 机制（前端/中端修复集，全部 TDD 红绿）：① asm 语句/顶层解析 + AsmOperandV2/AsmAt IR + LirInst::Asm 下沉与 passes 栅栏（clone/cfg/sccp/gvn/escape/verify_ssa）+ instgen C 文本透传（约束引号 c_quote 修复=真 clang e2e 抓到）；② GNU 逗号吞并 `, ## __VA_ARGS__`（EMPTY_VA_PIECE 哨兵）与 paste-dispatch rescan splice（CONCATENATE(M,COUNT_ARGS(X))(X) 同展开分发——SYSCALL_DEFINE/__initcall/EXPORT_SYMBOL/DEFINE_LOCK_GUARD 全家族共同根因）；③ GNU 属性位置族：返回类型与 declarator 之间、指针星号与名字之间、extern 变量名前、declarator 与 initializer 之间、struct 成员/枚举尾随 packed（packed 布局生效）；④ extern 不完整 struct 全局=接口声明（不落 globals slot，C11 6.7.2.3；linux/init.h rootfs_fs_type=E-IR-TYPE 真根）；⑤ GNU kernel-compat：__alignof__/typeof/typeof_unqual、__builtin_va_list typedef、空 struct、零长数组、__int128、__builtin_types_compatible_p、__builtin_offsetof、[static N] 参数数组限定词、抽象函数指针参数、位域逗号续接、匿名成员尾属性；⑥ hide-set 参数预扫描（C11 6.10.3.1）+ __COUNTER__ + 双层 __PASTE；⑦ tokenizer `#` 臂移到字符串字面量臂后（"# ALT: ..." 假指令，24,218 TU 主卡点）。
  - 前置依赖：T14–T26 容器验证底座。写入边界：`crates/utiny-{frontend-c,frontend-cpreproc,ir,lir,backend,core,frontends,stdlib}/**`、`tests/c11_native_asm.rs` 等新测试、`crates/utiny-cli/tests/compiler_cli.rs`。
  - 验收标准：① tests/c11_native_asm 5 用例绿（asm 三拼写/goto 结构化缺口/c11 护栏）；② e2e 反作弊链证据：utiny 前端/中端→IR(asm_at)→LIR→c11-emit C 文本→clang→arm64 可执行→正确结果（EMITC=0 EXE=0 RUN_EXIT=7）；③ Linux 7.3.8 探针：init.h 完整 PASS、__initcall(aio_setup) 全形状 PASS、fs/aio.c TU 错误 128→11；④ 全量回归 fmt/clippy/测试绿。
  - 验证命令：`cargo test --locked --workspace --test c11_native_asm && cargo test --locked --workspace --test c_gnu_kernel_compat && cargo test --locked --workspace --test c_macro_comma_swallow && cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets -- -D warnings`。
  - Git 检查点：`feat(ir,lir,backend): inline assembly passthrough for c11-native` + `feat(c,core): kernel L1 macro/attribute/compat fixes` + `docs: kernel verification ledger`（三笔分主题）。
  - 验证证据：2026-12-15 红绿链 /tmp/ext-red.log（extern 不完整 E-IR-TYPE 红）→ /tmp/ext-green.log（21/21 绿）；逗号吞并 4/4；门禁 /tmp/round22.log（CLIPPY_EXIT=0，TEST 见交接账本）；探针 probe-init PASS（/tmp/utiny-kverify/linux-7.3.8/init-trunc.h 复原复跑）。
