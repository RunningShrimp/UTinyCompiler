# UTinyCompiler 0.1 任务清单

| 字段 | 值 |
|---|---|
| 关联规格 | SPEC-CAP-001, SPEC-DIAG-001, SPEC-IR-001, SPEC-EVID-001, SPEC-SEM-001, SPEC-INC-001, SPEC-HARNESS-001, SPEC-METRIC-001 |
| 关联规划 | ./superpowers/plans/2026-12-01-utinycompiler-p0.md |
| 质量档位 | production |
| 任务负责人 | UNKNOWN |
| 更新日期 | 2026-12-06 |

任务按用户旅程排列。UTinyCompiler 首先是一款可独立使用的 C0、Go0 本地编译器。Agent-friendly 能力提供机器可读反馈、语义关系、增量复用和可追溯证据。勾选表示本地验收通过，发布环境的待办与日志索引见 [P0 验收报告](./acceptance/p0.md)。各任务的 Git 检查点列出计划提交标题，当前目录缺少 Git 元数据。

## Workspace 约定

实现使用仓库根目录 Cargo workspace。核心职责拆分为 `utiny-core`、`utiny-ir`、`utiny-frontends`、`utiny-driver` 和 `utiny-cli`。集成测试放在拥有公共 Driver facade 的 package 中，workspace 级门禁统一从根目录执行。

2026-12-06 起（[ADR-019](./design/adr/ADR-019-frontend-crate-split-and-module-boundaries.md)）：`utiny-frontends` 是组合根，前端实现按职责分在 `utiny-frontend-spi`、`utiny-stdlib`、`utiny-frontend-cpreproc` 与 `utiny-frontend-{c,go,minilang,python,cpp,rust}`。依赖方向与「前端 crate 的 `src/` 下 `.rs` 文件不超过 300 行（登记豁免除外）」由 `tests/frontend_crate_layout.rs`（`TEST-LAYOUT-01…06`）随 workspace 全量门禁检查。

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
  - 对应规格：SPEC-METRIC-001 / AC-METRIC-02, AC-METRIC-03；docs/detailed-design/test-design.md；docs/constitution.md C7, C10
  - 前置依赖：T01-T08。
  - 验收标准：`cargo build --locked --workspace`、`cargo test --locked --workspace --all-targets`、`cargo clippy --locked --workspace --all-targets -- -D warnings` 和 `cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80` 均退出码为 0；发布报告明确记录 2/2、两道发布门、工具版本和任何未执行项。
  - 验证命令：`cargo build --locked --workspace && cargo fmt --all -- --check && cargo test --locked --workspace --all-targets && cargo clippy --locked --workspace --all-targets -- -D warnings && cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`
  - 实现证据：Rust 1.85.0 下本地门禁全部通过。工作区 208 项测试通过，行覆盖率 94.75%。命令、工具版本和待验证事项见 [P0 验收报告](./acceptance/p0.md)。
  - Git 检查点：`chore: record production release gates`

## 旅程阶段 5：维护者只改一种语言的前端

