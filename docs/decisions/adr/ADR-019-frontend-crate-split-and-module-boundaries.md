# ADR-019：前端 crate 拆分与模块边界（`utiny-frontends` 按职责拆成九个 workspace 内部 crate，并落地 300 行文件规则）

- 状态：**已批准并实施（2026-12-05 用户批准拆分计划，并确认三项范围取舍：同时拆超长文件、先分项提交再拆、可用子代理并行；2026-12-06 实施完成）**。实施记录、豁免清单与门禁真实结果见 [docs/project/INSTANCE.md](../../project/INSTANCE.md) 第三十七节。
- 演进基线：构建于 0.8 Phase 2（[ADR-018](./ADR-018-native-compiler-infrastructure-and-six-pillars.md)）之上，分支 `refactor/split-utiny-frontends`。**不改任何语句（登记豁免的函数除外）、不改任何可观察行为、诊断或产物、不改任何对外路径。**
- 关联规格：[SPEC-SPI-001](../../specs/SPEC-SPI-001.md)（`LanguageFrontend` SPI 与 `FrontendRegistry`）
- 关联宪法：[docs/specs/constitution.md](../../specs/constitution.md)（新增 `C8.8`；坚守 `C3` 纯编译器定位与 `R5` 零未批新增第三方依赖）
- 关联编码约定：[docs/coding/style-and-naming.md](../../coding/style-and-naming.md) L6（单文件超过 300 行时拆分）
- 关联记录：[ADR-014](./ADR-014-language-frontend-spi-registry-and-minilang-proof.md)（SPI 与注册表的首个落地证明；本 ADR 不改它的任何结论）

---

## 1. 动机

拆分前的 `crates/utiny-frontends` 有 56 个文件、127,469 行，其中 48 个文件超过 300 行（最长的 `go1/body.rs` 12,715 行），并在一个 crate 里同时承担七类职责：

| 职责 | 位置 |
|---|---|
| `LanguageFrontend` SPI 契约与缓存 trait | `spi.rs`、`lib.rs` |
| 分析事实 | `facts.rs` |
| 12 个内置 profile 的前端实现 | `c0`、`c11`（含 c23）、`go0`、`go1`、`minilang`、`py3`、`cpp20`、`rust2024` |
| 虚拟标准库数据与内建 IR 模块 | `stdlib/` |
| C 预处理器 | `c11/preproc.rs` |
| 按 profile 分发的注册表与 C/Go 适配器 | `registry.rs`（1,463 行） |

后果有三：改任何一种语言都要重编整个 crate；语言模块之间靠 404 处 `pub(crate)` 互通，没有编译期边界；L6 的「单文件超过 300 行时拆分」没有任何自动检查。

三组实测决定了做法的边界：

- **代码搬家不改变任何产物字节。** crate 是平的：没有内联 `mod`、`cfg`、`include!`、模块级宏，所有顶层项从第 0 列开始，也没有依赖源码位置的结构（`type_name`、`file!()`、`line!()`）。
- **文件切分的唯一障碍是条目本身长于限制**：44 个函数的函数体与 1 个 trait impl。其余都能机械切分且不改语句。
- **`registry.rs` 按语言族完全可分**：注册机制约 110 行；C 族与 Go 族的适配器和辅助函数互不交叉，唯一共用的是 `empty_module_deps`。

---

## 2. 决策一：九个 workspace 内部 crate

| crate | 内容 | 除 `utiny-core` 外的依赖 |
|---|---|---|
| `utiny-frontend-spi` | `spi`、`facts`、缓存 trait 与类型、`unsupported_feature`、`local_slot_limit`、依赖图算法 `graph::{find_cycles, topo_layers_deps_first}`、`empty_module_deps` | `utiny-ir`、`serde` |
| `utiny-stdlib` | 虚拟标准库数据（头文件表、各语言 stdlib 源码）与内建 IR 模块构造 | `utiny-ir` |
| `utiny-frontend-cpreproc` | C 预处理器与 `CStandardMode` | `utiny-frontend-spi`、`utiny-stdlib` |
| `utiny-frontend-c` | `c0`、`c11`/`c23`、`c11_stdlib_archive()`、C 族适配器 | `utiny-ir`、`utiny-frontend-cpreproc`、`utiny-frontend-spi`、`utiny-stdlib` |
| `utiny-frontend-go` | `go0`、`go1`、Go 族适配器 | `utiny-ir`、`utiny-frontend-spi`、`utiny-stdlib` |
| `utiny-frontend-minilang` | `minilang/0.1` | `utiny-ir`、`utiny-frontend-spi`、`utiny-stdlib` |
| `utiny-frontend-python` | `py3/0.1` | `utiny-ir`、`utiny-frontend-spi`、`utiny-stdlib` |
| `utiny-frontend-cpp` | `cpp20/0.1` | `utiny-ir`、`utiny-frontend-cpreproc`、`utiny-frontend-spi`、`utiny-stdlib` |
| `utiny-frontend-rust` | `rust2024/0.1` | `utiny-ir`、`utiny-frontend-spi`、`utiny-stdlib` |
| `utiny-frontends`（保留） | 组合根：`lib.rs` 回导出全部旧路径；`registry.rs` 只留注册机制；`stdlib.rs` 回导出虚拟标准库 | 以上全部、`utiny-ir` |

