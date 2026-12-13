# ADR-020：非前端 crate 的 300 行文件规则与模块拆分（`src/` 加检查，29 个超长文件拆到只剩 2 条登记豁免）

- 状态：**已实施（2026-12-06 / 2026-12-07）**。实施记录与门禁真实结果见 [docs/project/INSTANCE.md](../../project/INSTANCE.md) 第三十九节；基数、批准的计划与默认项见第三十八节第 12 项。最后一个单元 `crates/utiny-ir/src/v2/vm/run_function_v2.rs` 的分解已于 2026-12-07 完成（8 个提交 `c5208b2` … `1a3e4e2`），见第 7 节与 INSTANCE 第三十九节第 7 项。**2026-12-07 修订**：第 1 节所述 `driver.rs` 豁免已由 ADR-021 消除；最终登记表 1 条（`inst.rs` 703）。其余结论不变，修订留痕见第 12 节。
- 演进基线：构建于 [ADR-019](./ADR-019-frontend-crate-split-and-module-boundaries.md) 之上，分支 `refactor/split-utiny-frontends`。**不改任何语句、不改任何可观察行为、诊断或产物、不改任何对外路径。**
- 关联规格：无新增验收条款（布局规则不改变任何规格的行为或验收；T12 的验收见 [docs/tasks/tasks.md](../../tasks/tasks.md) T12）。
- 关联宪法：[docs/specs/constitution.md](../../specs/constitution.md)（不改任何条款；继续遵守 `C3` 纯编译器定位与 `R5` 零未批新增第三方依赖）。
- 关联编码约定：[docs/coding/style-and-naming.md](../../coding/style-and-naming.md) L6（单文件超过 300 行时拆分并登记边界理由；函数体超过 50 行那一半不在本 ADR 的强制范围）。
- 关联记录：[ADR-019](./ADR-019-frontend-crate-split-and-module-boundaries.md)（其第 6 节明确不处理其他 crate 的超长文件，本 ADR 接手）；[docs/project/INSTANCE.md](../../project/INSTANCE.md) 第三十八节第 12 项（2026-12-06 批准的计划）；`docs/acceptance/evidence/layout-all-crates-gates.log`（逐单元证据）。

---

## 1. 动机

ADR-019 第 6 节把 300 行文件规则留在十个前端 crate 内，并明确「不处理其他 crate 的超长文件」。到 2026-12-06（tree `b223d23`，不计测试文件），其他 crate 的 `src/` 有 **29 个 `.rs` 文件超过 300 行、合计 40,513 行、906 个顶层项**；最长的 `crates/utiny-backend/src/codegen.rs` 6,208 行，`crates/utiny-ir/src/v2/vm.rs` 5,031 行。L6 在这些 crate 里没有任何自动检查，新代码可以无声地长回去。

基数里能机械搬家的与必须真分解的分开：

| 类别 | 规模 |
|---|---|
| 超过 300 行的 `impl` 块 | 10 个。6 个可把方法按族拆成多个文件里的兄弟 `impl` 解决（`Emitter` 779、`ToolchainDriver` 704、`MemoryStore` 534、`DetBigInt` 595、`EqGen` 395、`ExactFloat` 377）；4 个仍会留下超 300 的成员（`FuncCodegen` 4,348 含 `emit_inst` 2,116；`DynArena` 1,345 含 `eval_container_non_call` 454；`Lowerer` 1,141 含 `lower_inst` 451；`TypeTable` 726 含 `visit_type` 354） |
| 内嵌 C 源码常量 | 2 个（`RT_POLY_C_SOURCE` 2,566、`RT_GO_C_SOURCE` 1,049），改为 `include_str!` 后字节不变 |
| 需要真分解的函数/成员 | 10 个，合计 11,462 行：6 个顶层函数 8,087 行（`run_function_v2` 3,014、`core_explain_registry` 2,223、`verify_block_with_imports` 1,743、`relocate_inst` 472、`link_modules_v2_bag_extern` 320、`compile_modular_v2_parallel` 315）+ 4 个 `impl` 成员 3,375 行（上表后四项） |
| 不能拆的条目 | `enum InstructionV2` 405 行（`crates/utiny-ir/src/v2/inst.rs`） |

