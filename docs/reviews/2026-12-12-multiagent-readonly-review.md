# UTinyCompiler 多代理批判性审查（只读）— 2026-12-12

> **性质**：只读审查报告，附用户对话框裁决记录。审查过程未修改仓库任何既有文件（`crates/`、`tests/`、`scripts/`、`.github/`、`.claude/`、`Cargo.toml`、`Cargo.lock`、既有 `docs/` 均未写入）。本文件是本轮唯一新增物，**未提交**；用户裁决等 R7 全绿后随整树提交，不单独提交（4.1 第 17 项）。
> **锚点**：`main@39856cc` + 未提交改动的工作区快照，固化于 2026-12-12 12:22:53–55（`git status` 94 M + 57 ??；`git diff HEAD` 94 文件 +1953/−919）。
> **行号口径**：未注明处均为快照行号；与 HEAD 不同处注「HEAD :N」。审查期间工作区持续漂移，落盘时的实时树已不同于快照（附录 B）。
> **证据约定（R6）**：结论绑定 `file:line` 与日期。实跑过的写明命令与输出摘要，未实跑的标「未实跑」，无证据的标 `UNKNOWN`。探针、日志、两版二进制都在仓库外的 `/tmp/utiny-review-20261212/`（易失；复现方法见附录 A）。

## 0 摘要

- **快照树不能按 R7 提交**：全量测试 8 个失败、`clippy -D warnings` exit 101（F-01、F-05、F-06）。HEAD `39856cc` 自身全绿。
- **71 条发现：P0 4 / P1 6 / P2 40 / P3 21**。P0 中 3 条属于「接受合法程序却算错或发布错产物」的静默错误编译（F-02、F-03、F-04），1 条是经校验 IR 在 VM 内 panic（F-01）。F-01、F-03 由未提交改动引入；F-02、F-04 是 HEAD 既有。
- **P0 一览**
  - F-01 VM `ComplexToComplex` 转换命中 `unreachable!`，exit 101（未提交引入）。
  - F-02 C `static` 局部变量被接受但没有静态存储，`next()` 三次调用返回 1 而非 3，VM 与 native 产物同错（HEAD 既有）。
  - F-03 常量表达式里的 cast 不窄化，`(char)300` 得 300，enum 值、数组长度、native 常量全错（未提交引入；HEAD 冷态是响亮拒绝）。
  - F-04 模块缓存不按编译器构建区分，旧构建会复用新构建的判定并发布自己本应拒绝的 `.utir`（HEAD 既有）。
- **裁决**：22 项待裁决事项已由用户通过对话框全部裁定（第 4 节），没有剩余未裁决项。裁决只确立方向，**没有任何一条被执行**。
- **没有覆盖到的**：性能（未做任何测量）、Miri、容器门、wasm32 实跑、`utiny-stdlib` 函数体、`utiny-lir`、backend codegen 函数体、多数前端子目录（1.3 节）。

## 1 覆盖范围

### 1.1 门禁实跑

两个锚点各自在独立 target 目录里跑，HEAD 用干净克隆，快照用工作区副本。

| 命令 | HEAD `39856cc` | 快照（HEAD + 未提交） | 说明 |
|---|---|---|---|
| `cargo build --locked --workspace` | exit 0 | exit 0 | 已实跑 |
| `cargo test --locked --workspace --all-targets` | 155 个测试二进制，1004 通过 / 0 失败 / 1 忽略 | `--no-fail-fast`：163 个测试二进制，1047 通过 / 8 失败 / 1 忽略，exit 101 | 已实跑 |
| `cargo fmt --all -- --check` | exit 0 | exit 0 | 已实跑 |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | exit 0 | exit 101 | 已实跑；`tests/cpp_anon_agg.rs:22:17` unused import `Path`（F-06） |
| `bash scripts/self-check.sh` | PASS | PASS（exit 0） | 已实跑；快照同树有 8 个失败测试仍 PASS（F-50） |
| `cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80` | 81.54%（118659/145526），exit 0 | 原命令 exit 101、无报告 | 已实跑；用 `--skip` 跳过 8 个失败测试后得 81.23%（119885/147595），仅作参考 |

快照 8 个失败测试的归属：`tests/cpp_anon_agg.rs` 5 个（F-06）、`tests/m1_scalars.rs` 2 个（F-01 panic）、`tests/v03_m4_virtual_stdlib.rs` 1 个（F-05）。

### 1.2 分片与预算

子代理共 8 个（7 个分片 + 1 个独立复核），未超预算。

| 分片 | 范围 | 探针实跑 | 原始条目 |
|---|---|---|---|
| repo | `.github/workflows/ci.yml`、`scripts/`、`.claude/settings.json`、`tests/`（grep 全量 + 10 文件抽读）、`tools/utiny-mcp`、容器三件套、`benchmarks/ai-eval`、验证矩阵 | 4 | repo-01…09 |
| irvm | `crates/utiny-ir/src/v2/`：`inst.rs`、artifact 格式、vm cast/explore、verify、materialize、side table | 8 | irvm-01…06 |
| fegpr | Go、Python、Rust 三前端的 lib、adapters、parser、checker 入口 | 约 30 | fegpr-01…10 |
| pipe | driver 管线（`parallel/unit.rs`、`artifact_io/*`、`diagnostics/*`、`compile.rs`）、backend 进程与注册 | 8 | pipe-01…06 |
| spi | frontend-spi、frontends 注册表、frontends-common、cpreproc、minilang、driver/cli 里的语言字面量 | 16 | spi-01…09 |
| cli | `crates/utiny-cli/src`、`utiny-core` 诊断、`utiny-query`、`llms.txt`、`llms-full.txt`、`docs/quickstart.md`、诊断 JSON schema | 约 22 | cli-01…10 |
| fec | C/C++ 前端：56 个未提交 diff 逐主题过，257 文件机械扫描，真实库 fixture | 34 | fec-01…11 |
| 编排者自查 | 门禁实跑、漂移比对、文档一致性、亲手复现关键候选 | 约 24 | orch-01…19 |
| 独立复核 | P0/P1 候选 20 项（V1–V20），逐项重跑 | 重跑 | 见各条「复核」列 |

### 1.3 浅覆盖与未覆盖

- **只做了浅读的**：C/C++ 的 lower 与 check_expr（约 2.75 万行，只读了 diff 加定点深读）；`utiny-lir`；`utiny-core` 的部分；`tests/`（grep 全量 + 10 文件抽样）；`docs/`（一致性抽查）。
- **没有读的**：`utiny-stdlib` 函数体、minilang 内部、`utiny-ir` 的 dyn_runtime/linker/lift_v1/ub_lifetime、`driver/parallel/*`（`unit.rs` 除外）、backend codegen 函数体、前端子目录（`go0/`、`pyrt/`、`runtime/`、`sema/`、`types/`、`borrowck/`、`exhaustiveness/`、`macro_expand/`）、`acceptance/`、`benchmarks/`、`examples/`、`scripts/acceptance/*.sh`、`scripts/refactor/`。

### 1.4 未实跑

Miri、容器门、wasm32 链接、基准与任何性能测量、native 工具链失败路径（`E-NATIVE-TOOLCHAIN-*`）、py3 惰性表端到端、`--explore-concurrency`。凡依赖这些的结论都标了「未实跑」或 `UNKNOWN`。

## 2 发现表

「复核」列：`Vn 成立` 表示第二个子代理独立重跑后维持；`Vn 部分成立` 表示事实成立但严重度或表述被修正；`—` 表示不在二次复核范围（P2/P3）。状态标注在证据格开头：**未提交引入** / **HEAD 既有**。

### 2.1 P0（阻断）

| ID | 维度 | 严重度 | 位置 | 证据 | 影响 | 修复方向 | 验证方式 | 复核 |
|---|---|---|---|---|---|---|---|---|
| F-01 | 鲁棒性 | P0 | `crates/utiny-ir/src/v2/vm/numeric_cast.rs:15-23`、`:209-235`；`crates/utiny-ir/src/v2/vm/cast_helpers.rs:169` | **未提交引入**。规则 R4、宪法 C4。探针含 `(double _Complex)b1`、`(float _Complex)dc`：两版 `.utir` 同摘要 `0ddc5589…`；HEAD `run` 得 `language_result: 121` exit 0；快照 `run` panic `cast_helpers.rs:169:14: entered unreachable code: verified cast combination`，exit 101。`--error-format json` 也只输出 panic 文本。全量测试 `m1_scalars` 2 个失败 | 所有含复数间转换的 c11/go 程序在 VM 目标上从可用变为必崩，Oracle 与 native 路线分裂 | 把 `ComplexToComplex` 分支并入 `eval_float_cast`，或把它移出提前返回集合；同时删除 `numeric_cast.rs:209-235` 的不可达分支 | 重跑探针应 exit 0 且 `language_result: 121`；`cargo test --locked --workspace --test m1_scalars`（红→绿） | V1 成立 |
| F-02 | 鲁棒性 | P0 | `crates/utiny-frontend-c/src/c11/body/parse_local_decl_with_attrs/declare_plain.rs:104-117`；`crates/utiny-frontend-c/src/c11/body/register_local.rs:29-43` | **HEAD 既有**。`int next(void){static int n=0; return ++n;}` 调三次：HEAD 与快照 `check` 都 exit 0 零诊断，`run` 都得 `language_result: 1`（C 语义为 3）。native IR 里 `next` 每次调用 `alloca i32` 后 `store i32 0`。`tests/strict_static_checks.rs:377-395,790-795` 只断言不误报；`tests/v03_m6_real_idioms.rs:42` 的注释称覆盖 static locals，样例却只有文件作用域 `static` | 依赖 static 局部状态的 C 代码（计数器、缓存）在 VM 与 native 上都静默算错 | 裁决 5：先止损再实现。先对 `static` 局部报 `E-UNSUPPORTED-FEATURE`，再实现真实的静态存储 | 同探针 `run` 返回 3；native IR 中 `n` 有全局存储单元；补跨调用持久性测试 | V14 成立 |
| F-03 | 鲁棒性 | P0 | `crates/utiny-frontend-c/src/c11/parse_const_unary_fn.rs:86-135`（`:128-129` 自注 "cast is value-preserving"） | **未提交引入**。`enum E { X = (char)300 }; int arr[(char)300];`，`X == 44` 时返回 `sizeof(arr)/sizeof(int)`，否则 999。快照 `check` exit 0，`run` 得 999；native 常量为 `icmp eq i32 300, 44`。HEAD 冷态 `check`/`build` 都以 `E-TYPE-ARRAY-LENGTH` exit 1 拒绝。同一快照二进制里运行期 `(char)300==44` 为真。`tests/` 无常量 cast 窄化用例 | enum 值、数组长度、静态初始化静默出错；常量上下文与运行期语义自相矛盾 | 常量上下文的 cast 按目标类型窄化；实现前保持 HEAD 的响亮拒绝 | 同探针 `X == 44` 为真、返回 44；补回归测试；HEAD 的拒绝行为不得退化为静默接受 | V15 成立 |
| F-04 | 鲁棒性 | P0 | `crates/utiny-driver/src/cache/trim_disk_fn.rs:37-59`、`:71-104`；`crates/utiny-driver/src/outcomes.rs:17-20`；`crates/utiny-ir/src/v2/module/module_artifact.rs:19-32`；`crates/utiny-driver/src/parallel/unit.rs:142-144`、`:201`、`:234-235` | **HEAD 既有**。规则 R4、宪法 C5、`docs/specs/SPEC-INC-001.md:16-17`。HEAD 冷 `check` exit 1 → 快照 `check` exit 0 并写 `6d052ba8….utmod` → HEAD `check` exit 0 → HEAD `check --full` exit 1 → HEAD `check` 仍 exit 0。`build` 同样中毒：HEAD 冷 `build` exit 1 → 快照 `build` exit 0 → HEAD 暖 `build` exit 0 并发布 3406 字节 `poisoned.utir` | 工具链升级后残留的 `.utiny/cache` 让旧编译器重放新编译器的判定，发布自己本应拒绝的产物；同一二进制上增量结果不等于 `--full` | 裁决：构建身份入键。构建时设置 `UTINY_BUILD_ID`，`.utmod` 信封记录编译器身份，不符按 miss 回退 | 修复后重跑五步序列，HEAD 暖 `check` 应 exit 1；`tests/cache.rs` 增加双身份断言；`incremental_parity` | V20 成立 |