`c11_stdlib_archive()` 要调用 C 前端，放进 `utiny-stdlib` 会成环，所以它随 C crate 走（`utiny_frontend_c::c11::stdlib_archive`），门面继续以 `utiny_frontends::stdlib::c11_stdlib_archive` 回导出。

### 2.1 禁止的依赖边

1. 新 crate 不得依赖 `utiny-frontends`、`utiny-driver`、`utiny-cli`、`utiny-backend`、`utiny-lir`。
2. 语言 crate 之间不得互相依赖（`c` 与 `cpp` 只经 `utiny-frontend-cpreproc` 共享预处理器）。
3. 除既有的 `serde`（仅 `utiny-frontend-spi`）外不得有任何第三方依赖（IC-5、R5）。

三条都由 `tests/frontend_crate_layout.rs` 的 `TEST-LAYOUT-02` 随全量测试强制，不靠约定。

### 2.2 路径稳定性保证

- `utiny_frontends::*` 的全部旧路径继续有效：`lib.rs` 以 `pub use utiny_frontend_c::{c0, c11}` 这类回导出保住语言模块路径；`utiny_frontends::c11::preproc::*` 与 `utiny_frontends::c11::CStandardMode` 由 `pub use utiny_frontend_cpreproc as preproc;` 保住；适配器类型 `registry::{C0Frontend, C11V2Frontend, …}` 由门面回导出。`TEST-LAYOUT-03`（门面只剩 `lib.rs`、`registry.rs`、`stdlib.rs`）与 `TEST-LAYOUT-04`（消费方用到的一批路径可解析）把这两点固定下来。
- 唯一的消费方改动是 `crates/utiny-driver/src/graph.rs` 与 `parallel.rs` 各一行导入：`utiny_frontends::go1::packages::{find_cycles, topo_layers_deps_first}` → `utiny_frontends::graph::{…}`。
- `FrontendRegistry::builtin()` 的 12 个 profile 与注册顺序不变（`TEST-LAYOUT-01` 核对成员，`TEST-LAYOUT-06` 核对 profile 与顺序）。
- 跨 crate 后必须公开的项共 11 个：`AnalysisFacts::{declare, call, local}`（原 `pub(crate)`）、`empty_module_deps`、`unsupported_feature`、`local_slot_limit`（原私有；以上在 `utiny-frontend-spi`），`c11_stdlib_archive()` 用到的 `LIBC_STRING_SRC`、`LIBC_CTYPE_SRC`、`LIBC_STDLIB_CORE_SRC`、`build_libc_builtins_module`（原私有；`utiny-stdlib`），以及随唯一的使用者 `preproc` 一起迁入 `utiny-frontend-cpreproc` 的 `c11_error`（原 `pub(crate)`）。

---

## 3. 决策二：300 行文件规则与豁免

### 3.1 规则

前端十个 crate 的 `src/` 下每个 `.rs` 文件不超过 300 行，由 `tests/frontend_crate_layout.rs` 的 `TEST-LAYOUT-05` 随全量测试检查。切分是机械的，不改语句：

- **资源外置**：内嵌的 Python/C 源码字符串常量与头文件表改为 `include_str!` 引用各 crate `resources/` 下的文件，字节不变。
- **`foo.rs` → `foo/mod.rs` 加若干分片**。`mod.rs` 保留原 `use` 头，加 `mod` 声明与回导出，同级模块的 `super::foo::X` 路径继续有效；分片按源码顺序就近成组，文件名取该组首个顶层项。
- **超长 `impl` 按方法拆成兄弟 `impl`**，泛型头原样复制。
- 分片用 `use super::*;` 取回原文件的导入；被分片引用的私有字段、方法与类型改 `pub(super)`；分片里的 `super::` 改 `super::super::`。

### 3.2 豁免

切分在一个条目长于限制处停下：函数体，或 trait impl（rustc 不允许同一个 trait 的 impl 分成两块，E0119）。每个这样的条目独占一个以它命名的文件，并在 `TEST-LAYOUT-05` 的两张表（`OVERSIZE_FUNCTIONS`、`OVERSIZE_TRAIT_IMPLS`）里登记路径与登记时的行数上限。登记的文件只能变短，不能变长；文件一旦不超限或被删除，登记项必须去掉；登记一个不存在的路径同样失败。`scripts/refactor/test_layout_registration.py` 把两张表与生成切分计划的代码交叉核对。逐项清单与原因见 INSTANCE.md 第三十七节。

**真正的函数拆分是另一轮工作**，需要逐函数 TDD，本 ADR 不承诺。

---

## 4. 执行方式