2026-12-06 用户对 T12 的两条裁决（记录于 `docs/tasks/tasks.md` T12）：**「加检查并拆分现有文件」**与**「不纳入，只管 `src/`」**。前者把规则从文档约定变成测试门禁并立即清账；后者限定扫描面为各 crate 的 `src/`，`tests/`、`benches/`、`examples/` 与 `build.rs` 不受 300 行限制。

两条登记豁免的来源不同：

- `enum InstructionV2` 按同一轮的用户裁决登记豁免。Rust 的 `enum` 必须整体定义，405 行无法切分；405 已超过 300，搬走文件里其余 22 个条目也不能使文件合规。
- `crates/utiny-backend/src/driver.rs` 的余量按批准的计划登记豁免（`docs/project/INSTANCE.md` 第三十八节第 12 项；两处提问未获回答，计划连同默认项批准）。文件里 8 处 `Command::new` 有 7 处的程序路径是变量（第 118、331、420、593、694、803、828 行的 `&self.cc_path` 或 `cc`；第 216 行是字面量 `/usr/bin/env`），写入扫描按命令注入拒绝重写，计划记录 499 行因此无法在「只经编辑器写入」的约束下搬走。

> **2026-12-07 修订（ADR-021）**：这条豁免已消除。`driver.rs` 现为 113 行根 + 7 个子模块（1,001 行），7 处变量路径作为固定字面量 `/usr/bin/env` 的 argv；登记表 2 → 1。旧结论（「env 改写会改变错误路径，必须另立 TDD、不在本轮做」）的原因与触发条件已由该独立项满足，详见 ADR-021 与本文件第 12 节。

---

## 2. 决策一：TEST-LAYOUT-07，非前端 crate 的 `src/` 不超过 300 行

- **扫描对象**：workspace 根 `Cargo.toml` 的 `members`，跳过 ADR-019 的十个前端 crate（测试里的 `FRONTEND_CRATES` 常量）；对每个成员的 `src/` 递归收集 `.rs`；某个成员在 `src/` 下一个 `.rs` 都没有也计为违规。
- **断言**：文件超过 300 行且未登记 → `path: N lines`；已登记但长度超过登记值 → `path: N lines, registered for N`；已登记但长度已经不超过 300 → `path: N lines, so it fits; drop the entry`。失败时逐条列出。
- **入口**：`tests/crate_file_layout.rs::test_layout_07_other_crates_files_stay_within_300_lines`，随 `cargo test --locked --workspace --all-targets` 运行，不需要单独的 CI 步骤或脚本调用。任何一次全量测试都带上门禁，脚本可以被绕过，测试不能。
- **登记表**：`tests/crate_file_oversize/mod.rs::OVERSIZE_FILES`，每条是（工作区相对路径、登记时的行数、理由）。表登记当前仍超过 300 行、尚未拆分的文件；条目随该文件的拆分提交删除（第 6 节），文件降到 300 以下后必须删除（第 3 节）。
- **测试文件不受限**：`tests/` 下的 `.rs` 不在扫描内（用户裁决「不纳入，只管 `src/`」）；`tests/frontend_oversize/mod.rs`、`tests/crate_file_oversize/mod.rs` 本身也不参与扫描。

---

## 3. 决策二：TEST-LAYOUT-08，登记只能变短

`tests/crate_file_layout.rs::test_layout_08_registrations_cannot_get_looser` 对登记表强制五件事：

1. 表按路径严格升序（重复或逆序即失败）。
2. 路径必须仍然出现在被扫描的 `src/` 文件集合里；登记一个不存在的路径失败。
3. `cap` 必须大于 300；登记一个已经在限制内的行数失败。
4. `cap` 必须**等于当前行数**，不是上界：文件行数一变（变长或变短），测试立刻失败，必须同步改表。
5. 理由 `trim()` 后非空。