**F-01 证据明细**

- `numeric_cast.rs:15-23` 的提前返回把 `CastMode::ComplexToComplex` 路由进 `eval_float_cast`，而后者的 match 只有 IntToFloat、FloatToIntC11、FloatToIntGo、FloatToFloat 四个分支，落到 `cast_helpers.rs:169` 的 `_ => unreachable!("verified cast combination")`。
- 主 match 里原有的 `ComplexToComplex` 分支（`numeric_cast.rs:209-235`）因提前返回永远不可达。
- 前端产生点：`crates/utiny-frontend-c/src/c11/body/emit_implicit_arithmetic_convert.rs:139`、`crates/utiny-frontend-go/src/go1/body/emit_expr/unary.rs:77`。Go 的 `tests/m1_scalars.rs` 用例同样 panic。
- 复核新事实：F-01 与 F-17 同属 N-19 批次（证据文档 `docs/acceptance/evidence/c-expat-rescan-and-nseries-2026-12-12.md:34` 列了 `numeric_cast.rs`），其「门禁全过」按 crate 范围计，没有覆盖 workspace 全量。

**F-02 证据明细**

- 探针程序：

  ```c
  int next(void) { static int n = 0; return ++n; }
  int main(void) { next(); next(); return next(); }
  ```

- native 产物（`--target native --emit llvm-ir`，未执行二进制）：`define hidden i32 @next.utiny_internal() { %slot0 = alloca i32 … store i32 0, ptr %slot0 … }`，没有任何全局存储单元。缺陷在前端/IR 层，只修 VM 或只修 backend 都不够。
- `declare_plain.rs:104-117` 的 `is_static_local` 只影响 `InitState::Initialized` 与 `Local` 标记；`register_local.rs:29-43` 只建栈槽。
- 规格反证：`docs/specs/` 没有 SPEC-C11-001；`docs/specs/SPEC-CHECK-001.md:46` 的 `E-CHECK-ESCAPING-LOCAL` 反而隐含 static 局部地址可以返回，是受承认的构造。没有任何条款把 static 局部划在子集之外。

**F-03 证据明细**

- 探针程序：

  ```c
  enum E { X = (char)300 };
  int arr[(char)300];

  int main(void) {
      if (X == 44) {
          return (int)(sizeof(arr) / sizeof(int));
      }
      return 999;
  }
  ```

- 隔离矩阵（冷缓存）：HEAD 的 enum 形态、数组长度形态、组合形态全部 exit 1 `error[E-TYPE-ARRAY-LENGTH]`，不发布产物；快照全部 exit 0。
- 运行期对照：`return (char)300==44 ? 1 : 999;` 两版都得 `language_result: 1`。同一二进制内常量不窄化而运行期窄化，可直接用作回归断言。
- 未提交 diff 在 `parse_const_unary_fn.rs` 新增 `(TYPE) operand` 分支，并在 `:128-129` 丢弃 `_cast_ty`。
- 「HEAD 二进制同样得 999」的说法不成立于冷态：那是 F-04 的暖缓存造成的假象。

**F-04 证据明细**

- 缓存键 `v3_module_key`（`trim_disk_fn.rs:37-59`）= `"utiny.mod.v3"` + `CARGO_PKG_VERSION` + `BUILD_ID` + `DATA_MODEL_VERSION` + `TYPE_RULES_VERSION` + `NUMERIC_SEMANTICS_VERSION` + profile + target + logical_path + material_digest。
- `BUILD_ID` 的定义：

  ```rust
  pub(crate) const BUILD_ID: &str = match option_env!("UTINY_BUILD_ID") {
      Some(build_id) => build_id,
      None => "dev",
  };
  ```

  全仓库只有这一处提到 `UTINY_BUILD_ID`，没有任何构建脚本、CI 或文档设置它；两个预构建二进制里 `strings` 都是 0 命中，双双为 `"dev"`。`Cargo.toml:53` 两版同为 0.1.0。
- 归因：缓存键设计缺口成立。「应该抬语义版本常量」不成立——`docs/design/adr/ADR-017-ir-v2-polyglot-extensions.md:17` 明文要求三个常量保持不变；`git log -S '"type-rules-v2"'` 只有引入（`7f57c32`）和搬移（`7668479`）两个提交，`type-rules-v1` 从未存在过。
- `.utmod` 信封只有 `format`、`abi_id`、`abi_version`、`abi_digest`、`payload_digest`、`module`，没有编译器身份；`load_v3_module` 解码成功即复用。
- `--full` 不读模块缓存：`unit.rs:142-144` 只在 `CacheMode::Default && !collect_facts` 时 `load_v3_module`，`:234-235` 为 `"forced_full"`；另见 `crates/utiny-driver/src/cache/body_access.rs:143,199,232`。
- `tests/cache.rs` 只有 3 个测试（并发、损坏条目、路径被堵），没有版本身份断言。
- 触发面：缺口限于「预处理展开源逐字节相同，而前端判定或 IR 语义不同」。反方向（两版都接受但 IR 不同）没有构造出实例，如实记为未实跑成功。
- 团队自己的排障记录已提到「`.utiny` 缓存两处」（未跟踪证据 `docs/acceptance/evidence/repair-task-list-final-inventory-2026-12-12.md:55`）。

### 2.2 P1（必修）

| ID | 维度 | 严重度 | 位置 | 证据 | 影响 | 修复方向 | 验证方式 | 复核 |
|---|---|---|---|---|---|---|---|---|
| F-05 | 鲁棒性 | P1 | `crates/utiny-stdlib/src/c11_stdlib/is_unsupported_host_c_header_fn.rs:62-85`（`<unistd.h>` 在 `:70-73`）；`tests/v03_m4_virtual_stdlib.rs:264-273` | **未提交引入**。`docs/specs/SPEC-LINK-001.md:25`（AC-LINK-05）要求宿主 OS 标准库函数显式返回 `E-UNSUPPORTED-FEATURE`。新增 6 个 POSIX 虚拟头（`<sys/time.h>`、`<sys/types.h>`、`<unistd.h>`、`<sys/random.h>`、`<fcntl.h>`、`<errno.h>`）。`#include <unistd.h>`：HEAD `E-UNSUPPORTED-FEATURE` exit 1，快照 exit 0；调用 `getpid()` 得链接期 `E-LINK-UNRESOLVED-SYMBOL`。已提交测试断言被拒，全量测试 1 个失败。docs 里对这批头零记录 | 规格承诺、测试与实现三者不一致；未实现的宿主函数要到链接期才报错，agent 无法闭环 | 裁决 3：保留声明头并补专项码（见 4.1） | `cargo test --locked --workspace --test v03_m4_virtual_stdlib` | V2 成立 |
| F-06 | 鲁棒性 | P1 | `tests/cpp_anon_agg.rs:22:17`；`crates/utiny-frontend-cpp/src/parser/parse_class_decl.rs:22` | **未提交引入**。规则 R7。`cpp_anon_agg` 5 个测试失败（`reference_member_aggregate_init`、`anon_aggregate_trailing_declarator`、`named_struct_ref_member_method`、`named_aggregate_trailing_declarator`、`anon_aggregate_operator_call`），clippy exit 101。根因：parser 造出合成名 `format!("__anon_class_{start}")`，sema 没有注册，`check` 报 `E-CPP-BIND undeclared type name '__anon_class_14'`。红态已在 `docs/acceptance/evidence/c-expat-rescan-and-nseries-2026-12-12.md:80` 登记为验收哨兵，红态日志在仓库外 `/tmp/red_cppanon.log` | 提交前 R7 命令区无法通过 | 裁决 4：修完再整树提交。先删未用导入，完成匿名聚合的 sema 注册 | `cargo test --locked --workspace --all-targets` 与 `cargo clippy --locked --workspace --all-targets -- -D warnings` 全绿 | V4 成立 |
| F-07 | 鲁棒性 | P1 | `crates/utiny-frontend-c/src/c11/parse_struct_specifier_fn/`（无深度守卫）；对照 `crates/utiny-frontend-c/src/c11/body/parse_block.rs:5`、`parse_expr.rs:11` | **HEAD 既有**。`docs/specs/SPEC-FEEDBACK-001.md:37-40`（FB-03）点名 C11 输入不得栈溢出。嵌套 n 层的 `struct S0{int x; struct S1{…}}`：n ≤ 400 得 `E-C11-SYNTAX` exit 1；n ≥ 450 得 exit 134 `stack overflow, aborting`。两版二进制在 100/200/300/350/400/450/500/1000/2000 九档行为一致 | 病态输入让整个编译进程崩溃而不是给诊断 | 给 struct/declarator 递归加 `DepthGuard` | 同探针应得深度诊断、exit 1 | V17 成立（阈值由 2000 修正为约 450） |
| F-08 | 鲁棒性 | P1 | `crates/utiny-frontend-python/src/parser/parse_atom.rs:78`；`crates/utiny-frontend-python/src/parser/max_parse_depth.rs:5`（96）、`:186`；`crates/utiny-frontend-rust/src/parser/max_parse_depth.rs:5` | **HEAD 既有**。宪法 C4。1 万层括号表达式在 Python 与 Rust 前端都是 exit 134 栈溢出；n ≤ 1000 被护栏接住（`E-PY-SYNTAX maximum expression nesting depth exceeded`），约 2000 起崩溃在护栏之外的第二条递归。同深度 Go 不崩，只报 `E-GO1-SYNTAX` | agent 生成的深嵌套代码直接杀死编译器进程 | 把 `DepthGuard` 贯穿 `parse_atom`、`parse_expr_bp` 与块表达式路径 | 重跑 `sb/s1/probes/deep/{py,rs}`，应 exit 1 带诊断 | V5 成立 |
| F-09 | AI 友好 | P1 | `llms-full.txt:183`、`:195`、`:205`；`tests/llms_txt_sync.rs:152-186` | **HEAD 既有**。混编清单示例用 `profile` 键，照抄实跑得 `E-MANIFEST-DECODE … unknown field 'profile', expected one of 'language_profile','target','files'`，exit 2。改回 v1 键后得 `E-TARGET-UNSUPPORTED: unsupported execution target: native`（`crates/utiny-core/src/project/project_input.rs:223-232`）。改成 v2 平铺 `files` 后 `.go` 被按 C11 解析，得 `E-C11-SYNTAX … calc.go:1:1`。真实形态是 manifest v2 + 每模块 `language_profile`（`tests/abi_mixed_go_c.rs:96`；`crates/utiny-core/src/workspace/manifest_v2.rs:73-84`）。同步测试不执行文档里的清单样例 | 下游 agent 照源文档写混编清单必然失败 | 示例改为 v2 modules 形态；让 `llms_txt_sync.rs` 真实执行文档样例 | `cargo test --locked --workspace --test llms_txt_sync`（加样例执行断言，红→绿） | V10 成立 |
| F-10 | 鲁棒性 | P1 | `crates/utiny-cli/src/check_build.rs:212`、`:224`、`:180-198` | **HEAD 既有**。`docs/specs/SPEC-NATIVE-001.md:87` 已登记 `E-NATIVE-EMIT-UNSUPPORTED`。VM 目标下 `--emit` 的 exe、obj、staticlib、cdylib、llvm-ir、c11 六种形态与 `--backend` 被静默忽略：exit 0，写出与 `.utir` 同摘要（`0ddc5589…`）的 JSON IR。丢弃点：`:212` 只在 `native.is_native() && native.emit != "utir"` 时走 native，否则 `:224` 调 `build_project_artifact` 时不带 emit/backend。同函数 `:180-198` 对另一种情形是硬拒绝，注释还写着 "rejected instead of being silently dropped"。`build --help` 与 `llms-full.txt:46-56` 把 `[--target native]` 标成可选；`llms.txt:16` 的注释称 "compile to a native binary"，实产 `.utir` | 用户请求原生产物却拿到 IR，没有任何提示；agent 以为已链接 | VM 目标收到原生专属 `--emit`/`--backend` 时报 `E-NATIVE-EMIT-UNSUPPORTED` | 探针 `utiny build --emit exe`（VM 目标）应 exit 非零；`tests/native_m4_cli_target.rs`、`tests/native_m3e_emit_forms.rs` 增非 native 用例 | V13 成立 |