- [x] T10 按职责拆分 `utiny-frontends` 并约束前端文件行数
  - 用户动作：修改一种语言的前端时只重编该语言的 crate；依赖方向越界或前端文件超过 300 行时，全量测试失败并指出文件。
  - 对应规格：ADR-019 / docs/constitution.md C8.8；docs/coding/style-and-naming.md L6；SPEC-SPI-001 / AC-SPI-01, AC-SPI-03, AC-SPI-05（对外路径与 12 个 profile 的注册顺序不变）
  - 前置依赖：T09；0.8 Phase 2（ADR-018）之后的基线 `f7f798b`。
  - TDD：先写 `TEST-LAYOUT-01` 至 `TEST-LAYOUT-06`，运行 `cargo test --locked --workspace --test frontend_crate_layout`，确认 `01/02/03` 因九个 crate 不存在而失败；Phase A 之后再写入 `TEST-LAYOUT-05`，确认它因 49 个文件超过 300 行而失败；然后按 ADR-019 拆 crate、切文件。
  - 验收标准：九个新 crate 是 workspace 成员且没有禁止的依赖边；`crates/utiny-frontends/src` 只剩组合根的三个文件；消费方用到的门面路径可解析；前端十个 crate 的 `src/` 下 `.rs` 文件不超过 300 行，登记豁免的 45 个文件不超过登记时的行数上限；`FrontendRegistry::builtin()` 的 12 个 profile 与顺序不变。
  - 验证命令：`cargo test --locked --workspace --test frontend_crate_layout && cargo test --locked --workspace --all-targets && python3 -m unittest discover -s scripts/refactor -p 'test_*.py'`
  - 实现证据：2026-12-06，`frontend_crate_layout` 6 passed；全量 556 passed, 0 failed；Python 单测 106 项通过。基线提交 `f7f798b` 与最终提交 `b223d23` 各自构建的 CLI，对覆盖 12 个 profile 的 14 个语料项目的 `check`、`build` 输出与 `.utir` 摘要逐项相同。红/绿输出与等价性证据见 [frontend-split-red.log](./acceptance/evidence/frontend-split-red.log)、[frontend-split-files-red.log](./acceptance/evidence/frontend-split-files-red.log)、[frontend-split-files-green.log](./acceptance/evidence/frontend-split-files-green.log)、[frontend-split-equivalence.log](./acceptance/evidence/frontend-split-equivalence.log)；门禁、覆盖率、豁免清单与已知边界见 [INSTANCE.md](./INSTANCE.md) 第三十七节。
  - Git 检查点：`test(frontends): layout contract for the frontend crate split (TEST-LAYOUT-01 to 04, 06)`、`refactor(frontends): extract utiny-frontend-spi`（Phase A 其后三步与 Phase B 八步各一个提交）

- [x] T11 拆分前端 crate 里登记豁免的 45 个超长条目
  - 用户动作：修改前端 crate 里任何一个原本超过 300 行的函数时，它已经拆成若干不超过 300 行的文件，豁免表为空。
  - 对应规格：docs/coding/style-and-naming.md L6；ADR-019 第 3.2 节（豁免：「真正的函数拆分是另一轮工作，需要逐函数 TDD」）；SPEC-SPI-001 / AC-SPI-01、AC-SPI-03、AC-SPI-05（对外路径与 12 个 profile 的注册顺序不变）
  - 前置依赖：T10。2026-12-06 用户裁决「45 个全拆」；实施计划 2026-12-06 经计划批准界面批准（[INSTANCE.md](./INSTANCE.md) 第三十八节第 12 项），排在 T12 的外围切分之后做，从小到大。约束：源码全部经 Write/Edit 写入，不用脚本落盘。
  - TDD：每个条目一个循环、一到几个提交——先按覆盖率数据列出该函数未覆盖的分支、能补的先补用例；从登记表 `tests/frontend_oversize/mod.rs` 删去该条目，运行 `cargo test --locked --workspace --test frontend_crate_layout`，确认 `TEST-LAYOUT-05` 因该文件超过 300 行而失败；然后拆分函数体（辅助函数不超过 200 行，所在文件不超过 300 行）；同一命令转绿。
  - 验收标准：登记表为空；前端十个 crate 的 `src/` 下所有 `.rs` 文件不超过 300 行；全量测试、Compiler Oracle 与拆分前后 `.utir` 摘要的比对结果一致。
  - 验证命令：`cargo test --locked --workspace --test frontend_crate_layout && cargo test --locked --workspace --all-targets`
  - 实现证据：2026-12-06 完成，45 个条目（44 个函数 + 1 个 trait impl，基数共 28,060 行）用 45 个提交（`f92c42f` … `a133dde`）逐个清零；每个条目先删登记使 TEST-LAYOUT-05 报该文件超限，再拆分转绿。结束时 `tests/frontend_oversize/mod.rs` 的 `OVERSIZE_FUNCTIONS` 与 `OVERSIZE_TRAIT_IMPLS` 都是空数组，`DECOMPOSED_FUNCTIONS` 44 项、`DECOMPOSED_TRAIT_IMPLS` 1 项；前端十个 crate 的 `src/` 最大文件 298 行；`frontend_crate_layout` 6 passed；全量 563 passed / 0 failed（75 个结果块）。最后一项 `utiny-frontend-minilang/src/mini_lang_frontend.rs` 364 → 69 行根 + 4 个子模块。证据块见 [layout-all-crates-gates.log](./acceptance/evidence/layout-all-crates-gates.log)，总记录见 [INSTANCE.md](./INSTANCE.md) 第三十九节第 5 项；ADR-020 见 [ADR-020](./design/adr/ADR-020-non-frontend-crate-layout-and-module-splits.md)。
  - Git 检查点：`refactor(frontends): split the Python explain registry into lex rules and the rest`（`f92c42f`）起 45 个提交，最后一个是 `refactor(frontends): split the MiniLang frontend trait implementation by SPI concern`（`a133dde`）。