把 `cap` 钉死为当前行数，使「文件先长到登记上限再改表」没有静默空间：任何长度变化都要在同一个提交里改表，diff 里看得见；文件降到 300 以下后条目必须删除，否则 TEST-LAYOUT-07 报 `fits; drop the entry`。测试本身不读 git 历史，所以「只能变短」不是一条历史断言，而是「任何变化都必须显式改表 + 评审可见」这条机制的简称。

与 ADR-019 的 `TEST-LAYOUT-05` 相比，本表更严格：前端表存的是登记时的行数上限，文件只要不超过上限就通过；本表要求登记值与当前行数完全相等，因此不存在「合法增长到 cap」的空隙。这是有意的：T12 的 29 条要逐条处理到只剩 2 条豁免，中间每一步的缩减都必须落在 diff 里。

登记表的历史轨迹：`8dc0354` 时有 3 条（`driver.rs` 859、`inst.rs` 703、`vm.rs` 5,031）；`vm.rs` 外围切分后该条 1-for-1 换成 `vm/run_function_v2.rs` 3,032，`run_function_v2` 分解完成后删除。最终树 `1a3e4e2` 的表只剩 2 条，即第 1 节的两条豁免。2026-12-07 ADR-021 后为 **1 条**（`inst.rs` 703）；`driver.rs` 豁免已消除，见第 12 节。

---

## 4. 决策三：布局约定（`foo.rs` + `foo/`）

- **模块根**：`foo.rs` 保留为根文件，子模块放在同级 `foo/`（`codegen.rs` → `codegen/`，`v2/verify.rs` → `v2/verify/`，`lower.rs` → `lower/`）；不使用 `foo/mod.rs`。crate 根 `lib.rs` / `main.rs` 按 Rust 的解析规则把 `mod` 指向 `src/` 同级的文件（`crates/utiny-driver/src/lib.rs` 新拆出的 5 个模块、`crates/utiny-cli/src/main.rs` 新拆出的 4 个模块、`crates/utiny-lir/src/lib.rs` 的模块都是这样），不引入 `src/lib/` 这类非标准路径。
- **非根文件**：`foo.rs` 的分片放在兄弟目录 `foo/`（例如 `crates/utiny-ir/src/v2/verify.rs` → `crates/utiny-ir/src/v2/verify/`）。根文件保留原 `use` 头、`mod` 声明与 `pub use` 回导出；公共路径不变（`utiny_ir::v2::verify::verify_ir_v2`、`utiny_lir::lower_program_to_lir` 等继续可用）。
- **可见性**：分片用 `use super::*;` 取回原导入；被分片引用的私有字段、方法与类型只做最小 `pub(super)` 外扩，不把整棵子树改成 `pub(crate)`。等价性记录里，`types.rs` 的 51 条缺失行中 43 条是可见性/委托/导入，`bigint.rs` 恰好 5 条 `pub(super)`，`memory.rs` 恰好 8 条。
- **命名与顺序**：按源码顺序就近成组，文件名取该组职责或首个顶层项；子模块按原代码顺序声明。`linker` 的 14 个 concern 模块、`verify` 的 13 个 `block_*` 指令族加 `block.rs` 驱动、`lower` 的 10 个 `inst_*` 族、`emit_inst` 的 18 个指令族都按这个规则。
- **前端 crate 不动**：十个前端 crate 继续用 ADR-019 第 3.1 节的 `foo/mod.rs` 布局，本 ADR 不改。仓库里已有 7 处 `foo.rs + foo/` 与 47 处 `foo/mod.rs` 并存，没有同一模块两套写法同时存在；其他 crate 沿用前者。
- **不删除文件、不移动目录、不改 crate 名、不改公共 API 签名。**

---

## 5. 决策四：工具边界（切分器只渲染与比对）