**F-05 说明**：虚拟头自带注释 "Declarations only: runtime bindings are supplied by the host toolchain layer."（`<sys/time.h>` 条目）。宿主符号在 native 目标下能否链接成功**未实跑**，记 `UNKNOWN`。C++ 侧同名拒绝表没有同步（F-44）。

**F-08 说明**：FB-03 的字面只点名 C11、Go1、MiniLang，所以 Python/Rust 这一条不构成规格字面违反，违反的是宪法 C4 的确定性。C11 的括号与块嵌套另有护栏（`parse_block.rs:5`、`parse_expr.rs:11`），1 万层有界。

### 2.3 P2（应修）

| ID | 维度 | 严重度 | 位置 | 证据 | 影响 | 修复方向 | 验证方式 | 复核 |
|---|---|---|---|---|---|---|---|---|
| F-11 | 演进遗留 | P2 | `crates/utiny-ir/src/v2/inst.rs`（733 行；HEAD 728）；`tests/crate_file_oversize/mod.rs:17-25`；`docs/INSTANCE.md:62` | **HEAD 既有**（首次增长 716→728 已在 HEAD）。宪法 C8.8(3)、R6。豁免上限 716→728→729→733，INSTANCE 仍写「703 行……只可变短」。登记理由是 `InstructionV2` 不可拆，但 19 个非枚举顶层项共 328 行可移出，表内 "the other 22 items move out (T12)" 实际 0 项移出 | 300 行棘轮对唯一豁免失效，增长先例与登记理由不符 | 裁决 6：执行已批准的 T12 拆分，同步 `docs/INSTANCE.md:62` | `cargo test --locked --workspace --test crate_file_layout` | V3 部分成立（由 P1 降 P2：每次抬限有日期留痕，不阻断门禁） |
| F-12 | AI 友好 | P2 | `crates/utiny-frontend-c/src/c11/body/lower_binary/pointer_ops.rs:43-67` | **未提交引入**。`int a[4]={1,2,3,4}; int *q = 2 + a; return q[1];`：HEAD 报 `error[E-TYPE-PTR-ARITH] … --> main.c:3:14` 并带 `suppressed 1 cascade error(s)`；快照报 `error[E-IR-TYPE]: operand has the wrong type`，`spans:[]`，`stage:"project_input"`，help 为 "rebuild the program with a matching IR v2 compiler"。反向 `a + 2` 在快照上 `check` exit 0、`run` 得 3。`2 + a` 形态零测试覆盖 | 新增分支产出非法 IR；校验器拦住了（响亮、无错值），但诊断从带 span 退化为无 span 加误导 help | 修正 lowering 的栈序或槽类型；IR 校验错误带源 span；补 `2 + a` 用例 | 同探针应降低为 `a + 2` 或给带 span 的 `E-TYPE-*` | V16 成立；用户确认 P2 |
| F-13 | AI 友好 | P2 | `acceptance/lang-fixtures/cpp-nlohmann`（47 个已跟踪文件）、`cpp-fmt`（20 个已跟踪文件） | **未提交改动暴露**。nlohmann：HEAD 1 条 `E-PP-INCLUDE-NOT-FOUND: header not found: iosfwd @ json.hpp:25:18`，与 `docs/acceptance/repair-task-list-2026-12-11.md:106-107` 登记的终态一致；快照 253 条 `E-CPP-SYNTAX`，全部指向不可编辑的虚拟头 `<cstdlib>:1:1`（总 297）。暴露机制是 12 个未跟踪的 cpp20 虚拟头（`crates/utiny-stdlib/resources/cpp20_headers/` 下的 any、cerrno、clocale、experimental_filesystem、filesystem、forward_list、ios、iosfwd、locale、new、system_error、valarray）。fmt：默认 cap 64 条，`--max-errors 1024` 下总 1006 条，首条 `include/fmt/base.h:311:12: error[E-CPP-TEMPLATE-INST] … undeclared type name 'std::enable_if::type'`，help 让用户查拼写；`docs/acceptance/evidence/c-expat-rescan-and-nseries-2026-12-12.md:84` 已登记「语义车道另立项」 | 已登记的「1 条可行动错误」终态被在途改动恶化成 253 条不可行动错误 | 在虚拟头解析墙闭合前不提交这批头，或让 `<cstdlib>` 残差给出可行动诊断 | nlohmann `check` 回到不超过 HEAD 的可行动诊断数 | V18 成立；用户确认 P2 |
| F-14 | AI 友好 | P2 | `crates/utiny-frontend-rust/src/macro_expand/max_macro_depth.rs:109`（`is_builtin_macro`）、`:118-122` | **HEAD 既有**。`docs/specs/SPEC-RUST-001.md:22`（AC-RUST-02）的内置宏白名单不含 `compile_error!`。探针 rust-anyhow：`src/lib.rs:246 expected item, found 'compile_error'`，整包 exit 1。探针 rust-serde：64 条 `E-RUST-SYNTAX`，首条 `src/de/impls.rs:1736 expected expression, found '<'`，病灶是 `parse_ip_impl!(net::Ipv4Addr, "IPv4 address", 4);` | 真实 crate 在第一步 parse 就失败，agent 进不了修复循环 | 支持 `compile_error!` 与带 `<` 实参的宏调用；或给 `E-RUST-UNSUPPORTED` 明示「该宏调用 item 未支持」 | `cargo test --locked --workspace --test rust2024_frontend` 加用例；重跑两个探针 | V6 部分成立（普通 item 级声明宏实测可用；serde 探针未复核） |
| F-15 | AI 友好 | P2 | `crates/utiny-frontend-python/src/checker/check_expr.rs:233` | **HEAD 既有**。`docs/specs/SPEC-PY-001.md:30`（AC-PY-07）。带标注 `p: P` 时 `p.dsit()` 零诊断，运行期才得 `E-VM-UNCAUGHT-EXCEPTION AttributeError`。同文件里未定义名、类型不匹配、实参个数都正常报错 | 拼错的属性名延迟到运行期才暴露 | checker 对带标注的 `expr.attr` 按类方法表校验，接 `find_similar_name` | `tests/py3_frontend.rs` 增用例；重跑 `sb/fegpr/probes/dq-py2` | V7 部分成立（无标注不查是设计） |
| F-16 | 鲁棒性 | P2 | `crates/utiny-frontend-cpreproc/src/expand_text.rs:133-155` | **未提交引入**。规则 R2。`#define A B` + `#define B(x) ((x)+1)` + `A(2)`：快照 `check` exit 0、`run` 得 3；HEAD 报 `error[E-C11-DECLARATION]: function B is not declared`。全仓没有 `define A B` 型测试；`tests/cpp_residual_parse_fixes.rs` 的 14 个测试只覆盖 `_Pragma` 行形式 | hide-set 与 worklist 重写是最微妙的改动，没有回归网 | 补重扫描的正反用例（互递归宏、`A` 后无实参） | `cargo test --locked --workspace --test cpp_residual_parse_fixes` | V8 部分成立（证据文档有 N-19 红绿留痕，但缺仓库内回归测试） |
| F-17 | 鲁棒性 | P2 | `crates/utiny-ir/src/v2/vm/cast_helpers.rs:51-77`（`decode_int_to_ptr` 置 `generation: 0`）、`:45-49` | **未提交引入**。全局变量的指针经 ptr→int→ptr 往返后解引用，VM 报 `E-VM-DANGLING-PTR`（生命周期并未结束），native 正常；HEAD 在 build 期以 `E-TYPE-ASSIGN` 拒绝。另：span 的行列与字节偏移不一致 | VM 与 native 语义分裂，错误码指向不存在的悬垂 | 裁决 10：保留代次编码，decode 时保留 generation | 往返探针在 VM 上应正常解引用；`tests/c11_ptr_to_int.rs` 增往返用例 | V9 成立（与 F-01 同批同文件，合并处置） |
| F-18 | AI 友好 | P2 | `docs/quickstart.md:36`、`:38`、`:41` | **HEAD 既有**。宪法 C8.5、R6。实跑文档原命令 `utiny --format json … check` 得 `unknown command or option: --format`，exit 2；`--format` 只有 info/graph 支持，全局只认 `--error-format`（`crates/utiny-cli/src/command_line.rs:204-247`）。第 38 行描述的是 C8.5 已剥离的单响应信封；现实现是 stderr NDJSON 加 stdout 纯文本 `snapshot_id` | agent 按快速入门第一条可解析命令即失败 | 改为 `utiny --error-format json check …`，如实描述两个流的分工 | 从 quickstart 逐条复制命令实跑，全部 exit 0 | V11 部分成立（其余命令实跑通过，仅此一条失败） |
| F-19 | 鲁棒性 | P2 | `crates/utiny-cli/src/query_commands.rs:84`、`:67-75` | **HEAD 既有**。`utiny query symbols --naem helper --manifest project.json` 静默忽略拼错的 flag，exit 0，输出与全量逐字节相同；其余子命令都报 `unknown argument`。`--jobs` 用裸 `parse::<usize>`，没有 check/build 的 0..=32 上限 | agent 拼错 `--name` 却得到貌似成功的答案 | 未知 flag 报用法错误；`--jobs` 复用 `parse_jobs` | `cargo test --locked --workspace --test query_cli` | V12 成立 |
| F-20 | AI 友好 | P2 | `crates/utiny-frontend-cpreproc/src/pp_expr_parser.rs:261`（HEAD :258）；经 `crates/utiny-frontend-c/src/c11/mod.rs:17` 全量引用 | **HEAD 既有**。c11/0.3 下 `int x = 1 2;` 的 help 是 "check the C11 source against c11/0.2 rules"；`#define BAD(x) x +` 同文；c23/0.4 profile 同文。fec 的 12 例 C 探针里 9 例是这一句 | 高频错误指引引用了不匹配的 profile 版本 | 按 profile 注入 help | c11/0.3 探针的 help 应含 0.3 | V19 成立 |
| F-21 | 可读性 | P2 | `crates/utiny-cli/src/subcommand_help_fn.rs:5`、`:8`；对照 `crates/utiny-cli/src/check_build.rs:105-167` | **HEAD 既有**。`utiny check --help` 列出 `[--profile PROFILE] [--target native] [--target-triple TRIPLE]`；实跑 `utiny check --manifest project.json --profile c11/0.3` 得 `unknown argument: --profile`，exit 2。`llms_txt_sync` 的 flag⊆help 检查放行 | agent 依 help 构造的命令被拒 | 裁决 9：按 help 接线（先补规格依据） | `cargo test --locked --workspace --test compiler_cli` 增断言 | — |
| F-22 | AI 友好 | P2 | `crates/utiny-cli/src/command_line.rs:48-69`；`docs/quickstart.md:36`；`llms-full.txt` | **HEAD 既有**。退出码契约零文档（`llms-full.txt` 里 grep `exit` 为空）。实测：用法错 2、清单错 2、编译错 1、仅警告 0、`explain` 未知码 1、Io 1 | agent 无法据退出码区分「要改代码（1）」与「命令本身错了（2）」 | 在 `llms-full.txt` 补退出码表并纳入同步校验 | `cargo test --locked --workspace --test llms_txt_sync` | — |
| F-23 | AI 友好 | P2 | `crates/utiny-core/src/diagnostic/suggestion.rs`；13 个跨语言探针 | **HEAD 既有**。宪法 C10.2。10 条 error 级诊断只有 2 条填了 expected/actual；suggestion 13/13 为 null；C 前端 12 类错误 0/12 有 suggestion。同构的隐式收窄：c11 `W-C11-IMPLICIT-NARROWING` 填 `int/double`，cpp20 `W-CPP-IMPLICIT-NARROWING` 不填。`conut()` 拼错没有 did-you-mean。`E-CPP-BIND`、`E-PY-BIND` 的 stage 标 `type_check`，go1 标 `bind` | cpp/go/py 的类型与实参错误拿不到机器可比对的 expected/actual | 按 c11/rust 的标准补齐；绑定错误接 `find_similar_name` | `cargo test --locked --workspace --test m3_feedback_quality_audit` 增跨语言填充矩阵 | — |
| F-24 | 演进遗留 | P2 | `docs/constitution.md:57`（C8.5）；对照 `crates/utiny-cli/src/command_line.rs:271`、`:275` | **HEAD 既有**。C8.5 把 `query`、`impact`、`capabilities`、`project inspect`、`verify`、`suggest-verify` 列为已剥离，现行 CLI 却有 `query`、`info`、`abi`、`explain`。授权链只在任务层：`docs/tasks.md` T22（OPT-09，2026-12-10）与证据 `docs/acceptance/evidence/adr-018-t22-semantic-query-2026-12-10.md`；宪法与 INSTANCE Gate 表都没有修订记录 | 后续审查可能据宪法判 `query` 违宪而回退 | 裁决 7：修订 C8.5，并在 INSTANCE Gate 表补 T22 修订记录 | 宪法 diff 与 INSTANCE Gate 表更新 | — |
| F-25 | 演进遗留 | P2 | `docs/specs/README.md:26`；对照 `docs/INSTANCE.md:19`、`:54`；`docs/specs/SPEC-ABI-001.md:7` | **HEAD 既有**。README 写 SPEC-ABI-001「草案 draft.26 未批准」，INSTANCE 与规格头写「活规格 draft.27 M0 已批准 2026-12-09」。规格头链接的「INSTANCE.md 四十一节」已不存在 | 规格状态真相源分裂 | 对齐 README 与规格头，修正失效的节引用 | 重读三处文本 | — |
| F-26 | 演进遗留 | P2 | `docs/INSTANCE.md:24` | **HEAD 既有**。记分支 `refactor/driver-process-launcher`（实际 `main`）；测试基线 143 块 / 892 通过（HEAD 实测 155 / 1004） | 基线数字不可用于对照 | 更新为实测值 | 与 R7 输出核对 | — |
| F-27 | 可维护性 | P2 | `docs/validators/validation-matrix.md:14`、`:22`、`:34` | **HEAD 既有**。R6。矩阵 M3 命令对 9 份规格失败（SPEC-ABI/CPP/GRAPH/LINK/MOD/NATIVE/PY/RUST/STD），因为现规格用「## 2. EARS 验收需求」式标题（`docs/specs/SPEC-CPP-001.md:21`）。SP1 的 `sed -n '129p' ../INSTANCE.md` 空输出，INSTANCE 现仅 72 行。第 22 行称覆盖率、Compiler oracle、Hooks、CI 仍未完成，与现状矛盾。已实跑 M3，输出 9 条 FAIL | AGENTS.md 指定的现行验证矩阵本身不可用 | 按现行标题与行号重写 M3/SP1；删除或归档「当前事实」段 | 重跑矩阵 M3/SP1 应全过 | — |
| F-28 | 可维护性 | P2 | `scripts/posttool-rust-gate.py:27`、`:70` | **HEAD 既有**。宪法 C8.8 配套。钩子读 `tests/crate_file_layout.rs` 找豁免表，表实际在 `tests/crate_file_oversize/mod.rs:17`。已实跑钩子：对 `inst.rs` 注入探针得 exit 2 "733 lines exceeds the 300-line ratchet (unregistered, default ratchet)"，并指引改错文件。docstring 称 "Scope: crates/*/src 与根 src only"，实际还覆盖 tools 与 acceptance | agent 编辑唯一豁免文件必被拦，与 R7「禁止绕过 Hooks」冲突 | 裁决 13：读正确的豁免表，同步 docstring | 对 `inst.rs` 重放同一 stdin 探针应 exit 0；`python3 scripts/test_posttool_rust_gate.py` | — |
| F-29 | 鲁棒性 | P2 | `scripts/pretool-protect.py:71-75`；`.claude/settings.json:12`、`:22` | **HEAD 既有**。R5。`--protected Cargo.toml` 只匹配根清单，`crates/*/Cargo.toml`、`tools/utiny-mcp/Cargo.toml`、`acceptance/harness/Cargo.toml` 都不匹配；Bash 载荷走 `:58-63` 早退。`scripts/test_pretool_protect.py:31-34` 只测根清单。**未实跑**（代码路径核读） | 子 crate 清单可被静默修改 | 裁决 13：`--protected` 改为覆盖成员清单与 `Cargo.lock`；Bash 分支拦写 `Cargo.*` 的命令；另按裁决 18 在 CI 补等价门 | 对 `crates/utiny-core/Cargo.toml` 的注入探针应 exit 2；补 py 测试 | — |
| F-30 | 鲁棒性 | P2 | `.github/workflows/ci.yml:66-67`；`tests/native_p51g_wasm_link.rs:231`、`:253`、`:278`、`:301`；`tests/native_p51h_wasm_abi_interop.rs:394-395` | **HEAD 既有**。wasm32 CI 门没有安装 wasm-ld 的步骤；缺 wasm-ld 时 p51g 的 4 个 wasm-link 测试与 node 测试 `eprintln!("skip…")` 后 `return`，静默通过。静态证据，本机缺 wasm-ld（全测里的 1 个 ignored 是另一处） | 「wasm32 native gates」没有失败风险，门空转 | CI 增加 wasm-ld 安装步，或把 skip 做成显式标记 | 在装有 wasm-ld 的环境跑 `cargo test --locked --workspace --test native_p51g_wasm_link`，确认非 skip | — |
| F-31 | 可维护性 | P2 | `AGENTS.md` R8；`.github/workflows/ci.yml:51-52`；`docs/agents-recall.md:16` | **HEAD 既有**。R8 称四道门，命令只列 `compiler_oracle`、`rustc_diagnostics_parity`、`frontend_spi_contract` 三套；CI 的 R8 步跑 4 个 target，多出的 `pure_compiler_cli_contract` 不属四道门。`grep -n 'incremental_parity' .github/workflows/ci.yml AGENTS.md` 零命中；`tests/incremental_parity.rs` 只被通用 Tests 步覆盖 | Incremental/Parallel Parity 门没有专属命令与 CI 步 | R8 命令补 `--test incremental_parity --test v03_m5_parallel_incremental`，CI 同步 | 同一 grep 应有命中 | — |
| F-32 | 可维护性 | P2 | `tests/` | **HEAD 既有**。`grep -rl 'std::env::temp_dir()' tests/*.rs` 得 91 个文件；`grep -rlE '^struct Temp[A-Za-z]*'` 得 84 个；复用 `tests/common` 的只有 22 个。新文件 `cpp_anon_agg.rs` 又复制了一遍（45 行） | 每个新测试都在重写 harness | 提炼 `tests/common/cli_harness.rs`，分批迁移 | 迁移后 `cargo test --locked --workspace --all-targets` | — |
| F-33 | 可维护性 | P2 | `tests/c11_fn_type_typedef.rs`、`c11_offsetof.rs`、`c11_ptr_to_int.rs`、`c11_sizeof_expr_const.rs`、`c11_ternary_array_decay.rs` | **仅未提交新文件**。R2。五个新测试文件没有 `TEST-*` ID；绿态由未跟踪证据 `docs/acceptance/evidence/repair-task-list-final-inventory-2026-12-12.md:50-52` 记录，红态输出在仓库外 `/tmp/utiny-evidence/*`。存量抽查的 `abi_boundary.rs`、`cache.rs`、`diagnostic.rs`、`backend_c11_emit.rs` 也没有 ID | 测试与需求的追溯链断裂，红态留痕不持久 | 补 `TEST-C11-*` ID，红绿输出入库 | `grep -c 'TEST-' tests/c11_*.rs` 非零 | — |
| F-34 | 可维护性 | P2 | `crates/utiny-ir/src/v2/verify/helpers.rs:125`（`CastMode::IntToPtr`）、`:144`（`CastMode::StrToPtr`） | **仅未提交新文件相关**。R2。`grep -rn 'StrToPtr' tests/` 只命中豁免表注释；`grep -rln 'char \*s = "'` 在 tests 为空。E-IR-CAST 负例全库只有 `tests/m1_scalars.rs:575` 与 `tests/v04_diagnostics_unit.rs:362`，都不涉新分支 | 新增的校验逻辑没有回归防线；F-01 证明这类重构会无声破坏 | 补 `char *s = "…"` 端到端测试与类型组合负例 | 新增测试加 `cargo test --locked --workspace --all-targets` | — |
| F-35 | 可维护性 | P2 | `crates/utiny-ir/src/v2/vm/`（`step_numeric.rs` 39 处、`step_slice.rs` 38、`step_ptr.rs` 38、`step_values.rs` 37、`step_enum_dyn.rs` 32、`numeric_complex.rs` 28、`step_rc.rs` 25） | **HEAD 既有**。全 crate 统计 `unreachable` 204、`expect` 258、`unwrap` 13。校验器/VM 契约靠 `unreachable!` 维持，没有任何跨测一致性校验；F-01 就是契约被重构破坏的实例 | 契约分歧退化为 exit 101，而不是 `--explain` 可消费的错误码 | 先修 F-01；再为 `eval_cast` 这类派发点把 `unreachable` 换成诊断 | 构造校验器通过、VM 缺臂的最小 IR，观察退出码 | — |
| F-36 | AI 友好 | P2 | `crates/utiny-frontend-rust/src/sema/mark_place_mutated.rs:214` | **HEAD 既有**。Rust 重复函数定义被静默接受，同时对其中一个误报 `W-RUST-DEAD-CODE`；Python 重复 `def` 也不报 | 重名错误被掩盖成死代码警告 | 重复项报 `E-RUST-DUPLICATE` 一类的绑定错误 | `cargo test --locked --workspace --test rust2024_frontend` | — |
| F-37 | 可观测性 | P2 | `crates/utiny-frontend-go/src/go1/tokenize_fn.rs:235` | **HEAD 既有**。`var x int = "hello"` 与 `add("a",1)` 报 `E-CHECK-CONST-OVERFLOW constant cannot be represented as int`，而不是 `E-TYPE-ASSIGN`（变量赋值路径报得对）。8 条诊断里 6 条的 help 是 "check the Go source against go1/0.2 rules"，而 profile 是 go1/0.3。未知函数没有拼写建议 | agent 看到溢出提示会去改数值 | 字面量类型不匹配走 `E-TYPE-ASSIGN`；按 profile 生成 help；未知函数接 `find_similar_name` | `cargo test --locked --workspace --test v04_diagnostics_unit` 加用例 | — |
| F-38 | AI 友好 | P2 | `crates/utiny-frontend-python/src/parser/parse_simple_stmt.rs`（无 `match` 分支） | **HEAD 既有**。Python `match` 语句没有专用诊断：6 条误导性语法错，外加假的 `W-PY-UNREACHABLE` 和 "name match is not defined" | agent 被引向不存在的名字 | parser 接 `match`，或给一条 `E-PY-UNSUPPORTED` | `tests/py3_frontend.rs` 增用例 | — |
| F-39 | AI 友好 | P2 | `crates/utiny-frontend-rust/src/sema/try_builtin_method*`；`borrowck/` | **HEAD 既有**。闭包作 `Fn` 泛型实参、泛型形参不可调用两种情形，提示都是「trait bound 不满足」，与真实原因无关 | agent 按提示改 trait bound 无效 | 两种情形给专项诊断 | `cargo test --locked --workspace --test rust2024_frontend` | — |
| F-40 | 可观测性 | P2 | `crates/utiny-driver/src/artifact_io/publish_build_fn.rs:40` | **HEAD 既有**。改坏源码后重建 exit 1，同名旧产物（16840 字节二进制）仍在 `--out` 路径，没有任何提示 | agent 可能运行或发布上一次的产物 | 裁决 11：失败时发诊断点名旧产物路径并说明「未更新」，不动文件系统 | 探针重跑应出现该诊断；`cargo test --locked --workspace --test compiler_cli` | — |
| F-41 | 鲁棒性 | P2 | `crates/utiny-backend/src/driver/process.rs:94-118` | **HEAD 既有**。`clang`/`cc`/`ld` 子进程没有超时。**未实跑**（代码证据） | 卡住的工具链会挂死编译进程 | 加超时并给 `E-NATIVE-TOOLCHAIN-TIMEOUT` 一类的稳定错误码 | **未实跑** | — |
| F-42 | 可扩展性 | P2 | `crates/utiny-frontends/src/registry.rs:97-110`；`tests/llms_txt_sync.rs:117-119`；`crates/utiny-cli/tests/compiler_cli.rs:329`；`tests/frontend_crate_layout.rs:93-106`；`llms.txt:33` | **HEAD 既有**。新增一门语言有 14 处必改点，其中 3 处把 profile 数硬编码为 12（`profiles.len()==12`、`== 12`、文本「12」）。CI 不需要改 | 第 13 门语言必然在 3 处计数断言上失败 | 计数断言改为与 `registry.profiles()` 对账 | `cargo test --locked --workspace --test llms_txt_sync --test frontend_crate_layout` | — |
| F-43 | 可维护性 | P2 | `crates/utiny-frontend-c/src/c11/body/parse_expr.rs:5-16`（自有 `MAX_PARSE_DEPTH=48`） | **HEAD 既有**。C 前端手写深度与恢复预算，绕过 `frontends-common` 的 `DepthGuard`/`RecoveryBudget`；go、rust、python、minilang 都用公共实现。`tests/frontend_crate_layout.rs:33-39` 的白名单没有给 frontend-c 这个依赖。**未实跑** | 同一防护两套实现，深度语义各自为政 | 白名单加 `frontends-common` 并迁移 `DepthGuard` | `cargo test --locked --workspace --test frontend_crate_layout` 加 c11 测试 | — |
| F-44 | 可维护性 | P2 | `crates/utiny-stdlib/src/cpp20_stdlib/virtual_cpp20_headers_fn.rs:176-184`；对照 `crates/utiny-stdlib/src/cpp20_stdlib/is_unsupported_host_cpp_header_fn.rs:27` | **未提交涉及**。`<filesystem>` 被注册为虚拟头，同 crate 的拒绝表仍列着它：`#include <filesystem>` 得 `E-CPP-UNSUPPORTED`，注册成了死代码；`#include <experimental/filesystem>` 通过。C 侧把 POSIX 头移出拒绝表，C++ 侧同名列表未同步。涉及 `docs/specs/SPEC-CPP-001.md` §4 | 注册表与拒绝表自相矛盾 | 裁决 21：删除 `<filesystem>` 的注册；另把「声明头」与「拒绝头」合成单一真源，C/C++ 同步 | 重放探针 | — |
| F-45 | AI 友好 | P2 | `crates/utiny-stdlib/resources/c11_headers/stdlib.h:11-12`（`strtoul`、`getenv` 新声明；快照 12 行，HEAD 10 行） | **未提交引入**。声明了却不能调：`read()` 得链接期 `E-LINK-UNRESOLVED-SYMBOL`，help 是泛化的 "provide a module or library…"；`std::valarray<int> v(3)` 得 `E-IR-TYPE`，`spans:[]`，help 指向 IR 版本不匹配；`any_cast` 得 `E-CPP-BIND`。虚拟头内声明符号的链接错误，主 span 指向不存在的 `main.c:8:1`（文件只有 7 行，字节 410–416 越界）；普通 extern 则正确指向声明处 `main.c:1:12` | include 成功把问题推到链接期或 IR 期，最坏时 agent 被引向重装工具链 | 桩头在绑定层报带定位的 `E-CPP-BIND`；VM 不可用符号用专项错误码（与裁决 3 同向） | 重放探针，断言错误码与 span | — |
| F-46 | 演进遗留 | P2 | `crates/utiny-driver/src/diagnostics/api.rs:53`；`crates/utiny-driver/src/diagnostics/support.rs:4-26`；`crates/utiny-driver/src/diagnostics/strict_checks.rs:20-209` | **HEAD 既有**（`imports.rs` 新增的 GO1 规则为未提交）。宪法 C8.6(2)。driver 里有 1 处行为分支 `allow_builtin_type_assign = profile != Some("go1/0.2")`，另有按 profile 手工维护的家族 explain 表与 strict 表；py3、cpp20、rust2024 走 SPI 的 `explain_rules()`，合规 | 新 profile 不进表就静默缺 explain/strict 规则，没有对账测试 | 裁决 12：分支下沉到 go1 前端，表由 `explain_rules()` 提供 | `cargo test --locked --workspace --test rustc_diagnostics_parity` 加 driver 单测 | — |
| F-47 | 鲁棒性 | P2 | `crates/utiny-frontend-c/src/c11/body/lower_logical.rs:92-100` | **未提交涉及，问题既有**。三元表达式里的 null 常量打字已统一，转换层缺 int0→ptr，仍然报错 | 合法的指针三元表达式被拒 | 补 int0→ptr 转换 | 补用例 | — |
| F-48 | 鲁棒性 | P2 | `crates/utiny-frontend-c/src/c11/parse_declaration_attribute_fn.rs:26-27` | **未提交涉及，问题既有**。`struct __attribute__((packed)) S` 被报成 "recursive struct __attribute__"；属性内容被自认「跳过不解释」地接受后丢弃。该位置当前会报错，所以还没有走到静默改变布局的路径 | 误报挡住合法写法；若放开则 packed 被静默丢弃 | 裁决 14：影响布局的属性（`packed`、`aligned`）报 `E-UNSUPPORTED-FEATURE`；修正递归误报 | 两种写法的探针 | — |
| F-49 | 可观测性 | P2 | `llms-full.txt:142-144`；`crates/utiny-cli/src/render/error_format.rs:66-88` | **HEAD 既有**。实测：编译诊断走 stderr（与 rustc 一致，`tests/rustc_diagnostics_parity.rs:261` 断言失败时 stdout 为空）；用法错误 `E-CLI-USAGE` 走 stdout；成功时 stdout 是纯文本 `snapshot_id`。`llms-full.txt:142-144` 写的是「用法错误 JSON 在 stderr」 | agent 按文档读错流 | 修正文档；或统一用法错误也走 stderr | `cargo test --locked --workspace --test llms_txt_sync` | — |
| F-50 | 鲁棒性 | P2 | `scripts/self-check.sh`（35 行；`:29`、`:33`） | **HEAD 既有**。R7 的验证命令是 `bash scripts/self-check.sh`。脚本在文件存在性检查之后只跑 `cargo test --locked --workspace --test schema_self_check`（`:29`）和 `--test llms_txt_sync`（`:33`），然后 `echo "PASS: self-check"`。已实跑：快照同树全量测试 8 个失败、clippy exit 101，self-check 仍 exit 0 输出 PASS | 「self-check PASS」会被误读为全套通过 | 裁决 13：定为门禁，纳入全量测试与 clippy | 在有失败测试的树上跑 `bash scripts/self-check.sh` 应非零 | — |