1. **切分器** `scripts/refactor/split_frontends.py`（`plan`/`status`/`apply`/`check`）按词法定位顶层项与方法边界，把两阶段渲染成逐字节确定的步骤树（每步一棵树、每文件 SHA-256），计划只写 `/tmp`。`apply` 只在文件的现状等于计划预期、或等于计划中某一步的结果时才写；`check` 逐文件比对，任何差异即非零退出。
2. **驱动** `scripts/refactor/run_frontends_split.sh <a|b> [--plan DIR] [--to STEP] [--gates full|check] [--no-commit]` 逐步执行：落盘 → cargo 写 `Cargo.lock`（唯一写者）→ `check` → `cargo build --locked --workspace`、`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、全量测试。`--to STEP` 停在某一步；`--no-commit` 让该步的文件留在工作区，由执行者核对暂存集（恰为计划中该步写入或删除的文件；Phase B 不得含清单与 `Cargo.lock`）后再提交。
3. **提交序列**：Phase A 四个提交（`utiny-frontend-spi` → `utiny-stdlib` → `utiny-frontend-cpreproc` → 六个语言 crate），Phase B 八个提交（每个 crate 一个 `refactor(frontends): modularize <crate> into ≤300-line modules`）。每个提交自身可编译、build/fmt/clippy 通过；全量测试在每个提交上都通过，唯一例外是下一条所说、按设计为红的 `TEST-LAYOUT` 测试——所以单独检出 `5c89a02` 或 Phase B 的前七个提交时，不加跳过参数的全量测试会失败。
4. **测试顺序（R2）**：`TEST-LAYOUT-01…04、06` 先红后绿，随 Phase A 最后一步转绿；`TEST-LAYOUT-05` 随 Phase B 最后一步转绿。中间提交里这些测试按设计是红的，所以驱动的测试门在中间步骤跳过它们，在阶段最后一步跑完整套。
5. **落盘路径（如实登记）**：源码由切分器按计划写入，**不经过编辑器逐文件的 Write/Edit 安全扫描**；补偿是逐文件 SHA-256 与计划比对（`check` 零差异）与安全扫描。提交前的 Mimosa Hook 审计在每一次提交时都以 `scanner_enobufs` 结束、没有得到完整结论（它自己的提示是「按兼容策略继续，但不要宣称项目安全」），所以全部提交之后重跑了一次静态扫描（深度 normal，2026-12-06）：`scan-2026-12-05T23-47-50.302Z-db16b2da4590`，754 个文件全部解析、0 findings，依赖风险 0 个受影响包。该深度下威胁建模、发现与路径分析三个阶段为 `not_applicable`，即这只是静态证据，不构成「项目安全」的结论。这样执行是用户在知悉钩子规则后的明确指示（2026-12-06：「继续，你来运行不要让我动手」）。

---

## 5. 结果与验证

- **规模**：拆分后十个前端 crate 的 `src/` 共 541 个 `.rs` 文件、125,392 行，其中 45 个超过 300 行（44 个函数文件与 1 个 trait impl），全部是第 3.2 节登记的条目，且都不长于登记时的行数上限；其余 496 个文件不超过 300 行。拆分前是一个 crate 的 56 个文件、127,469 行、48 个超限。
- **零行为变化**：用基线提交 `f7f798b` 与最终提交 `b223d23` 各自构建的 CLI，对覆盖全部 12 个 profile 的 14 个语料项目逐项比较 `check` 与 `build` 的退出码、stdout/stderr 与 `.utir` 的 SHA-256，14 项全部相同、0 项有差异。Phase A 的四个提交逐行核对过：差异只有两行 driver 导入、改从另一个 crate 起写的导入路径、第 2.2 节列出的 11 处可见性改动，以及路径变长后被 rustfmt 重排的签名与调用。Phase B 的八个提交对每对相邻树做语句行对账，没有归入已知类别的残余行逐条读过。证据与命令见 INSTANCE.md 第三十七节与 `docs/acceptance/evidence/frontend-split-equivalence.log`。
- **门禁**：构建、`cargo fmt --check`、`clippy -D warnings`、全量测试、R3/R4/R8 具名套件与覆盖率的结果一律以 INSTANCE.md 第三十七节记录的真实输出为准。

---

## 6. 不在范围内

- 不改任何语句（登记豁免的函数与 trait impl 除外），不改任何可观察行为、诊断或产物。
- 不新增第三方依赖；不把 `utiny-frontends` 改名。
- 不处理其他 crate 的超长文件；不改写已经登记豁免的函数与 trait impl。
- **不等同于 ADR-018 Phase 4 规划的「前端公共层重构」**：本 ADR 只重排代码位置与依赖方向，不提取各语言前端之间的公共层，Phase 4 的规划不变。
- 驱动与切分器是 Python 与 shell 工具，L6 的 300 行规则按其措辞只约束 `.rs` 文件，这些工具的行数作为边界在 INSTANCE.md 登记，不在本 ADR 强制。