- 2026-12-06 用户裁决：源码只经 Write/Edit 落盘（写入扫描覆盖每一次写入），切分器不执行 `apply`。
- `scripts/refactor/split_crates.py` 只有两个子命令：`plan` 在 `/tmp` 渲染预期树（每文件 SHA-256），`check` 把工作树与预期树逐字节比对；两者都不写仓库文件。源码由执行者（或并行子代理）用 Write/Edit 按渲染结果落盘。
- 渲染器在过程中补齐四个能力：保留 crate 根文件名、内联 `mod`、多行返回类型、`foo.rs + foo/` 布局。修复表（`spec.Fix`）另补四项：拆分 tuple struct 的字段外扩、仅为测试导入条目、在模块文件里保留条目、按「片段持有什么」调用片段。
- 补偿手段是 `check` 零差异加每个单元的全量门禁；因为没有「脚本直接写源码」的路径，也就不存在脚本绕过写入扫描的缺口。这条约束反向决定了 `driver.rs` 的豁免：7 处程序路径可变的 `Command::new` 不能被扫描器重写，也就不能搬走。**2026-12-07 修订**：ADR-021 用固定字面量 `/usr/bin/env` 启动器把变量路径降为 argv，该豁免已消除。
- 切分器与驱动脚本是 Python/shell，L6 按其措辞只约束 `.rs` 文件；工具自身行数不在本 ADR 强制（与 ADR-019 第 6 节同口径）。

---

## 6. 决策五：一单元一红一绿一提交一证据块

1. **红**：从 `OVERSIZE_FILES` 删除该文件条目（数组长度 N→N-1），运行 `cargo test --locked --workspace --test crate_file_layout`；TEST-LAYOUT-07 必须指名该文件与行数，保留失败输出。红态证明测试真的在检查这个文件，而不是碰巧通过。
2. **绿**：按第 4 节的布局写入源码（或先分解函数再搬），同一命令通过（`crate_file_layout` 2 passed），再跑第 9 节的全量门禁。
3. **提交**：一个文件一个提交；登记条目的删除与源码拆分在同一个提交；提交信息用 `refactor(<crate>): …`。
4. **证据**：在 `docs/acceptance/evidence/layout-all-crates-gates.log` 追加一个 `# ---- <base> <run-name> ----` 块，含 target（要拆的文件与行数）、red 输出、green 输出、等价性分类与计数、门禁结果、`STABLE` 行。`base` 是该单元提交前的树，块按提交/合并顺序追加。

并行执行时，部分单元在独立 worktree 上以 `a133dde` 等旧树为基线做红，合并进主树后重跑绿；证据块同时记录这两个上下文。T11 的前端单元与本轮的 11 个非前端单元共用这一份日志，所以日志有 60 个块，不止 T12。一文件一提交让 `git log --oneline` 本身就是实施清单，回退一个单元不会牵动其他文件。

---

## 7. 实施情况

**外围切分（阶段 1）** 先处理 29 条登记里能机械搬家的部分：11 个相对较小的超限文件（312–1,659 行）纯切分；`crates/utiny-core/src/numerics.rs` 1,344 行按数据/求值/乘法拆成 28 行根 + 6 个模块；`crates/utiny-lir/src/lib.rs` 740、`crates/utiny-cli/src/main.rs` 835 按 crate 根切分；`crates/utiny-backend/src/runtime.rs` 4,131 把两个内嵌 C 常量外置到 `resources/`（250 行根）；`crates/utiny-backend/src/codegen.rs` 6,208 按模块根切分。`codegen.rs` 的 19 个分片里 `codegen/emit_inst.rs` 仍有 2,120 行，登记条目从 `codegen.rs` 转给 `emit_inst.rs`，条目数净不变。