### 2.4 P3（建议）

| ID | 维度 | 严重度 | 位置 | 证据 | 影响 | 修复方向 | 验证方式 | 复核 |
|---|---|---|---|---|---|---|---|---|
| F-51 | 可观测性 | P3 | `crates/utiny-ir/src/v2/vm/explore.rs:118` | **HEAD 既有**。`Err(_) => report.completed += 1`，除死锁与预算外的一切诊断（如 `E-VM-FLOAT-TO-INT` fault）都计入 completed。**未实跑** | `--explore-concurrency` 的 completed 统计高估 | 单列 faulted 计数 | 构造含 fault 的并发程序跑 explore（未实跑） | — |
| F-52 | 鲁棒性 | P3 | `crates/utiny-ir/src/v2/vm/cast_helpers.rs:45-49` | **未提交引入**。PtrToInt 平铺编码 `alloc_id.wrapping_shl(40)` 只保留 alloc_id 低 24 位，≥ 2²⁴ 次分配时两个对象映射到同一整数。**未实跑** | 长跑程序里 `(unsigned long)p` 的比较语义与 native 分裂 | 改用 64 位混合编码，或断言 alloc_id 上界 | VM/native PtrToInt 不变量对比测试（未实跑） | — |
| F-53 | 可维护性 | P3 | `crates/utiny-frontend-python/src/checker/check_project_fn.rs:232-233` | **未提交引入**。FunctionDef 分支对同一体重复调用 `scan_stmt_imports` 两次；实跑 `py-dupcheck` 确认靠 `DiagnosticBag` 去重（`crates/utiny-core/src/diagnostic_bag.rs:207-219`）后每条只出现一次 | 死功与复制粘贴痕迹 | 删第二行 | `cargo test --locked --workspace --test py3_frontend` | — |
| F-54 | 鲁棒性 | P3 | `crates/utiny-frontend-rust/src/borrowck/` | **HEAD 既有**。同函数已有类型错误时，borrow 冲突被级联抑制，agent 看不到第二处冲突的范围 | 多一轮往返 | 放宽这类抑制 | `tests/rust2024_frontend.rs` 类用例 | — |
| F-55 | 演进遗留 | P3 | Go 单模块清单路径 | **HEAD 既有**。多包 Go 项目用单模块清单得到 77 条错位的 `E-GO1-PACKAGE`（"directory contains conflicting package names"） | agent 无法从 77 条里定位清单建模问题 | 首条诊断指向清单与包结构 | 多包清单探针（多模块清单路径未验证） | — |
| F-56 | 演进遗留 | P3 | `tests/lir_p2_1b_slice.rs:191` | **HEAD 既有**。`#[ignore = "cpp20 std::vector also needs MakeClosure lowering (P2.2)"]` 的理由已过期：同一 std::vector 程序经 CLI 实跑 build/run 均通过。同时 RAII 析构缺口没有任何诊断 | 过期 ignore 遮住真实缺口 | 裁决 22：立项实现析构的 lowering；实现后删除过期的 ignore | 实现后取消 ignore，该测试应通过 | — |
| F-57 | 可扩展性 | P3 | `crates/utiny-backend/src/registry.rs:59`、`:97-103`；`crates/utiny-cli/src/run_commands.rs:26-33`；`crates/utiny-cli/src/command_line.rs:39`；`crates/utiny-cli/src/subcommand_help_fn.rs:8`；`llms.txt:37` | **HEAD 既有**。新增一个 backend 需改 6 处，其中 4 处是硬编码 | 登记表易漏 | 后端枚举由注册表导出 | 改后跑 `llms_txt_sync` | — |
| F-58 | 演进遗留 | P3 | `crates/utiny-driver/src/artifact_io/side_table_fn.rs:51-73` | **HEAD 既有**。`.utir` 与 `.lazy` 只按 `__lazy:` 键配对，没有摘要绑定；R4 的重验证兜底。**未实跑** | 错配的副作用表在重验证时才被发现 | 配对时校验摘要 | 构造错配对（未实跑） | — |
| F-59 | 可读性 | P3 | `crates/utiny-frontend-spi/src/spi.rs:166-173` | **HEAD 既有**。`compile_unit`/`compile_project` 的默认体是 `unreachable!()`，模式声明与实现错配只在运行时 panic；`EntityKind` 同时保留两代共 7 个变体。**未实跑** | SPI 误用退化为 panic | 默认体返回 `E-SPI-MODE` 诊断 | `cargo test --locked --workspace --test frontend_spi_contract` | — |
| F-60 | 演进遗留 | P3 | `crates/utiny-frontend-minilang/src/lib.rs:2` | **HEAD 既有**。声称「零修改 driver/cli」，而 driver 里有 minilang 字面量：`crates/utiny-driver/src/diagnostics/strict_checks.rs:20`、`crates/utiny-driver/src/parallel/mixed.rs:194`、`crates/utiny-driver/src/abi_header.rs:37`。**未实跑** | 声明与事实不符 | 改述为「无需修改 SPI 契约；driver 诊断数据表需登记」，或随裁决 12 迁出 | 重读文本 | — |
| F-61 | 鲁棒性 | P3 | `tests/py3_frontend.rs:1375` | **未提交引入**。py3 新增 5 个纯模块（`py_std_codecs`、`contextlib`、`hashlib`、`queue`、`weakref`），测试只断言 import 可解析；`hashlib.update` 抛错路径没有运行期用例；`weakref.ref` 恒等返回，偏差无注释 | 语义偏差无测试也无声明 | 补运行期断言 | `cargo test --locked --workspace --test py3_frontend` | — |
| F-62 | AI 友好 | P3 | `llms-full.txt:110`、`:167-169`；`crates/utiny-core/src/abi.rs`（`[&str; 4]`） | **HEAD 既有**。第 110 行写 "3 target triples"，`utiny info --format json` 实报 4 个；info 的 `emit_forms` 缺 `utir`，而 `--emit utir` 被接受 | 数字型错误源头 | 改 4；补 `utir`；同步测试加计数断言 | `cargo test --locked --workspace --test llms_txt_sync` | — |
| F-63 | 可读性 | P3 | `crates/utiny-cli/src/command_line.rs:28-31`；对照 `crates/utiny-cli/src/subcommand_help_fn.rs:26` | **HEAD 既有**。全局 USAGE 的 query 行列出 `--manifest`、`--root`、`--compile-commands` 三种来源，`query --help` 只列 `[--manifest PATH]`，实际三者都支持（`crates/utiny-cli/src/query_commands.rs:44-58`） | 两个来源在子命令 help 不可见 | 对齐两处文本 | llms 同步测试 | — |
| F-64 | 可观测性 | P3 | `crates/utiny-cli/src/render/json_fn.rs:33-67`；`crates/utiny-cli/src/render/error_format.rs:66-88`；`tests/m3_feedback_quality_audit.rs:156-160` | **HEAD 既有**。`utiny explain N-DIAG-TRUNCATED` exit 1，没有条目；`short` 格式的渲染不接收截断参数，截断时没有任何提示（json 与 json-compact 有 `N-DIAG-TRUNCATED`） | 用 short 的 agent 低估错误总量 | short 追加一行 `note[N-DIAG-TRUNCATED]` | `cargo test --locked --workspace --test rustc_diagnostics_parity` | — |
| F-65 | 演进遗留 | P3 | `docs/tasks.md`（6 处）、`docs/research/unknowns.md`（4 处）、ADR-019（4 处）、ADR-020（4 处）、ADR-021（1 处） | **HEAD 既有**。19 处指向 `docs/INSTANCE.md` 里已不存在的节，INSTANCE 现只有 5 节 | 引用不可达 | 批量改指向归档账本或改写 | `grep -n 'INSTANCE.md' docs/tasks.md` 逐条核对 | — |
| F-66 | 演进遗留 | P3 | `docs/tools-compat.md:9` | **HEAD 既有**。链接 `./CLAUDE.md` 解析到不存在的 `docs/CLAUDE.md`；入口文档相对链接 84 个，坏 1 个 | 死链 | 改为 `../CLAUDE.md` | 链接检查 | — |
| F-67 | 演进遗留 | P3 | `docs/specs/SPEC-CAP-001.md`、`docs/specs/SPEC-SEM-001.md` | **HEAD 既有**。`docs/specs/README.md:35-36` 已标 DEPRECATED，另 4 份已移入 `docs/specs/deprecated/`，这两份仍在活跃目录 | 活跃目录混入废弃规格 | 移入 `deprecated/`（裁决 20） | 目录核对 | — |
| F-68 | 演进遗留 | P3 | `Cargo.toml:53` | **HEAD 既有**。`utiny --version` 输出 0.1.0，INSTANCE 阶段已到 0.8 Phase 5。同版本号也是 F-04 键里没有身份的原因之一 | 版本无法区分构建 | 随 F-04 一并定版本策略 | `utiny --version` | — |
| F-69 | AI 友好 | P3 | `crates/utiny-cli/src/command_line.rs`（全局 USAGE） | **HEAD 既有**。`utiny --help` 的 check 用法块缺 `--profile`、`--target`、`--target-triple`，而 `check --help` 有；清单错误的 spans 为空；`E-PROJECT-MANIFEST` 文案 "not valid JSON or contains unknown fields: missing field `target`" 把缺字段说成未知字段 | 清单错误定位与措辞不准 | 对齐两处 help；清单错误带 span；分开两种文案 | CLI 探针重放 | — |
| F-70 | 演进遗留 | P3 | `crates/utiny-frontend-cpreproc/src/skip_pragma_operator_fn.rs:6-8` | **未提交新增文件**。注释声称覆盖串化形式 `#define P(x) _Pragma(#x)`，现有测试只覆盖裸 `_Pragma("…")` 行（`tests/cpp_residual_parse_fixes.rs:275`） | 注释承诺大于测试 | 补串化形式用例或改注释 | `cargo test --locked --workspace --test cpp_residual_parse_fixes` | — |
| F-71 | 鲁棒性 | P3 | `crates/utiny-frontend-c/src/c11/c11_unit_inlining_fn.rs`（经 `crates/utiny-frontend-c/src/adapters/c11_v2_frontend.rs:169` 引用） | **未核对**。行级识别 `#include "x.c"` 时不看 `#if 0` 与注释，有误判风险。**未实跑** | 被条件排除的 include 可能被内联 | 改为复用 preproc 的 include 集 | 含 `#if 0` 包裹 include 的探针（未实跑） | — |