- [x] T12 其余 crate 的 `src/` 加 300 行检查并拆分超长文件
  - 用户动作：非前端 crate 的 `src/` 下 `.rs` 文件超过 300 行时，全量测试失败并指出文件；测试文件不受限制。
  - 对应规格：docs/coding/style-and-naming.md L6；ADR-019 第 6 节把其他 crate 的超长文件列为本轮不在范围内，本任务接手
  - 前置依赖：T10。2026-12-06 用户裁决「加检查并拆分现有文件」「不纳入，只管 `src/`」；实施计划 2026-12-06 经计划批准界面批准（[INSTANCE.md](./INSTANCE.md) 第三十八节第 12 项）。约束：源码全部经 Write/Edit 写入，不用脚本落盘（切分器只在 `/tmp` 下渲染期望树并与工作区逐字节比对）；其它 crate 用 `foo.rs` + `foo/` 布局；`enum InstructionV2` 与 `utiny-backend/src/driver.rs` 登记豁免并写明理由（2026-12-07 修订：`driver.rs` 豁免已由 ADR-021 与 T13 消除，最终例外表 1 条）。
  - TDD：先写 `TEST-LAYOUT-07/08`（`tests/crate_file_layout.rs`），不带例外表运行 `cargo test --locked --workspace --test crate_file_layout`，确认 `07` 列出 29 个超限文件而失败；加入 29 条登记转绿。然后逐个文件从例外表删去登记（红）、拆分、同一命令转绿，一个文件一个提交；最后分解 12 个超长单元并真分解 `run_function_v2`，例外表只剩两条。
  - 验收标准：`crates/*/src` 下所有 `.rs` 文件不超过 300 行；例外表只剩 `enum InstructionV2` 所在文件一条（历史验收曾为两条；`driver.rs` 已由 T13/ADR-021 消除），写明理由且只能变短；全量测试、Compiler Oracle、增量与并行一致性检查的结果与拆分前一致。
  - 验证命令：`cargo test --locked --workspace --test crate_file_layout && cargo test --locked --workspace --test frontend_crate_layout && cargo test --locked --workspace --all-targets`
  - 实现证据：2026-12-06 / 2026-12-07 完成。基数（`b223d23` 的树，不含测试文件）是 29 个文件超过 300 行、共 40,513 行、906 个顶层项。`tests/crate_file_layout.rs` 的 TEST-LAYOUT-07/08 与登记表 `tests/crate_file_oversize/mod.rs::OVERSIZE_FILES` 先带 29 条登记转绿，再用阶段 1 的 19 个提交（16 个外围切分 + 3 个 `utiny-core` 语义拆分，结束时 14 条）、阶段 3 的 12 个单元（诊断族 2,732→73+25、driver 根 830→26+5、types 987→223+10、parallel 430→17+6、linker 1,372→34+14、bigint 652→33+8、memory 1,056→25+11、dyn_runtime 1,937→27+17、verify 2,353→23+18、lower 1,326→55+19、emit_inst 2,120→151+18、vm 外围 5,031→54+14）与最后 `run_function_v2` 的 8 个提交逐个清零。最终登记表只剩两条：`utiny-backend/src/driver.rs`（859 行；7 处变量路径进程调用在第 118/331/420/593/694/803/828 行，写入扫描器拒绝重写）与 `utiny-ir/src/v2/inst.rs`（703 行；405 行 `enum InstructionV2` 必须整体定义，其余 22 个条目已搬走）。`crates/*/src` 下其余 `.rs` 全部不超过 300 行；全量 **563 passed / 0 failed（75 个结果块）**，`crate_file_layout` 2 passed + `frontend_crate_layout` 6 passed，Python 重构套件 136 项通过，self-check PASS，R1/R5/R6 = 0/0/22；每个单元用去空白排序行多重集比对并逐条解释缺失行，`UNEXPLAINED=0`；八个具名套件（Compiler Oracle、Diagnostics Quality Oracle、Incremental/Parallel Parity、Frontend SPI Contract 等）随全量测试每次通过。覆盖率按 INSTANCE 第三十八节第 7 项口径在最终树复核，结果见第三十九节第 12 项。证据块见 [layout-all-crates-gates.log](./acceptance/evidence/layout-all-crates-gates.log)（64 个单元块），总记录见 [INSTANCE.md](./INSTANCE.md) 第三十九节；ADR-020 见 [ADR-020](./design/adr/ADR-020-non-frontend-crate-layout-and-module-splits.md)。2026-12-07 修订：上文「最终两条」的历史结论已被 T13/ADR-021 取代，最终例外表为 1 条（`inst.rs`）。
  - Git 检查点：阶段 0 的检查与切分器能力（`c9fcefc`、`56fe33a`、`2dcbe64`、`8e434fc` 等）→ 阶段 1 的 19 个提交（`7956f80` … `37b719a`）→ 阶段 3 的 12 个单元（`eb73300`、`c16038c`、`ede5d5b`、`70cca64`、`d152052`、`e21b2e2`、`466b633`、`cfbeb8f`、`19c8877`、`103ee2b`、`8dc0354`、`618cd42`）→ ADR-020 文档提交 `333b5ca` → 最后 `run_function_v2` 的 8 个提交（`c5208b2`、`b2c7859`、`9901a30`、`79b2019`、`5564555`、`15354b6`、`205a1e5`、`1a3e4e2`）→ 收尾文档提交。