阶段 1 结束时登记表 **14 条**：12 个待进一步拆分的文件 + 第 1 节的 2 条豁免。计划预估是 12 条（10 个待拆分文件 + 2 条豁免）；实际是 12 个文件各需要一个拆分单元，比计划多两个。12 个文件是表中 11 个加 `vm.rs`；其中 `crates/utiny-driver/src/lib.rs` 的根切分、`crates/utiny-ir/src/v2/bigint.rs`（652 行）与 `crates/utiny-ir/src/v2/memory.rs`（1,056 行）的 `impl` 拆分都在 stage 1b 完成，没有在阶段 1 一次拆完。

11 个已提交的拆分单元如下（行数从证据日志抄录；「新树」列是根行数 + 分片数，括号内为全部文件合计行数）：

| 单元文件 | 原行数 | 新树（根 + 分片；合计） | 提交 | 证据块 run 名 |
|---|---|---|---|---|
| `crates/utiny-driver/src/diagnostics.rs` | 2,732 | 73 + 25（2,938） | `eb73300` | `utiny-driver-diagnostics` |
| `crates/utiny-driver/src/lib.rs` | 830 | 26 + 5（877） | `c16038c` | `utiny-driver-lib` |
| `crates/utiny-ir/src/v2/types.rs` | 987 | 223 + 10（1,117） | `ede5d5b` | `utiny-ir-types` |
| `crates/utiny-driver/src/parallel.rs` | 430 | 17 + 6（664） | `70cca64` | `utiny-driver-parallel` |
| `crates/utiny-ir/src/v2/linker.rs` | 1,372 | 34 + 14（1,629） | `d152052` | `utiny-ir-linker` |
| `crates/utiny-ir/src/v2/bigint.rs` | 652 | 33 + 8（688） | `e21b2e2` | `utiny-ir-bigint` |
| `crates/utiny-ir/src/v2/memory.rs` | 1,056 | 25 + 11（1,129） | `466b633` | `utiny-ir-memory` |
| `crates/utiny-ir/src/v2/dyn_runtime.rs` | 1,937 | 27 + 17（2,245） | `cfbeb8f` | `utiny-ir-dyn-runtime` |
| `crates/utiny-ir/src/v2/verify.rs` | 2,353 | 23 + 18（2,696） | `19c8877` | `utiny-ir-verify` |
| `crates/utiny-lir/src/lower.rs` | 1,326 | 55 + 19（1,654） | `103ee2b` | `utiny-lir-lower` |
| `crates/utiny-backend/src/codegen/emit_inst.rs` | 2,120 | 151 + 18（2,426） | `8dc0354` | `utiny-backend-emit-inst` |

前四个单元的证据块 base 依次是 `a133dde`、`eb73300`、`c16038c`、`ede5d5b`，其余七个共用 `70cca64` 基线；表里的 run 名可在证据日志的 `# ---- ` 头里定位。表外的最后单元 `run_function_v2` 的证据块 base 是 `618cd42`。

被点名的长函数/成员的去向：`core_explain_registry` 2,223 行 → 25 个按诊断族划分的模块；`verify_block_with_imports` 1,743 行 → `block.rs` 驱动 + 13 个 `block_*` 指令族；`relocate_inst` 472 行 → 37 行分发表；`link_modules_v2_bag_extern` 320 行 → `entry.rs` 的分阶段编排；`compile_modular_v2_parallel` 315 行 → 68 行；`lower_inst` 451 行 → 56 行分发表 + 10 个 `inst_*` 族；`emit_inst` 2,116 行 → 18 个指令族；`run_function_v2` 3,014 行 → 214 行主循环 + `state.rs` 86 + 19 个 `step_*` 指令族（`c5208b2` … `1a3e4e2`）。

**登记表变化**：29 → 14（阶段 1 结束）→ 3（`8dc0354`）→ 2（`vm.rs` 外围单元与最后 `run_function_v2` 单元完成后）。12 个待拆分文件全部提交；截至 `1a3e4e2`，`crates/*/src` 下只剩 `driver.rs` 859 与 `inst.rs` 703 两条登记豁免，其余全部 ≤300（非前端最大 `numeric_cast.rs` 299，前端最大 298）。**2026-12-07 修订**：ADR-021 后只剩 `inst.rs` 703 一条。