### 2.5 八维度汇总

| 维度 | 发现 | 汇总 |
|---|---|---|
| 可扩展性 | F-42、F-57 | SPI 适配层清晰；新增语言与后端的登记点分散，有硬编码计数 |
| 可维护性 | F-27、F-28、F-32、F-33、F-34、F-35、F-43、F-44、F-53 | 新拆出的 `*_fn.rs` 带条款引用，质量好；测试脚手架复制多，登记表多处易漂移 |
| 可读性 | F-21、F-59、F-63 | help 与声明文本有多处来源；未发现其他问题 |
| 鲁棒性 | F-01、F-02、F-03、F-04、F-05、F-06、F-07、F-08、F-16、F-17、F-19、F-29、F-30、F-41、F-47、F-48、F-50、F-52、F-54、F-61、F-71 | 4 条 P0 全在此；空文件、二进制垃圾、未闭合指令、include 深度、宏预算等病态输入均有界 |
| 高性能 | 无 | **未评估**（只读约束下没有跑任何基准） |
| 可观测性 | F-37、F-40、F-49、F-51、F-64 | 错误码稳定、`--explain` 覆盖全；退出码、流分工、截断信号的文档与实现有缺口 |
| AI 友好 | F-09、F-12、F-13、F-14、F-15、F-18、F-20、F-22、F-23、F-36、F-38、F-39、F-45、F-62、F-69 | 定位（file:line）准确；help、expected/actual、示例文档是不可行动的主因 |
| 演进遗留与技术债 | F-11、F-24、F-25、F-26、F-46、F-55、F-56、F-58、F-60、F-65、F-66、F-67、F-68、F-70 | 文档与实现漂移集中在 INSTANCE、宪法、规格状态三处 |