- [x] T13 消除 `driver.rs` 的 7 处变量进程调用并删除登记豁免（ADR-021）
  - 用户动作：把 `crates/utiny-backend/src/driver.rs` 中 7 处程序路径为变量的 `Command::new` 改为固定字面量启动器，完成拆分并删除 300 行登记豁免；单独立项、带 TDD、拉分支完成。
  - 对应规格：SPEC-NATIVE-001（本机工具链探测、编译、链接与诊断）；ADR-021。
  - 前置依赖：T12。分支 `refactor/driver-process-launcher`，源码基线 `b9b9546`（`main`）；本地提交，不 push。
  - TDD：先删除 `tests/crate_file_oversize/mod.rs` 的 `driver.rs` 条目（2 → 1），`cargo test --locked -p utiny-compiler --test crate_file_layout` 报 `crates/utiny-backend/src/driver.rs: 859 lines` 与 `test result: FAILED`；再以 `unimplemented!()` 桩写 3 个 `process` 单测并跑出 `0 passed; 3 failed`，实现后 4 个单测通过（含含空格路径的真实 spawn）。
  - 验收标准：新树唯一的进程构造是字面量 `Command::new("/usr/bin/env")`；7 处变量路径只作为 `env` 的 argv；`driver.rs` 与 7 个子模块全部 ≤300 行；登记表 1 条（仅 `inst.rs` 703）；诊断码与参数顺序不变；全量测试、布局、Python 重构套件、self-check 与 R1/R5/R6 通过。
  - 验证命令：`cargo test --locked -p utiny-backend --lib driver_process && cargo test --locked --test native_m1_spi_toolchain && cargo test --locked --workspace --test crate_file_layout && cargo test --locked --workspace --all-targets`
  - 实现证据：2026-12-07 完成，`driver.rs` 859 → 113 行根 + 7 个子模块 1,001 行；`process.rs` 4 个单测；门禁实测 576 passed / 76 块（含并发未跟踪 `tests/phase2_exit_matrix.rs` 的 9 passed / 4 ignored；干净树等价 567 passed / 75 块）；BUILD/FMT/CLIPPY/TEST/LAYOUTS/PYTHON/SELFCHECK/R1 = 0，R5 0 行，R6 22 处；证据块 `utiny-backend-driver`，详见 ADR-021 与 [INSTANCE.md](./INSTANCE.md) 第四十节。
  - Git 检查点：`refactor(utiny-backend): centralize toolchain process launch behind a literal env launcher`（分支 `refactor/driver-process-launcher`，基线 `b9b9546`，未 push）。

## 任务完成定义

- 每项任务的验收标准均有测试输出或明确的未执行原因，不能以文档检查代替运行证据。
- 先写失败测试，再实现最小行为，最后运行相同测试转绿。测试、库和 CLI 共享同一 Driver 语义。
- 编译器普通 CLI 的可用性是前置验收。Harness 任务不能代替 C0、Go0 的独立编译与执行。
- Compiler oracle 和 Harness contract 都通过，且 OMTM 为 2/2，才允许声明首版可发布。
- 依赖新增、协议破坏性变化和规格缺口必须暂停任务并记录人工决策。