---

## 8. 等价性方法

- **去空白多重集**：对每对相邻树，去掉空行与行首尾空白后，把旧文件与新树的对应文件分别排序，用 `comm` 比较，统计「旧文件有、新树没有」的行（missing）与「新树多出」的行（extra）。missing 行逐条归入已知类别并说明原因：导入重组、rustfmt 重排、可见性外扩（`pub(super)`/`pub(crate)`）、借用适配（去掉多余的 `&mut`、改传 `&TypeTable`）、参数重命名、分发包装（`unreachable!`/单行委托）、注释调整。**未解释行必须为 0（`UNEXPLAINED=0`）**，各类计数写进证据块。
- **逐字符检查用在大函数上**：`verify.rs` 的旧 336–2035 行指令分支与新 13 个族模块按原分发顺序拼接，归一化后各 35,566 字符完全相同；108 个 `InstructionV2` 变体名的出现次数一致，184 个 `invalid(code, message)` 对一致。`emit_inst.rs` 用 `comm -23` 直接比较，旧文件相对新树缺失 0 行。
- **11 个单元的 missing 量级**：最低 0（`emit_inst.rs`），最高 107 条/231 次出现（`verify.rs`）；其余为 4（`driver/lib.rs`）、5（`bigint.rs`）、8（`memory.rs`）、12（`parallel.rs`）、27（`diagnostics.rs`，36 次出现；`linker.rs`，unique）、30（`dyn_runtime.rs`）、43（`types.rs`，unique）、64（`lower.rs`）。全部归入上述类别，`UNEXPLAINED` 一律 0。
- **局限**：行多重集不证明控制流等价。真正的行为等价由第 9 节的全量测试、compiler oracle、增量/并行 parity 与 CLI 三方差分门禁承担；本 ADR 不以等价性统计单独宣称行为不变。

---

## 9. 门禁

每个单元提交前在同一棵树上跑：`cargo build --locked --workspace`、`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace --all-targets`。11 个证据块的记录一致：

- build / fmt / clippy 均 0 失败；
- 全量测试 **75 个 `test result:` 块、563 passed / 0 failed**；
- `crate_file_layout` **2 passed**；`frontend_crate_layout` **6 passed**；
- Python 重构套件 **136 项全部通过**；
- `bash scripts/self-check.sh` **PASS**；
- R1 0、R5 0、R6 22（证据块原文）；R5 的 0 表示 `Cargo.toml`/`Cargo.lock` 无变化，R6 的 22 是 `docs/research/unknowns.md` 中含 `UNKNOWN` 的行数。

阶段 0 的基线块是 **561 passed / 74 blocks**（`TEST-LAYOUT-07/08` 尚未存在）。新增两个测试与一个测试二进制后为 563/75，差值正好是 +2 个测试 / +1 个结果块，其他测试数量未变。R3/R4/R8 具名套件（compiler oracle、诊断 parity、增量/并行 parity、frontend SPI contract）的通过记录见同一份证据日志与 INSTANCE 第三十九节。

覆盖率按第三十八节第 7 项口径在最终树 `1a3e4e2` 单独实测（`-C instrument-coverage`；本机未装 `cargo-llvm-cov`）：**行覆盖率 81.19%（110,110 / 135,623 行）、区域 80.59%（175,316 / 217,548）、函数 85.09%（5,147 / 6,049）**，满足 ≥80% 门禁；报告见 [coverage-final-1a3e4e2.txt](../../acceptance/evidence/coverage-final-1a3e4e2.txt)。

---

## 10. 已知边界