### 2.6 清理类清单（只列不删）

「可立即删」须同时满足无引用、无规格承诺、无测试覆盖。只有一项满足。

| 候选 | 位置 | 建议 | 影响面 | 判定依据 | 是否可立即删 |
|---|---|---|---|---|---|
| `scan_stmt_imports` 重复调用 | `crates/utiny-frontend-python/src/checker/check_project_fn.rs:233` | 删除 | 仅本函数；去重后输出不变（F-53 实跑） | 未提交引入的死功；无规格承诺；删除后测试行为一致 | **是**（唯一一项） |
| `scripts/refactor/`（15 个文件） | `scripts/refactor/` | 归档（裁决 19） | 被 `docs/tasks.md:124,230,231,233`（`:233` 是验证命令 `python3 -m unittest discover -s scripts/refactor`）、`docs/design/post-adr-018-ai-optimization-dag.md:88,166,168`、ADR-019 `:82,90,91`、ADR-020 `:78`、`docs/acceptance/evidence/adr-018-t21-semantic-renames-2026-12-10.md:11,13`、路线图 `:105,115,192` 引用；ADR-019/020 把它们登记为「参照工具」；CI 与 hooks 不调用 | 有文档引用，属 ADR 登记的工具 | 否；已裁决归档，执行时留痕 |
| `SPEC-CAP-001.md`、`SPEC-SEM-001.md` | `docs/specs/` 根 | 移入 `docs/specs/deprecated/`（裁决 20） | 与已移走的 4 份对齐 | 规格留痕操作 | 否；已裁决，执行时在 INSTANCE 留记录 |
| `<filesystem>` 虚拟头注册 | `crates/utiny-stdlib/src/cpp20_stdlib/virtual_cpp20_headers_fn.rs:176-180` | 删除注册（裁决 21） | 当前不可达（F-44）；无测试覆盖该注册 | 涉及 `docs/specs/SPEC-CPP-001.md` §4 | 否；已裁决删除注册，执行时留痕 |
| `numeric_cast.rs:209-235` 的不可达分支 | `crates/utiny-ir/src/v2/vm/numeric_cast.rs` | 随 F-01 一并处置 | 仅本文件；无测试覆盖 | 修复方式决定保留哪些分支 | 随修复处理 |
| 过期的 `#[ignore]` | `tests/lir_p2_1b_slice.rs:191` | 实现（裁决 22：立项实现析构的 lowering，实现后删 ignore） | 1 个测试 | 理由已过期（F-56） | 随修复处理 |
| 验证矩阵的「当前事实」段 | `docs/validators/validation-matrix.md:22` 附近 | 删除或归档 | 1 个文档 | 内容已过期（F-27） | 否，按 R6 改写 |
| cpreproc 预算常量「分散两文件」 | `crates/utiny-frontend-cpreproc/src/limits.rs:3,5,7` | 合并登记 | 三个常量（`MAX_INCLUDE_DEPTH = 64`、`MAX_MACRO_DEPTH = 64`、`MAX_PREPROC_OUTPUT_BYTES = 16 MiB`）确在同一文件；第二处位置 `UNKNOWN` | 证据不足 | 否 |

保留、不是候选的：`benchmarks/ai-eval/`（被 `docs/tasks.md:279,283` 与 `docs/verification/ai-eval-report.md` 引用，`run_baseline.sh` 自足可跑）；容器三件套（`verify-in-container.sh` 是 `verify-container.sh` 的薄包装，`Dockerfile.verify` 装 clang-15、lld 与 wasm-ld）；`utiny-query` crate（被 `utiny-driver` 消费，是在用的 Phase 4 底座）。

`docs/acceptance/evidence/` 里的 TODO、待补、待验证、未实跑 标记共 32 行、17 个文件，按约定是「待补证」记录，**不进清理清单**。

### 2.7 查过未发现问题的

- `crates/` 内 `todo!`、`unimplemented!`、TODO、FIXME、XXX、HACK 为 0。
- 产物三层防线有效：篡改 JSON、篡改指令、伪造 digest 加非法 IR 的探针全部给出 `E-ARTIFACT-*` 或 `E-IR-LOCAL`，exit 1 或 2，没有裸 panic（F-01 是唯一反例）。
- R4 闸在位：`crates/utiny-driver/src/compile.rs:124` 有错即不验证、不发布。
- `query` 输出是白名单键，CLI 契约测试有黑名单；没有发现任何 Agent、Harness、Loop 信封字段。
- `explain` 有 100% 审计测试；include 深度、宏深度、输出预算的越界诊断都有稳定错误码与 span。
- 依赖白名单实查：5 个前端、cpreproc、stdlib 全部符合 `tests/frontend_crate_layout.rs`，无第三方依赖，无语言 crate 互依。R5：在途改动没有触碰 `Cargo.toml`/`Cargo.lock`。
- 测试没有共享固定临时路径，`#[should_panic]` 为 0。

## 3 漂移项（文档或承诺 ≠ 实现）

| 项 | 承诺侧 | 实现侧 | 关联 |
|---|---|---|---|
| 模块缓存等价 | AGENTS.md R4；SPEC-INC-001:16-17 | 增量 `check` 与 `--full` 在同一二进制上判定不同 | F-04 |
| C `static` 局部 | C11 语义；无子集条款 | 接受但按自动存储处理 | F-02 |
| 常量 cast | C11 语义（HEAD 为响亮拒绝） | 快照静默不窄化 | F-03 |
| 宿主 OS 头 | SPEC-LINK-001:25；`tests/v03_m4_virtual_stdlib.rs:264-273` | 6 个 POSIX 头放行 | F-05 |
| FB-03 不栈溢出 | `docs/specs/SPEC-FEEDBACK-001.md:37-40` | C11 嵌套 struct 约 450 层崩溃 | F-07 |
| 混编清单示例 | `llms-full.txt:183,195,205` | 三步都失败 | F-09 |
| 原生产物 | `llms.txt:16`；`llms-full.txt:46-56` | VM 目标静默产 `.utir` | F-10 |
| 豁免「只可变短」 | `docs/INSTANCE.md:62`（703） | 733 | F-11 |
| quickstart JSON 命令 | `docs/quickstart.md:38,41` | 命令 exit 2；信封已剥离 | F-18 |
| `check` help | `crates/utiny-cli/src/subcommand_help_fn.rs:5` | 三个选项不存在 | F-21 |
| 宪法 C8.5 | `docs/constitution.md:57` | `query`、`info`、`abi`、`explain` 在用 | F-24 |
| SPEC-ABI-001 状态 | `docs/specs/README.md:26`（draft.26 未批准） | 规格头与 INSTANCE（draft.27 已批准） | F-25 |
| INSTANCE 基线 | `docs/INSTANCE.md:24` | 分支与测试数都不符 | F-26 |
| 验证矩阵 | `docs/validators/validation-matrix.md:14,22,34` | M3 对 9 份规格失败；SP1 空 | F-27 |
| posttool 钩子 | `scripts/posttool-rust-gate.py` docstring | 读错豁免表；范围比声明大 | F-28 |
| R8 四道门 | `AGENTS.md` R8；`docs/agents-recall.md:16` | 只有三套命令 | F-31 |
| C/Go help 文案 | 应按 profile | 写死 c11/0.2、go1/0.2 | F-20、F-37 |
| minilang「零修改」 | `crates/utiny-frontend-minilang/src/lib.rs:2` | driver 含 minilang 字面量 | F-60 |
| target triple 数 | `llms-full.txt:110`（3） | 4 | F-62 |
| query help | 两处 help 文本 | 参数清单不同 | F-63 |
| JSON 流分工 | `llms-full.txt:142-144` | 用法错误在 stdout | F-49 |
| `_Pragma` 串化覆盖 | `skip_pragma_operator_fn.rs:6-8` 注释 | 只测了裸行 | F-70 |
| 废弃规格位置 | `docs/specs/README.md:35-36` | 两份仍在活跃目录 | F-67 |

**审查过程中被更正的说法**（来自分片或编排简报，以复核为准）：

- 「宪法 C3.2」这个编号不存在；相关条款是 C3「架构定位红线」第 2 条，在 `docs/constitution.md:21`。
- F-03「HEAD 二进制同样得 999」不成立于冷态，是 F-04 的暖缓存造成的。
- F-07 的崩溃阈值约 450，不是 2000。
- F-13 的两个 fixture 是已跟踪文件，不是未跟踪目录；条数为 253（总 297）与 1006。
- F-14「item 级宏调用整包不可检查」过宽：普通 item 级声明宏实测可用。
- F-15「Python 不查方法存在性」需限定为带标注的属性访问。
- 过期的 `#[ignore]` 在 `tests/lir_p2_1b_slice.rs:191`，不在 `lir_p2_3_pass_manager.rs`。
- `tests/cache.rs` 是 3 个测试，不是 4 个；`load_v3_module` 的调用点在 `crates/utiny-driver/src/parallel/unit.rs`。
- `scripts/refactor/` 的引用方不止 `docs/tasks.md:230`（见 2.6）。

## 4 裁决记录

### 4.1 用户裁决（2026-12-12，对话框确认）

裁决 1–16 于 13:34:11 与 14:01:40 两次漂移检查之间完成；裁决 17–22 于 19:06 之前的补充对话框轮次完成。严重度定义沿用：P0 阻断 / P1 必修 / P2 应修 / P3 建议。

| # | 事项 | 关联 | 裁决 | 未选方案与后果 |
|---|---|---|---|---|
| 1 | F-04 定级 | F-04 | **P0** | 复核给出的备选是 P1（触发前提是同一缓存目录被两个构建先后使用）。按 P0 处理：它破坏 R4 的增量等价，且会发布错产物 |
| 2 | F-04 修法 | F-04 | **构建身份入键**：构建时设置 `UTINY_BUILD_ID`，`.utmod` 信封记录编译器身份，不符按 miss 回退 | 「抬语义版本常量」这一归因已被 `ADR-017:17` 的承诺与 git 历史否定，不作为选项 |
| 3 | 6 个 POSIX 虚拟头 | F-05、F-45 | **保留声明头并补专项码**：未实现的宿主函数在调用点报带 span 的 `E-UNSUPPORTED-FEATURE`；修订 `tests/v03_m4_virtual_stdlib.rs`；规格口径经 Gate 记录 | 另一选项是回退为 include 即拒绝，与真实项目移植用例冲突 |
| 4 | 在途树提交策略 | F-01、F-03、F-06 | **修完再整树提交**：先修 F-01、F-03，完成匿名聚合，R7 全绿后提交 | 另一选项是红态哨兵转 `#[ignore]` 先合骨架，会让仓库带着已知 P0 |
| 5 | C `static` 局部 | F-02 | **先止损再实现**：先报 `E-UNSUPPORTED-FEATURE`，再实现真实的静态存储 | 直接实现工作量大，期间继续静默算错 |
| 6 | 豁免上限 | F-11 | **执行已批准的拆分**（T12，拆 `inst.rs`），登记值降到实际值并更新 INSTANCE | 维持 733 并书面批准会留下棘轮先例 |
| 7 | 宪法 C8.5 | F-24 | **修订 C8.5**，并在 INSTANCE Gate 表补 T22 修订记录 | 撤除 `query`/`info`/`abi`/`explain` 会回退 T22/T23，并破坏 llms 文档与 MCP 薄壳的契约 |
| 8 | `tools/utiny-mcp` 与宪法边界 | F-24 相关 | **写明边界**：在宪法与 INSTANCE 中写明薄壳不属于编译器产品，CLI 是唯一契约（独立 workspace，根 lock 不受影响） | 移出仓库会失去 T24 已验证的资产；保持现状则口径冲突持续 |
| 9 | `check` 的幻影选项 | F-21 | **按 help 接线**：让 `check` 接受 `--profile`、`--target`、`--target-triple`。这是未加推荐标的选项。先补规格依据（`docs/specs/SPEC-ABI-001.md:581` 目前只在 `build` 语境授权），经 Gate | 另一选项是从 help 删掉这三个选项，改动最小 |
| 10 | IntToPtr 的 VM 语义 | F-17 | **保留代次编码**：decode 时保留 generation | 另一选项是引入独立错误码，等于承认 VM 与 native 语义分裂 |
| 11 | 构建失败后的旧产物 | F-40 | **失败时明确提示**：诊断点名旧产物路径并说明「未更新」，不改文件系统 | 清删旧产物有破坏性副作用，超出纯编译器边界 |
| 12 | driver 里的语言表 | F-46、F-60 | **迁入前端**：`api.rs:53` 的分支下沉到 go1 前端，表由 `explain_rules()` 提供 | 维持现状则每门语言手工登记，新 profile 易漏 |
| 13 | hooks 与 self-check | F-28、F-29、F-50 | **定为门禁**：self-check 跑全量测试与 clippy；posttool 读正确的豁免表；pretool 覆盖成员 `Cargo.toml` 与 `Cargo.lock` | 维持现状则 self-check 在红树上照样 PASS。代价是 self-check 变慢 |
| 14 | 影响布局的属性 | F-48 | **报不支持**：`packed`、`aligned` 报 `E-UNSUPPORTED-FEATURE`；同时修正递归误报 | 继续接受即丢弃，一旦放开写法就会静默改变布局 |
| 15 | F-12 定级 | F-12 | **P2** | — |
| 16 | F-13 定级 | F-13 | **P2** | — |
| 17 | 审查报告的提交 | 本文件 | **等 R7 全绿再提交**：不单独提交；R7 全套验证通过后随整树提交。当前快照树让 R7 变红的是 F-01、F-05、F-06（1.1 节） | 现在单独提交会在全量测试与 clippy 不绿的树上留下提交，R7 无法满足 |
| 18 | hooks 适用范围 | F-28、F-29 | **补 CI 等价门**：CI 检查 `Cargo.toml` 与 `Cargo.lock` 相对目标分支是否有改动，有改动而无批准标记即失败 | 不补，则不读 `.claude/settings.json` 的工具改成员清单不被任何东西拦；只写明局限而没有强制力 |
| 19 | `scripts/refactor/` | 2.6 | **归档**：整体移到归档位置，同步改写文档引用（含 `docs/tasks.md:233` 的验证命令） | 删除会让 ADR-019/020 记录的「参照工具」不可查；保留则每个新 agent 都会把它当成在用工具 |
| 20 | `SPEC-CAP-001.md`、`SPEC-SEM-001.md` | F-67 | **移入 `deprecated/`**：文件移动加链接修正，在 INSTANCE 留记录 | 不移入：活跃目录继续混有废弃规格，与已移走的 4 份不一致 |
| 21 | `<filesystem>` 注册 | F-44 | **删除注册**：保持 include 即报 `E-CPP-UNSUPPORTED` | 移出拒绝表会放行一个没有任何声明的空桩，错误后移成「声明了不能调」 |
| 22 | F-56 RAII 析构缺口 | F-56 | **立项进行支持**（用户原话）：立项并实现析构的 lowering | 未选「先报不支持」与「仅记录不立项」：前者只挡不修，后者缺口继续静默。是否在实现前先加 `E-CPP-UNSUPPORTED` 止损，裁决里没有明示 |

### 4.2 由裁决派生的后续动作（均未执行）

以下只是方向，没有改任何代码或文档。执行时按 R1 查 Gate 批准、按 R2 先写能失败的测试。

1. **F-04**：在构建期设置 `UTINY_BUILD_ID`（构建脚本或 CI 环境变量，不引入第三方依赖）；`ModuleEnvelope` 增加编译器身份字段并在 `load_v3_module` 校验；`tests/cache.rs` 增加双身份场景；核对 SPEC-INC-001 AC-INC-04 的措辞。
2. **F-05、F-45（裁决 3）**：VM 目标下，对虚拟头里声明而没有实现的宿主函数，在调用点报 `E-UNSUPPORTED-FEATURE`；修订 `tests/v03_m4_virtual_stdlib.rs:264-273`；C/C++ 两侧的「声明头」与「拒绝头」合成单一真源（连带 F-44）。
3. **F-02（裁决 5）**：先加 `E-UNSUPPORTED-FEATURE` 止损，再实现静态存储；修正 `tests/v03_m6_real_idioms.rs:42` 的注释。
4. **F-11（裁决 6）**：移出 `inst.rs` 的 19 个非枚举顶层项，更新 `tests/crate_file_oversize/mod.rs:17-25` 与 `docs/INSTANCE.md:62`。
5. **F-24（裁决 7、8）**：修订 `docs/constitution.md:57` 的 C8.5；INSTANCE Gate 表补 T22 修订记录；写明 `tools/utiny-mcp` 的边界。
6. **F-21（裁决 9）**：先取得规格依据，再给 `check` 接线三个选项，并补 `compiler_cli` 断言。
7. **F-17（裁决 10）**：`decode_int_to_ptr` 保留 generation，补往返测试。
8. **F-40（裁决 11）**：`publish_build_fn.rs:40` 在失败路径发诊断。
9. **F-46（裁决 12）**：`crates/utiny-driver/src/diagnostics/api.rs:53` 下沉；`support.rs` 与 `strict_checks.rs` 的表改由前端提供。
10. **F-28、F-29、F-50（裁决 13）**：`scripts/self-check.sh` 纳入全量测试与 clippy；`scripts/posttool-rust-gate.py` 改读 `tests/crate_file_oversize/mod.rs`；`scripts/pretool-protect.py` 扩大保护范围。
11. **F-48（裁决 14）**：影响布局的属性报不支持；修正 "recursive struct __attribute__" 误报。
12. **本文件（裁决 17）**：不单独提交；R7 全套通过后随整树提交。
13. **F-29（裁决 18）**：CI 增加对 `Cargo.toml`、`Cargo.lock` 相对目标分支的变更检查与批准标记，与 pretool 扩围同一批做。
14. **裁决 19**：`scripts/refactor/` 整体归档，改写 `docs/tasks.md`、ADR-019/020、post-adr-018 DAG、证据文档与路线图里的引用。
15. **F-67（裁决 20）**：两份 DEPRECATED 规格移入 `docs/specs/deprecated/`，修正链接，INSTANCE 留记录。
16. **F-44（裁决 21）**：删除 `crates/utiny-stdlib/src/cpp20_stdlib/virtual_cpp20_headers_fn.rs:176-180` 的 `<filesystem>` 注册。
17. **F-56（裁决 22）**：立项实现 C++ RAII 析构的 lowering；实现后删除 `tests/lir_p2_1b_slice.rs:191` 的过期 `#[ignore]`。