- **测试文件不受限**：300 行规则只查各成员 `src/` 下的 `.rs`；`tests/`、`benches/`、`examples/` 与 `build.rs` 不在扫描内（用户裁决「不纳入，只管 `src/`」）。
- **L6 的函数体 50 行那一半仍未强制**：没有测试检查单个函数体的长度；本轮的分解由文件行数与登记表驱动，不是 50 行规则驱动。这一点与 ADR-019 相同。
- **最终只剩 2 条豁免**：
  1. `crates/utiny-backend/src/driver.rs` 859 行：7 处程序路径可变的 `Command::new`（第 118、331、420、593、694、803、828 行）无法经写入扫描重写，计划记录 499 行不能搬走。备选方案 `Command::new("/usr/bin/env").arg(…)` 会改变错误路径与可观察行为，需要单独的 TDD，不在本轮做。**2026-12-07 修订：该豁免已由 ADR-021 消除；此条为历史结论，最终只余第 2 条。**
  2. `crates/utiny-ir/src/v2/inst.rs` 703 行：`enum InstructionV2` 405 行不能拆（Rust 的 `enum` 必须整体定义），且 405 已超过 300，搬走其余 22 个条目也不能使文件合规。
- **Rust 1.85 未实测**：U24 仍为 `UNKNOWN`，`rust-version = "1.85"` 不变；用户 2026-12-06 决定本轮不再安装/实测该工具链。
- **TEST-LAYOUT-08 不读 git 历史**：它保证「cap 与当前行数不等即失败，任何长度变化都必须显式改表」，不自动证明新的 cap 小于旧 cap；「只能变短」由这条机制加评审保证，而不是由历史比对断言。
- **切分器没有仓库写权限**：`plan`/`check` 只碰 `/tmp`；如果工作树与预期树不一致，`check` 以非零退出，不会覆盖或静默修复。
- **覆盖率**：见第 9 节；最终树 `1a3e4e2` 实测行覆盖率 81.19%，达标。

---

## 11. 不在范围内

- 不改任何语句（登记豁免的文件除外）、不改任何可观察行为、诊断或产物、不改任何对外路径。
- 不新增 crate 边界、不移动目录、不改 crate 名、不新增第三方依赖。
- 不强制 L6 的「函数体超过 50 行」部分；不把 300 行规则扩大到 `tests/`、`benches/`、`examples/` 或 `build.rs`。
- 不处理 T11 的前端 45 个函数分解与 `tests/frontend_oversize` 的登记表；T11/T12 的边界以 `docs/tasks/tasks.md` 的条目为准，两者只是共用一份证据日志与同一套门禁。
- 不做 `driver.rs` 的 `Command::new("/usr/bin/env")` 改写：那会改变行为与错误路径，应另立 TDD。**2026-12-07 修订：已由 ADR-021 完成。**

---

## 12. 2026-12-07 修订：`driver.rs` 豁免被 ADR-021 消除

- **被取代的旧结论**：第 1、5、7、10、11 节把 `crates/utiny-backend/src/driver.rs` 的 859 行余量写成最终豁免；理由是 7 处变量路径 `Command::new` 无法经写入扫描重写，且 env 改写会改变「找不到编译器」的错误路径，需要单独立项带 TDD。
- **新事实**：ADR-021 已完成该独立项。`driver.rs` 现为 113 行根 + `driver/{process 231, probe 101, compile 148, runtime_compile 108, link 193, artifact 100, support 7}`，合计 1,001 行；新树唯一的进程构造是 `process.rs` 的字面量 `/usr/bin/env`，7 处变量路径作为 `env` 的 argv。`tests/crate_file_oversize/mod.rs` 的登记表从 2 条降为 1 条（仅 `inst.rs` 703）。
- **原因**：`ToolchainCommand` 把「程序名」固定为字面量，把探测路径降为 argv；`ensure_spawnable` 用 `metadata`/`is_file`/执行位预检把缺失与不可执行路径固定在 `E-NATIVE-TOOLCHAIN-NOT-FOUND`，4 个单测（含含空格路径的真实 spawn）先红后绿。错误码不变，只有两处错误消息文本与探测环境变量发生变化。
- **留痕**：ADR-021；`docs/project/INSTANCE.md` 第三十九节第 8、12 项与第四十节；`docs/tasks/tasks.md` T13；证据块 `utiny-backend-driver`。