### 4.3 已裁决、执行时仍需按 Gate 流程留痕的事项

- 裁决 3 的规格口径、裁决 7 的 C8.5 修订文本、裁决 9 的规格依据——三者都要改 `docs/specs/` 或宪法。
- 裁决 6 的 T12 拆分、裁决 18 的 CI 等价门、裁决 20 的规格移动——要在 INSTANCE 留记录。
- 裁决 19 的归档位置（`scripts/` 下还是 `docs/archive/` 下）与裁决 18 的「批准标记」形态**未明示**，由执行方案确定。
- 裁决 22 没有明示是否在实现前先加 `E-CPP-UNSUPPORTED` 止损。

没有剩余的未裁决事项。补充记录：报告提交、hooks 等价门、`scripts/refactor/`、两份废弃规格、`<filesystem>` 注册、F-56 立项共 6 项，曾在 2026-12-12 15:01 之前分两轮通过对话框提出，当时未收到回答；编排者没有代为选择，同日 19:06 之前的补充轮次才由用户逐项裁定（裁决 17–22）。

## 5 与既有审查的关系

对照 `docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md:181-209`。

| 路线图条目 | 关系 | 依据 |
|---|---|---|
| P0-1 CI 门禁与平台矩阵 | 已落地，有缺口 | CI 矩阵已加；wasm32 门缺 wasm-ld（F-30）；R8 缺第四道门的命令（F-31）。无 MSRV 任务是 INSTANCE U24 的用户裁决，不记缺陷 |
| P0-2 INSTANCE 瘦身 | 部分落地 | INSTANCE 已瘦到 72 行；两份 DEPRECATED 规格未移（F-67）；基线行过期（F-26）；豁免登记过期（F-11） |
| P0-3 settings.json 钩子 | 已落地，有缺口 | 根 `Cargo.toml` 受保护，posttool 钩子存在；读错豁免表（F-28）、保护范围不足（F-29）；CI 等价门已裁决（裁决 18） |
| P0-4 JSON 诊断契约 | 基本实现，有盲点 | 流分工文档（F-49）、截断信号（F-64）、退出码（F-22） |
| P1-1 llms.txt 与 info | 基本实现，有盲点 | 清单示例（F-09）、计数与注释（F-62） |
| P1-2 query 与 json-compact | **结论漂移** | 功能已实现并经 T22 授权；宪法 C8.5 文本仍写「已剥离」（F-24）。用户裁决修订 C8.5 |
| P1-3 依赖边界门、self-check、语义改名 | 已落地，有缺口 | `tests/frontend_crate_layout.rs`、`scripts/self-check.sh`、`tests/schema_self_check.rs` 都在；self-check 不含全量测试（F-50） |
| P1-4 容器与 `--miri` | 已落地，未实跑 | 容器三件套一致；本轮没有跑容器与 Miri |
| P2-1 Phase2 三方差分 | 未评估 | 需要 Miri/VM/native 对跑，超出本轮只读预算 |
| P2-2 C+Go、Rust+C 混编 | **已修复** | `examples/abi-c-go`、`examples/abi-rust-c`、`tests/abi_mixed_go_c.rs`、`tests/abi_mixed_rust_c.rs` 都在；py3（WholeProjectV2）仍不能进混编组，属规格内 |
| P2-3 utiny-query 与 frontends/common | 已落地 | crate 已存在并被 driver 消费；C 前端未接入公共护栏（F-43） |
| P3-1 薄壳 MCP | 已落地 | `tools/utiny-mcp`（T24）；宪法边界未写明（裁决 8） |
| P3-2 Phase 5 | 未评估 | 超出本轮范围 |
| P3-3 度量评测 | 未评估 | 超出本轮范围 |

## 6 UNKNOWN 清单

- GitHub 的 ubuntu/macos runner 是否自带 wasm-ld（决定 F-30 在 CI 上的实际空转程度）。
- native 目标下 POSIX 系符号能否经宿主 `clang`/`ld` 链接成功（未实跑）。
- 性能：没有做任何测量；`crates/` 内 clone 调用 249 处只是计数。
- `crates/utiny-ir/src/v2/linker` 运行期链接诊断的行为。
- `crates/utiny-core/src/workspace/resolve_include_dir_fn.rs:133,223` 的符号链接 TOCTOU 理论 panic（未触发）。
- `--jobs` 大于 32 传给 `query` 时是否影响结果正确性。
- serde、anyhow 两个探针的完整诊断清单与归因（复核者没有重跑）。
- Miri 的 10 类 UB trap 分类（`crates/utiny-driver/src/artifact_io/miri_run.rs:49-59`）与 py3 惰性表端到端，均未实跑。
- `fprintf` 为什么没有触发 `E-LINK-UNRESOLVED-SYMBOL`（后端重映射表 `crates/utiny-backend/src/c11/emit/call.rs:137-138` 只见 printf 与 sprintf）。
- F-04 反方向实例：两版都接受、IR 不同、且展开源逐字节相同的程序，没有构造出来。
- F-12 里 `2 + a` 产生的 IR 具体是哪条指令类型错位（只证实了端到端行为）。落盘时实时树的 `crates/utiny-ir/src/v2/verify/helpers.rs:178-184` 正在改 `E-IR-TYPE` 的消息文本（加 expected/actual），是否同时补了 span 未实跑。
- F-08 的精确崩溃阈值（已知 1000 不崩、约 2000 崩）。
- F-13 里 `<cstdlib>:1:1` 具体是哪个 token 解析失败。
- F-55 的多包 Go 项目改用多模块清单后是否正常。
- F-58 的 `.utir`/`.lazy` 错配实例。
- 2.6 里 cpreproc 预算常量的「第二处」位置。
- F-71 是否可达（未核对状态，未实跑）。

## 附录 A 证据位置与复现方法

审查工作目录 `/tmp/utiny-review-20261212/`（易失，重启后可能丢失）：

- `wt/`：工作区快照副本；`src/`：HEAD `39856cc` 克隆；`wt-manifest.tsv`：2506 个文件的 `path`、sha256、mtime。
- `bin/utiny`：HEAD 二进制；`bin-wt/utiny`：快照二进制。
- `sb/<分片>/probes/`：各分片探针；`sb/verify/probes/v1…v20`：复核探针。
- 日志：`test-all-wt-nff.log`、`clippy-wt.log`、`cov-wt.log`、`selfcheck-wt.log`、`drift-*.txt`。

复现要点：

1. 两个锚点各建一份独立构建（克隆到 `39856cc`，以及工作区副本），**每份用自己的 `--cache-dir`**，否则会撞上 F-04。
2. 行号以快照为准；对实时树复现时先核对行号（附录 B）。
3. 关键探针程序：

   F-02（期望返回 3，实际 1）

   ```c
   int next(void) { static int n = 0; return ++n; }
   int main(void) { next(); next(); return next(); }
   ```

   F-03（`project.json` 为 `{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"]}`）

   ```c
   enum E { X = (char)300 };
   int arr[(char)300];

   int main(void) {
       if (X == 44) {
           return (int)(sizeof(arr) / sizeof(int));
       }
       return 999;
   }
   ```

   F-05：`#include <unistd.h>` 加 `int main(void){return 0;}`。

   F-12：`int a[4]={1,2,3,4}; int *q = 2 + a; return q[1];`。

   F-07：生成 n 层嵌套 `struct S0{int x; struct S1{…}}`，n 取 400 与 450 各跑一次。

   F-08：生成 `"(" * 10000 + "1" + ")" * 10000` 的表达式，分别存成 `.py` 与 `.rs`。

4. F-04 的五步序列（在独立沙箱里，`$HEAD` 与 `$WT` 分别是两版二进制）：

   ```sh
   rm -rf .utiny
   $HEAD check --manifest project.json; echo $?              # 冷：1，E-TYPE-ARRAY-LENGTH
   $WT   check --manifest project.json; echo $?              # 0，写入 .utiny/cache/parse-v1/v3/mod/6d052ba8….utmod 与 .warn.json
   $HEAD check --manifest project.json; echo $?              # 暖：0，重放快照的 W-CONST-CONDITION
   $HEAD check --full --manifest project.json; echo $?       # 1
   $HEAD check --manifest project.json; echo $?              # 0，毒化持续
   ```

## 附录 B 审查期间漂移记录

漂移比对以快照清单的 sha256 对实时工作区逐文件比较，时刻取自本机 `date`。真实仓库的 HEAD 始终是 `39856cc`、分支 `main`、stash 为 0、reflog 无新条目。

| 时刻 | 相对快照内容变动 | 新增 | 说明 |
|---|---|---|---|
| 12:22:53–55 | —（快照固化点） | — | 94 M + 57 ?? |
| 12:44:41 | 4 个 cpp 前端文件 | `tests/cpp_friend_function.rs` | F-01 的两个 VM 文件与快照一致 |
| 13:03:52 | 7 个（cpp 前端 6 个、`crates/utiny-stdlib/resources/cpp20_headers/cstdio.h`） | 同上 | P0/P1 证据文件均未变 |
| 13:34:11 | 9 个（cpp 前端 8 个、`cstdio.h`） | 同上 | `parse_class_decl.rs:22` 的合成名仍在 |
| 13:55:34 | 12 个（cpp 前端 10 个、`crates/utiny-ir/src/v2/verify/helpers.rs`、`cstdio.h`） | 同上 | `helpers.rs` 的在途改动只给 `E-IR-TYPE` 消息加 expected/actual |
| 14:01:40（落盘时） | 14 个（cpp 前端 11 个、`crates/utiny-ir/src/v2/verify/helpers.rs`、`crates/utiny-ir/src/v2/verify/block_calls.rs`、`cstdio.h`） | 同上 | 新增变动的是 `check/stmt.rs` 与 `verify/block_calls.rs` |
| 19:13:02（裁决 17–22 记录时） | 15 个（cpp 前端 13 个、`verify/helpers.rs`、`cstdio.h`） | 再增 `crates/utiny-frontend-cpp/src/check_expr/ck_fill_defaults.rs` | 较 14:01:40：`check_expr/` 下新变动 `field_of.rs`、`instantiate_generic_lambda.rs`、`mod.rs`；`lower/expr_has_control_flow.rs` 与 `verify/block_calls.rs` 回到与快照一致 |

14:01:40 时变动的文件：`crates/utiny-frontend-cpp/src/` 下的 `ast/translation_unit.rs`、`check/base_init_plan.rs`、`check/check_function_fn.rs`、`check/stmt.rs`、`lower/expr_has_control_flow.rs`、`parser/parse_class_decl.rs`、`parser/parse_class_trailing_decl.rs`、`parser/parse_item_inner.rs`、`parser/parse_stmt_inner.rs`、`sema/collect_item.rs`、`sema/register_concrete_class/enter.rs`。

P0/P1 的证据文件（`numeric_cast.rs`、`cast_helpers.rs`、`parse_const_unary_fn.rs`、`declare_plain.rs`、`register_local.rs`、`is_unsupported_host_c_header_fn.rs`、`trim_disk_fn.rs`、`outcomes.rs`、`check_build.rs`、`tests/cpp_anon_agg.rs`、`tests/v03_m4_virtual_stdlib.rs`、`parse_struct_specifier_fn/`）截至 19:13:02 都没有再变；裁决 19–22 涉及的 `scripts/refactor/`（15 个文件）、`docs/specs/SPEC-CAP-001.md`、`docs/specs/SPEC-SEM-001.md`、`crates/utiny-stdlib/src/cpp20_stdlib/virtual_cpp20_headers_fn.rs`、`tests/lir_p2_1b_slice.rs`、`.claude/settings.json`、`docs/tasks.md` 也都与快照一致。F-06 的在途工作还在推进（cpp 前端持续改动，`parse_class_decl.rs:22` 的合成名仍在），**没有重跑**任何门禁；本报告的所有实跑结果都对应快照或 HEAD，不对应落盘时的实时树。
