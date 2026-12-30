# SPEC-V2-WAVE9 · UTinyCompiler Wave 9 主计划规格（9A → 9B → 9C → 9D → 9E）

- **状态**：已合入 main（2026-12-30，全分支终审 PASS WITH NOTES 0 P0 / 0 P1 / 4 P2 并获用户签核，fast-forward 合入 main）
- **基线提交**：`main @ 7431f163c92b7a9158e295d447f7029d765df5e3`（短 SHA：`7431f16`）
- **上游规格**：[SPEC-V2-WAVE8](./SPEC-V2-WAVE8.md)、[SPEC-V2-WAVE7](./SPEC-V2-WAVE7.md)、[SPEC-V2-WAVE6](./SPEC-V2-WAVE6.md)、[SPEC-V2-WAVE5](./SPEC-V2-WAVE5.md)、[SPEC-V2-WAVE4](./SPEC-V2-WAVE4.md)、[SPEC-V2-REBUILD](./SPEC-V2-REBUILD.md)、[SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md)、[constitution.md](./constitution.md)（C11、R2 TDD、R5 零 `Cargo.lock` 变更）
- **执行原则**：宪法 **C11「每一行代码都是负担」**、严格 TDD（R2，红态先于实现）、零虚假标准库/零入库第三方源码、零未经批准依赖变更（R5）。

## 1. 背景与定量基线（`main @ 7431f16`，2026-12-30）

Wave 8（`8A → 8B → 8C → 8D` 及终审收口）已合入 `main @ 7431f16`，现行实测基线如下：

- **文件与代码规模**：`SRC_FILES = 142 <= 150`（`crates/*/src = 102,616 LOC`）。
  - `crates/*/src` Top-5 单文件：`crates/utiny-bridge-go/src/abi.rs = 2,727`、`crates/utiny-bridge-python/src/ast_bridge.rs = 2,725`、`crates/utiny-frontend-c/src/c_v2/sema/stmts.rs = 2,721`、`crates/utiny-frontend-c/src/c_v2/sema/decls.rs = 2,715`、`crates/utiny-frontend-c/src/c_v2/mod.rs = 2,710`。
  - `plugins/*/src = 8` files / `8,513 LOC`（最大 `plugins/rustc_codegen_utiny/src/intrinsics.rs = 2,456 <= 2,500`，仅余 `44` 行）。
- **测试与语料基线**：`139` suites / `1,076` passed / `0` failed / `0` ignored；ARM64 `6/6 PASS` / `0 SKIP`；nightly 插件 `22/22 PASS` / `0 SKIP` / `0` warnings；仓外 C 语料 `8/8 PASS`。
- **干净覆盖率基线**（`/tmp/utiny-w8d-fix-lcov.info`）：LH/LF `66,510/74,710`（`89.02%`），DA `66,127/73,677`（`89.75%`）。
- **IR 与依赖卫生**：`crates/utiny-ir/src/ssa/inst.rs = 33/35`、`Cargo.lock = 71/71` 外部 crates、`use super::*; = 0`、`*_fn.rs = 0`。
- **性能基线**（`Linux v6.6.70` 24-TU `-O2`）：`w=1 35.598s–36.195s (1.45x–1.59x)` / `w=4 8.992s–9.390s (1.44x–1.51x)` vs Wave 5B `52.394s` / `13.555s`。

## 2. R5 与宪法硬约束（2026-12-30）

| 约束项 | 范围与阈值 | 第三方 `Cargo.lock` 影响 | 状态 |
|---|---|---|---|
| 第三方依赖清单冻结 | `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml`：`0` 变更（`71/71`） | `0` | **硬约束（R5）** |
| `inst.rs` 变体上限 | `crates/utiny-ir/src/ssa/inst.rs`：维持 `33/35`（`0` 新增 `Inst` 变体） | `0` | **硬约束** |
| 零入库第三方源码 | 所有外部语料仅存 `/tmp/utiny-corpus/`（记录上游版本与哈希） | `0` | **硬约束** |
| 源文件数与单文件棘轮 | `SRC_FILES <= 150`（`crates/*/src`，Track 9A 后 `145 <= 150`）；Track 9A 后单文件上限收紧至 **`crates/*/src <= 2,720` LOC**、**`plugins/*/src <= 1,800` LOC** | `0` | **硬约束** |
| 代码与仓库卫生 | `use super::*; = 0`、`*_fn.rs = 0`、仓内零遗留 `*.profraw`/`lcov.info`/`*.o`（输出至 `/tmp/utiny-w9*-lcov.info` 并删 `target/llvm-cov-target`） | `0` | **硬约束** |

## 3. 五轨路线图与任务分解（`9A → 9B → 9C → 9D → 9E`，用户已全部签核）

### Track 9A：插件/前端/桥接无损拆分与单文件棘轮收紧

按领域职责执行无损拆分与内联代码提取（显式导入，零 `use super::*;`，零 `*_fn.rs`，符号与测试计数 100% 守恒），将单文件棘轮收紧至 **`crates/*/src <= 2,720` LOC**、**`plugins/*/src <= 1,800` LOC**：

- **插件拆分（`0` crate 槽位）**：`plugins/rustc_codegen_utiny/src/intrinsics.rs`（`2,456` LOC）→ `plugins/rustc_codegen_utiny/src/intrinsics/{mod,simd,atomic_float}.rs`；
- **内嵌 Go 分析器外置（`0` `.rs` 槽位）**：提取 `crates/utiny-bridge-go/src/abi.rs:819` 的 `GO_ANALYZER_SRC`（`1,652` LOC）至 `crates/utiny-bridge-go/src/analyzer.go` 并用 `include_str!` 引入（支持 `gofmt`）；
- **常量求值归位（`0` `.rs` 槽位）**：将 `crates/utiny-frontend-c/src/c_v2/sema/decls.rs:1893` 的 `eval_null_ptr_int_const`（`761` LOC）迁入 `crates/utiny-frontend-c/src/c_v2/sema/const_eval.rs`；
- **Python 桥接拆分（`+2`）**：`crates/utiny-bridge-python/src/ast_bridge.rs`（`2,725` LOC）→ `crates/utiny-bridge-python/src/ast_bridge/{mod,types_scope,checker}.rs`；
- **C 语义语句拆分（`+1`）**：`crates/utiny-frontend-c/src/c_v2/sema/stmts.rs`（`2,721` LOC）→ `crates/utiny-frontend-c/src/c_v2/sema/stmts/{mod,dataflow}.rs`。

净增 `+3` 文件（`crates/*/src`：`142 → 145 <= 150`），`crates/*/src` 最大单文件由 `crates/utiny-frontend-c/src/c_v2/mod.rs = 2,710` LOC 锚定于 `<= 2,720` LOC 上限内。

### Track 9B：全局常量初始化严格诊错与 `InlineHint` 全链路贯通（暂缓 `musttail`）

- **`global_init.rs` 非常量静默回退闭环**：全量修复 `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs` 指针（行 `2021`/`2031`/`2057`）与标量（行 `422`/`449`/`464`/`466`/`1153`）非常量初始化静默回退 `GlobalInit::ZeroInit` 缺陷，改发 `E-C-INIT`，并完整保留所有合法 C11/GNU11 常量地址、常量标量形式及空 `{}` 初始化。
- **`InlineHint` 全链路贯通**：新增 `InlineHint`（`None`/`NoInline`/`AlwaysInline`，`NoInline` 优先，`#[serde(default)]`），完整打通 C11 `__attribute__((noinline|always_inline))` → `SsaFunction` → `crates/utiny-ir/src/ssa/linker.rs` → `crates/utiny-ir/src/ssa/text.rs` → `crates/utiny-ir/src/ssa/passes/inline.rs`（`InlinePass`）→ `crates/utiny-backend-llvm/src/emit/inst.rs`。
- **修复 Track 8C `P2-2` 累积内联预算**：在 `InlinePass` 中修复跨 `max_rounds=4` 累积内联预算（上限 `16` 次 / `256` 条指令，通过 `reset_state()` 复位）。
- **范围边界**：Wave 9 暂缓 `musttail`，`crates/utiny-ir/src/ssa/inst.rs` 维持 `33/35`。

### Track 9C：超大规模仓外语料与跨架构/离线 Rust 插件验证

- **`sqlite3` amalgamation 差分**：拉取锁定版仓外 **`sqlite3` amalgamation**（~250k LOC 单文件，存 `/tmp/utiny-corpus/sqlite3/`，记录上游精确版本与哈希，零入库第三方源码），完成 x86_64 与 ARM64 `qemu-aarch64-static` 差分验证（`BYTE_IDENTICAL`）。
- **盘上 C++ 语料零下载 ARM64 交叉验证**：复用盘上已有 **`cpp/fmt`** 与 **`nlohmann/json`** 完成 ARM64 `qemu-aarch64-static` 交叉差分验证（`BYTE_IDENTICAL`）。
- **离线 Rust 插件语料验证**：离线验证 **`blake3-1.8.9`** 与 **`crc32fast-1.5.6`** 在 `rustc_codegen_utiny` 下的 `debug` / `--release` / 隔离归因对比（`BYTE_IDENTICAL`、`0 SKIP`、`0` warnings）。

### Track 9D：真测试冲刺干净覆盖率 `>= 90.0%` LH/LF

通过补强真实边界与错误路径测试（严禁虚假覆盖），将全工作区干净 `llvm-cov` LH/LF 从 `89.02%` 提升至 **`>= 90.0%`**。重点加固模块：

- `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs`
- `crates/utiny-frontend-c/src/c_v2/lower/expr/builtins.rs`
- `crates/utiny-frontend-c/src/c_v2/lower/expr/mod.rs`
- `crates/utiny-frontend-c/src/preproc/macro_expand.rs`
- `crates/utiny-driver/src/artifact_io.rs`
- `crates/utiny-bridge-go/src/compiler.rs`
- `crates/utiny-bridge-python/src/ssa_lower/mod.rs`
- `crates/utiny-frontend-c/src/c_v2/lower/stmt/labels.rs`
- `crates/utiny-ir/src/ssa/verify/inst_checks.rs`
- `crates/utiny-driver/src/workspace/manifest.rs`

产物统一输出至 `/tmp/utiny-w9*-lcov.info` 并及时删除 `target/llvm-cov-target`。

### Track 9E：剖析门控的精准性能微冲刺（零 `Cargo.lock` 变更）

- **剖析先行（提交前清理探针）**：先在 8C/9B 完成后重采 `kernel/sysctl.c` 分阶段耗时，并在提交前彻底移除临时探针。
- **单一主导热点精准优化**：仅对经实测证实的单一主导热点施加零 `Cargo.lock` 精准优化（候选方向如 `sema` 中 `BTreeMap`/`BTreeSet` ID 旁表改稠密 `Vec`/只查 `FxHashMap`，或 `crates/utiny-frontend-c/src/preproc/directives.rs` `pending_chunk` 切片克隆），避免无实测支撑的投机改动。
- **诚实基准对比**：在空闲环境下记录 `Linux v6.6.70` 24-TU `-O2` 的 BEFORE/AFTER 实测对比，严格保持产物逐字节一致与增量/并行（`--jobs N`）同 `--full --jobs 1` 等价。

## 4. EARS 验收准则总表（`AC-W9-01..09`）

| ID | 归属 | EARS 准则 | 对应测试 ID / 证据 |
|---|---|---|---|
| `AC-W9-01` | 9A | WHEN 完成 `intrinsics/` 拆分、`analyzer.go` 外置（`include_str!` 且通过 `gofmt`）、`eval_null_ptr_int_const` 迁入 `sema/const_eval.rs`、`ast_bridge/` 与 `sema/stmts/` 拆分, THEN `crates/*/src` SHALL 为 `145 <= 150` 且最大单文件 `<= 2,720` LOC、`plugins/*/src` 最大单文件 SHALL `<= 1,800` LOC、`use super::*; = 0`、`*_fn.rs = 0`，且符号与测试计数 100% 守恒。 | `TEST-V2-W9-9A-*` + `wc -l` / `gofmt` / 布局检查 |
| `AC-W9-02` | 9B | WHEN `global_init.rs` 遇到指针（行 `2021`/`2031`/`2057`）或标量（行 `422`/`449`/`464`/`466`/`1153`）非常量初始化器, THEN SHALL 停止静默回退 `GlobalInit::ZeroInit` 并改发 `E-C-INIT`，同时完整保留所有合法 C11/GNU11 常量地址、常量标量形式与空 `{}` 初始化。 | `TEST-V2-W9-9B-INIT-*` |
| `AC-W9-03` | 9B | WHEN C11 函数声明/定义带有 `__attribute__((noinline|always_inline))` 且 `InlinePass` 执行多轮内联, THEN `InlineHint`（`None`/`NoInline`/`AlwaysInline`，`NoInline` 优先，`#[serde(default)]`）SHALL 贯通 `SsaFunction` → `linker.rs` → `text.rs` → `InlinePass` → `emit/inst.rs`，跨 `max_rounds=4` 累积预算 SHALL 受 `16` 次 / `256` 条指令约束并由 `reset_state()` 复位（修复 `P2-2`），且 `musttail` 保持暂缓。 | `TEST-V2-W9-9B-INLINE-*` |
| `AC-W9-04` | 9C | WHEN 拉取锁定版仓外 `sqlite3` amalgamation（`/tmp/utiny-corpus/sqlite3/`，零入库第三方源码）并在 x86_64 与 ARM64 `qemu-aarch64-static` 差分实跑, THEN 输出 SHALL 全部达到 `BYTE_IDENTICAL`。 | `TEST-V2-W9-9C-SQLITE-*` |
| `AC-W9-05` | 9C | WHEN 零下载交叉编译盘上 `cpp/fmt` 与 `nlohmann/json` 并在 ARM64 `qemu-aarch64-static` 实跑, THEN 输出 SHALL 全部达到 `BYTE_IDENTICAL`。 | `TEST-V2-W9-9C-CPP-*` |
| `AC-W9-06` | 9C | WHEN 使用 `rustc_codegen_utiny` 离线构建并运行 `blake3-1.8.9` 与 `crc32fast-1.5.6`（`debug` / `--release` / 隔离归因）, THEN 输出 SHALL 全部达到 `BYTE_IDENTICAL`（`0 SKIP`、`0` warnings）。 | `TEST-V2-W9-9C-RUST-*` |
| `AC-W9-07` | 9D | WHEN 补强 `global_init.rs`、`builtins.rs`、`expr/mod.rs`、`macro_expand.rs`、`artifact_io.rs`、`go/compiler.rs`、`python/ssa_lower/mod.rs`、`labels.rs`、`verify/inst_checks.rs`、`workspace/manifest.rs` 真实边界与错误路径测试, THEN 全工作区干净 `llvm-cov` LH/LF SHALL `>= 90.0%`（输出至 `/tmp/utiny-w9*-lcov.info` 且清理 `target/llvm-cov-target`）。 | `TEST-V2-W9-9D-COV-*` + `llvm-cov` 报告 |
| `AC-W9-08` | 9E | WHEN 在 8C/9B 后重采 `kernel/sysctl.c` 分阶段耗时并仅对经实测证实的单一主导热点施加零 `Cargo.lock` 精准优化（提交前清除临时探针）, THEN SHALL 诚实记录空闲 `Linux v6.6.70` 24-TU `-O2` BEFORE/AFTER 对比，且产物逐字节一致、增量/并行与 `--full --jobs 1` 严格等价。 | `TEST-V2-W9-9E-PERF-*` + 剖析与基准报告 |
| `AC-W9-09` | 全局 | WHEN Wave 9 收口申请合入 `main`, THEN `Cargo.toml`/`Cargo.lock`/`plugins/rustc_codegen_utiny/Cargo.toml` 零变更（`71/71`）、`inst.rs = 33/35`、零入库第三方源码、仓内零遗留 `*.profraw`/`lcov.info`/`*.o`、`self-check.sh` `4/4 PASS`、五道发布门与每轨/终审独立只读审计 `0 P0 / 0 P1` 以及用户签核 SHALL 全部达成。 | 出口门禁与终审证据 |

## 5. 稳定测试 ID 登记（`TEST-V2-W9-*`）

- `TEST-V2-W9-9A-*`：`intrinsics/`、`analyzer.go`（含 `gofmt` 与 `include_str!` 行为一致）、`eval_null_ptr_int_const` 迁入 `sema/const_eval.rs`、`ast_bridge/` 与 `sema/stmts/` 无损拆分及棘轮回归测试
- `TEST-V2-W9-9B-INIT-*`：`global_init.rs` 指针（`2021`/`2031`/`2057`）与标量（`422`/`449`/`464`/`466`/`1153`）非常量拒收发 `E-C-INIT` 及合法 C11/GNU11 常量地址、常量标量与空 `{}` 回归测试
- `TEST-V2-W9-9B-INLINE-*`：`InlineHint`（`None`/`NoInline`/`AlwaysInline`、`NoInline` 优先、`#[serde(default)]`）全链路透传与 `InlinePass` 跨 `max_rounds=4` 累积预算（`16` 次 / `256` 条指令、`reset_state()` 复位）测试
- `TEST-V2-W9-9C-SQLITE-*`：仓外锁定版 `sqlite3` amalgamation x86_64 与 ARM64 `qemu-aarch64-static` 差分测试
- `TEST-V2-W9-9C-CPP-*`：盘上 `cpp/fmt` 与 `nlohmann/json` ARM64 `qemu-aarch64-static` 交叉差分测试
- `TEST-V2-W9-9C-RUST-*`：离线 `blake3-1.8.9` 与 `crc32fast-1.5.6` `rustc_codegen_utiny` `debug`/`--release`/隔离归因测试
- `TEST-V2-W9-9D-COV-*`：10 个重点低覆盖模块真实边界与错误路径加固测试
- `TEST-V2-W9-9E-PERF-*`：实测单一主导热点精准优化语义等价与增量/并行等价回归测试

## 6. 执行治理与出口门禁（Exit Gates）

1. **严格 R2 TDD**：每一新增行为或缺陷修复必须先写稳定测试 ID（`TEST-V2-W9-*`）保留红态输出，最小实现转绿后保留绿态输出。
2. **保护文件与仓外语料**：零修改 `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` / `crates/utiny-ir/src/ssa/inst.rs`；零入库第三方源码；所有仓外语料隔离存 `/tmp/utiny-corpus/` 并记录上游版本与哈希。
3. **每轨完整验证**：
   - `cargo fmt --all -- --check`（Track 9A 起同步校验 `gofmt -l crates/utiny-bridge-go/src/analyzer.go`）
   - `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`
   - `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`
   - `plugins/rustc_codegen_utiny` nightly 测试全量通过（`0 SKIP`、`0` warnings）
   - `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w9*-lcov.info --fail-under-lines 80`（收尾清理 `target/llvm-cov-target`）
   - `bash scripts/self-check.sh`（`4/4 PASS`）
4. **独立只读审计**：每一轨（`9A / 9B / 9C / 9D / 9E`）完成后须通过独立只读审计达成 **`0 P0 / 0 P1`** 方可推进下一轨。
5. **终审与合入守卫**：Wave 9 全轨完成后须完成独立终审（`0 P0 / 0 P1`）、活体文档同步（本规格实测章节与 [INSTANCE.md](../project/INSTANCE.md)）并获得**用户签核**，此前严禁合入 `main`。

## 7. Track 9A 实测记录（2026-12-30）

基线提交：`feat/v2-wave9 @ 245c695`。五项无损拆分均采用显式导入（零 `use super::*;`、零 `*_fn.rs`），`fn`/`#[test]` 计数 100% 守恒。

### 7.1 拆分前后文件 LOC 与符号守恒表

| 拆分项 | 拆分前（LOC） | 拆分后文件（`wc -l`） | `fn` 守恒 | `#[test]` 守恒 | 备注 |
|---|---|---|---:|---:|---|
| 1. `rustc_codegen_utiny` `intrinsics` | `intrinsics.rs` (`2,456`) | `intrinsics/mod.rs` (`1,647`)<br>`intrinsics/simd.rs` (`530`)<br>`intrinsics/atomic_float.rs` (`298`) | `16 → 16` | `0 → 0` | `0` workspace 槽位；`pub(crate) use simd::lower_llvm_intrinsic;` |
| 2. Go 分析器外置 | `abi.rs` (`2,727`) | `abi.rs` (`1,078`)<br>`analyzer.go` (`1,649`, `42,212 B`) | `20 → 20` | `6 → 6` | `include_str!("analyzer.go")`；SHA256 `66e3eaa6967a34d218e6c12e35a47a5e6949a9572ac3bf3756f95eed1bc0c909` 与原字面量逐字节一致；`gofmt -e` 退出 `0`、`gofmt -l` 为空 |
| 3. C 语义常量求值归位 | `decls.rs` (`2,715`)<br>`const_eval.rs` (`1,373`) | `decls.rs` (`2,491`)<br>`const_eval.rs` (`1,597`) | `60 → 60` | `0 → 0` | 仅迁移 `eval_null_ptr_int_const`（原 `L1893-2086`）与 `is_null_ptr_const`（原 `L2088-2115`，共 `223` LOC）；保留非内聚的 `check_assignable`（原 `L2117-2264`）与 `check_func_def`（原 `L2265-2652`）在 `decls.rs` 中，仍远低于 `2,720` 上限 |
| 4. Python `ast_bridge` | `ast_bridge.rs` (`2,725`) | `ast_bridge/mod.rs` (`750`)<br>`ast_bridge/types_scope.rs` (`473`)<br>`ast_bridge/checker.rs` (`1,529`) | `49 → 49` | `2 → 2` | `+2` `.rs` 槽位；`tests` 保留在 `ast_bridge/mod.rs` |
| 5. C 语义 `stmts` | `stmts.rs` (`2,721`) | `stmts/mod.rs` (`1,124`)<br>`stmts/dataflow.rs` (`1,614`) | `42 → 42` | `0 → 0` | `+1` `.rs` 槽位；`can_reach_func_exit` 标 `pub(in crate::c_v2::sema)` |

### 7.2 规模与棘轮实测

- `crates/*/src`：`142 → 145 <= 150` 文件（`+3` 净增），总行数 `102,616 → 101,011` LOC。
- `crates/*/src` Top-5 单文件（上限 **`<= 2,720`** LOC）：
  1. `crates/utiny-frontend-c/src/c_v2/mod.rs`：`2,710` LOC
  2. `crates/utiny-frontend-c/src/c_v2/lower/expr/builtins.rs`：`2,683` LOC
  3. `crates/utiny-frontend-c/src/c_v2/lower/mod.rs`：`2,591` LOC
  4. `crates/utiny-driver/src/parallel.rs`：`2,501` LOC
  5. `crates/utiny-frontend-c/src/c_v2/sema/decls.rs`：`2,491` LOC
- `plugins/*/src`：`8 → 10` 文件，总行数 `8,513 → 8,532` LOC，最大单文件 `intrinsics/mod.rs = 1,647 <= 1,800` LOC。
- 卫生检查：`use super::*; = 0`、`*_fn.rs = 0`、`rustup default = stable-x86_64-unknown-linux-gnu`。
- 保护文件：`git diff main -- Cargo.toml Cargo.lock plugins/rustc_codegen_utiny/Cargo.toml crates/utiny-ir/src/ssa/inst.rs` 为空（`inst.rs = 33/35` 变体）。

### 7.3 出口门禁结果

| 门禁 | 结果 | 证据日志 |
|---|---|---|
| `cargo fmt --all -- --check` | PASS（`0` diff） | `/tmp/utiny-w9a-fmt.log` |
| `gofmt -e` / `gofmt -l` (`analyzer.go`) | PASS（退出 `0`、空输出、SHA256 逐字节一致） | 实测命令输出 |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS（`0` warnings） | `/tmp/utiny-w9a-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets` | PASS（`139` suites / `1,076` passed / `0` failed / `0` ignored）* | `/tmp/utiny-w9a-tests.log` |
| Nightly `rustc_codegen_utiny` (`+nightly-2026-12-28`, `SYSROOT_LIB=.../lib`) | PASS（`22/22 PASS` / `0` failed / `0` ignored / `0` warnings） | `/tmp/utiny-w9a-plugin.log` |
| `bash scripts/self-check.sh` | PASS（`4/4 PASS`） | `/tmp/utiny-w9a-selfcheck.log` |

\* 注：首轮并行测试在 600s 超时后与重跑短时重叠，导致 `ssa_ir_v3.rs`（`20 passed`，`L1922`/`L1953`）与 `ssa_passes.rs`（`17 passed`，`L1945`/`L1976`）在 `L1947..1977` 处各重复写入 2 次（原始正则汇总 `141` / `1,113`；去重后 `1,113 - 20 - 17 = 1,076`，精确为基线 `139` suites / `1,076` passed / `0` failed / `0` ignored）。

## 8. Track 9B 实测记录（2026-12-30）

基线提交：`feat/v2-wave9 @ ca1a815`。同步修正 Track 9A 审计 `P2-1` 注脚（§7.3）。

### 8.1 R2 TDD 红/绿证据

- **红态**（`/tmp/utiny-w9b-red.log`）：
  - `TEST-V2-W9-9B-01`（`tests/v2_w9_track9b.rs`）：`panicked at tests/v2_w9_track9b.rs:75:5: case ptr-cast-mul must fail with E-C-INIT, but succeeded`（`EXIT1=101`）。
  - `TEST-V2-W9-9B-02`（`tests/v2_w9_track9b.rs`）：`panicked at tests/v2_w9_track9b.rs:268:5: expected noinline attribute on no_inl, got: define internal i32 @no_inl(i32 %__p0) {`（`EXIT1=101`）。
  - `TEST-V2-W9-9B-03`（`crates/utiny-ir/tests/ssa_passes.rs`）：`assertion left == right failed: cumulative cross-round inline budget (16) must leave 9 of 25 calls un-inlined (left: 0, right: 9)`（`EXIT2=101`）。
- **绿态**（`/tmp/utiny-w9b-green.log`）：`v2_w9_track9b` `2 passed; 0 failed`（`EXIT1=0`）+ `ssa_passes` `test_v2_w9_9b` `2 passed; 0 failed`（`EXIT2=0`）。

### 8.2 `global_init.rs` 静默回退闭环与真实折叠/测试修正

| 位置（现行行号） | 场景 | 改造结果 |
|---|---|---|
| `lower_global_init`（`L422`） | 非常量 `_Bool` | 改发 `E-C-INIT`（替代静默 `.unwrap_or(0)`） |
| `lower_global_init`（`L465`） | 非常量标量整数 | 改发 `E-C-INIT`（替代静默 `ZeroInit`） |
| `lower_global_init`（`L484` / `L490`） | 非常量浮点 / `f80` / 其他标量 | 改发 `E-C-INIT`（替代静默 `ZeroInit`） |
| `fill_global_value_bytes`（`L1179` / `L1224`） | 结构体/数组/联合体字节缓冲区中的非常量 `f80` / 标量 | 改发 `E-C-INIT`（替代静默零字节） |
| `lower_global_ptr_init`（`L2216` / `L2246` / `L2276`） | `CompoundLiteral` / 非数组非函数或未解析 `Ident` / `_ =>` 非常量指针 | 改发 `E-C-INIT`；`const_ptr_global_init(0)` 与空 `{}` 仍合法零初始化 |
| `try_eval_const_ptr_diff`（`L2066`；调用 `L449`/`L1199`） | `(char *)&s_val.f - (char *)&s_val` 等同符号/常量地址差 | 新增真实常量折叠（不同符号仍拒收发 `E-C-INIT`） |
| `try_eval_const_lvalue_addr_int` / `try_eval_const_addr_int`（`L2111` / `L2161`；调用 `L2224`/`L2253`/`L2262`） | `(char *)&((struct S *)0)->f` 等常量整数基址成员/下标偏移 | 新增真实常量偏移折叠（非常量基址/下标仍拒收发 `E-C-INIT`） |

- **严格性顺带捕获的 2 处历史无效 C 测试**（均经 `clang`/`gcc` 实测确认拒收）：
  1. `tests/v2_w8_track8d_coverage.rs:1004`：`union U g_u_str = { "abc" };`（首成员为 `int i`，`clang`/`gcc` 均报 `RC=1`）→ 补齐设计器为 `{ .buf = "abc" }`。
  2. `crates/utiny-frontend-c/tests/c_lower_v3.rs:4919`：`unsigned long narrow_cast = (unsigned long)(unsigned int)&g_sym;`（`clang`/`gcc` 均报 `RC=1` `initializer element is not constant`）→ 拆分独立断言验证其拒收并报 `E-C-INIT`。

### 8.3 `InlineHint` 全链路贯通与 `InlinePass` 跨轮累积预算（`P2-2`）

- **`InlineHint`（`None`/`NoInline`/`AlwaysInline`，`NoInline` 优先，`#[serde(default)]`）**：
  - IR 层：`crates/utiny-ir/src/ssa/module.rs` 定义枚举与 `InlineHint::merge`，`SsaFunction.inline_hint`；`ssa/mod.rs` 再导出；`builder.rs` 新增 `set_func_inline_hint` / `set_inline_hint`；`linker.rs` 在 `FuncWinner` 与 Pass 2 粘滞合并；`text.rs` 打印 ` noinline` / ` alwaysinline`。
  - 前端层：`sema/mod.rs`（`AttrInfo` / `SymbolInfo`）→ `sema/decls.rs`（匹配 `"noinline"|"__noinline__"` 与 `"always_inline"|"__always_inline__"`，合并并在函数指针返回属性剥离处清零）→ `lower/mod.rs`（`PendingFunc`、`register_func_slot`、`lower_func_def`）。`preproc/directives.rs:1519-1520` 原有 `__has_attribute` 保持不变。
  - 后端层：`crates/utiny-backend-llvm/src/emit/inst.rs` 在 `declare` 与 `define` 均发出 `" noinline"` / `" alwaysinline"`。
  - 其余字面量同步：`verify/tests.rs`、`ssa_passes.rs`、`plugins/rustc_codegen_utiny/src/{lib,lower/mod,constant}.rs`。
- **跨轮累积预算修复（Track 8C `P2-2`）**：
  - `SsaPass`（`passes/mod.rs`）新增 `fn reset_state(&self) {}`，`PassManager::run` 入口复位所有 pass，且 `for_opt_level` 构造 `InlinePass::default()`。
  - `InlinePass`（`passes/inline.rs`）持 `Mutex<BTreeMap<FuncId, (usize, usize)>>`（`unwrap_or_else(|e| e.into_inner())`），`eligible_callee_plan` 拒绝 `InlineHint::NoInline`，`inline_into_caller` 跨全部 `max_rounds=4` 累积持久化 `MAX_INLINES_PER_CALLER = 16` / `MAX_CALLER_GROWTH_INSTS = 256`。

### 8.4 门禁、语料与棘轮实测

| 门禁 / 指标 | 结果 | 证据日志 |
|---|---|---|
| `cargo fmt --all -- --check` | PASS（`EXIT=0`） | `/tmp/utiny-w9b-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS（`0` warnings，`EXIT=0`） | `/tmp/utiny-w9b-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets` | PASS（**`140` suites / `1,080` passed / `0` failed / `0` ignored**，`dup_suites=0`） | `/tmp/utiny-w9b-tests.log` |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`, `SYSROOT_LIB=.../lib`） | PASS（**`22/22 PASS` / `0 SKIP` / `0` warnings**，`EXIT=0`） | `/tmp/utiny-w9b-plugin.log` |
| ARM64 QEMU（`6b` + `7c` + `8d` `--nocapture`） | PASS（**`6/6 PASS` / `0 SKIP`**，`BYTE_IDENTICAL`，`EXIT=0`） | `/tmp/utiny-w9b-arm64.log` |
| `8/8` 仓外 C 语料（release `utiny`：`cjson`/`lz4`/`xxhash`/`expat`/`libuv`/`musl`/`busybox`/`zlib`） | PASS（**`passed=8 failed=0`**，`EXIT_CORPUS=0`） | `/tmp/utiny-w9b-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2`（`w=4`，硬链隔离副本，未触碰 `/tmp/utiny-corpus/`） | PASS（**`24/24 PASS`**，`wall=8.858s`，`sum=34.462s`，`183,128 B`） | `/tmp/utiny-w9b-linux.log` |
| `bash scripts/self-check.sh` | PASS（**`4/4 PASS`**，`EXIT=0`） | `/tmp/utiny-w9b-selfcheck.log` |

- **棘轮与卫生核验**：`crates/*/src = 145 <= 150`（`101,404` LOC，最大 `c_v2/mod.rs = 2,710 <= 2,720`，`lower/mod.rs = 2,636`、`sema/decls.rs = 2,513`、`global_init.rs = 2,396`）；`plugins/*/src = 10`（`8,536` LOC，最大 `intrinsics/mod.rs = 1,647 <= 1,800`）；`use super::*; = 0`；`*_fn.rs = 0`；保护文件（`Cargo.toml`/`Cargo.lock`/`plugins/rustc_codegen_utiny/Cargo.toml`/`inst.rs`）相对 `main` 零 diff；`inst.rs = 33/35`；`rustup default = stable-x86_64-unknown-linux-gnu`（`rustc 1.100.0`）。

### 8.5 Track 9B-fix 收口注（2026-12-30）

针对独立审计 `46b3cc9c936c70cdcaf1e8f6a7a2cbb3` 报告的 5 项问题（`P1-1`、`P2-1`、`P2-2`、`P2-3`、`P2-4`），在基线 `feat/v2-wave9 @ 95ca620` 上完成闭环修复：

1. **五项修复清单**：
   - **`P1-1`（非数组成员/下标指针初始化拒收）**：`crates/utiny-frontend-c/src/c_v2/lower/global_init.rs`（`lower_global_ptr_init` `L2305`、`try_eval_const_addr_int` `L2252`）对 `Member`/`PtrMember`/`Index` 仅在表达式类型为 `CTypeKind::Array { .. }` 时允许数组衰变常量地址/偏移折叠，其余（如 `((struct S *)0)->p`、`s.p`、`arr_p[0]`）统一发 `E-C-INIT`；同时保留 `s.buf`、`g[1]`、`((struct S *)0)->buf`、`(char *)&((struct S *)0)->f`、`((struct S *)0)->buf + 1` 并以 emitted LLVM IR 校验。
   - **`P2-1`（类型转换截断/符号扩展与窄化/非指针地址转换拒收）**：新增 `apply_const_addr_cast`（`L1869`）与 `is_ptr_preserving_cast`（`L1902`），在 `try_eval_const_addr_int`（`L2252`）与 `try_eval_const_ptr_diff`（`L2153`）中按目标整数/指针位宽与符号性（含 `_Bool`）执行掩码截断与符号扩展（与 `clang-18 -std=gnu11` 对齐）；在 `try_resolve_global_sym_offset`（`L1911`）、`resolve_global_ptr_offset`（`L2006`）与 `lower_global_ptr_init`（`L2305`）中用 `is_ptr_preserving_cast` 拒绝 `_Bool`/窄整型（如 `(unsigned int)&g`、`(unsigned long)(unsigned int)&g`）与非整数/指针类型对符号地址的转换并发 `E-C-INIT`。
   - **`P2-2`（`resolve_global_ptr_offset` 非常量指针基址拒收）**：`resolve_global_ptr_offset`（`L2006`）拆开 `Paren`/`Cast`（先校验 `is_ptr_preserving_cast`），将 `Ident` 限制为 `CTypeKind::Array { .. } | CTypeKind::Func { .. }`，将 `Member`/`PtrMember`/`Index` 限制为 `CTypeKind::Array { .. }`，对 `q + 1`、`&q[1]`、`&((struct S *)x)->f`、`&q->f`、`s.p + 1`、`((struct S *)0)->p + 1` 发 `E-C-INIT`，并保留 `arr + 1`、`&arr[1]`、`s.buf + 1`、`&s.buf[1]`、`&q`。
   - **`P2-3`（`InlinePass` 并发约束显式文档化）**：`crates/utiny-ir/src/ssa/passes/inline.rs`（`L23-25`）在 `InlinePass` 文档注释中明确说明其通过 `Mutex` 持有每轮累积预算状态，包含 `InlinePass` 的 `PassManager` 仅限单次运行使用，不可在并发 `PassManager::run()` 调用间共享。
   - **`P2-4`（位域非常量全局初始化拒收）**：`fill_global_field_bytes`（`L1062`）在 `f.bit_width.is_some()` 分支解包单元素无设计器 `{ ... }` 嵌套（保留空 `{}` 为零初始化），对非常量表达式及非法多元素/带设计器花括号初始化统一发 `E-C-INIT`。

2. **R2 TDD 红/绿证据（`TEST-V2-W9-9B-04`，`tests/v2_w9_track9b.rs` `498` LOC）**：
   - **红态**（`/tmp/utiny-w9b-fix-red.log`，`EXIT=101`）：`test_v2_w9_9b_04_audit_regressions_global_init` 失败于 `tests/v2_w9_track9b.rs:75:5`（`case p1-1-null-ptr-member must fail with E-C-INIT, but succeeded`）。
   - **绿态**（`/tmp/utiny-w9b-fix-green.log`，`EXIT=0`）：`v2_w9_track9b` `3 passed; 0 failed; 0 ignored`（`0.25s`）。

3. **全量门禁与棘轮实测**：

| 门禁 / 指标 | 结果 | 证据日志 |
|---|---|---|
| `cargo fmt --all -- --check` | PASS（`EXIT=0`） | `/tmp/utiny-w9b-fix-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS（`0` warnings，`EXIT=0`） | `/tmp/utiny-w9b-fix-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets` | PASS（**`140` unique suites / `0` dup / `1,081` passed / `0` failed / `0` ignored**，`EXIT=0`） | `/tmp/utiny-w9b-fix-tests.log` |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`, `SYSROOT_LIB`, `CARGO_INCREMENTAL=0`） | PASS（**`22/22 PASS` / `0` warnings**，`114.44s`，`EXIT=0`） | `/tmp/utiny-w9b-fix-plugin.log` |
| ARM64 QEMU（`v2_w6_track6b_arm64` + `v2_w7_track7c_arm64` + `v2_w8_track8d_arm64` `--nocapture`） | PASS（**`6/6 PASS` / `0 SKIP`**，`BYTE_IDENTICAL`，`EXIT=0`） | `/tmp/utiny-w9b-fix-arm64.log` |
| `8/8` 仓外 C 语料（release `utiny`：`cjson`/`xxhash`/`lz4`/`expat`/`libuv`/`musl`/`busybox`/`zlib`） | PASS（**`passed=8 failed=0`**，`EXIT=0`） | `/tmp/utiny-w9b-fix-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2`（`w=4`，硬链隔离副本，未触碰 `/tmp/utiny-corpus/`） | PASS（**`24/24 PASS`**，`wall=9.508s`，`sum=36.447s`，`183,128 B`，`EXIT=0`） | `/tmp/utiny-w9b-fix-linux.log` |
| `bash scripts/self-check.sh` | PASS（**`4/4 PASS`**，`EXIT=0`） | `/tmp/utiny-w9b-fix-selfcheck.log` |

- **文件规模与卫生核验**：`crates/*/src = 145 <= 150`（`101,531` LOC，最大 `c_v2/mod.rs = 2,710 <= 2,720`，`global_init.rs = 2,520`、`inline.rs = 494`）；`plugins/*/src = 10`（`8,536` LOC，最大 `intrinsics/mod.rs = 1,647 <= 1,800`）；`use super::*; = 0`（仅 `tests/crate_file_layout.rs` 注释/测试夹具字面量）；`*_fn.rs = 0`；仓内零遗留 `*.profraw`/`lcov.info`/`*.o`；保护文件（`Cargo.toml`/`Cargo.lock` `71/71`/`plugins/rustc_codegen_utiny/Cargo.toml`/`crates/utiny-ir/src/ssa/inst.rs` `33/35`）相对 `main` 零 diff；`rustup default = stable-x86_64-unknown-linux-gnu`。

## 9. Track 9C 实测记录（2026-12-30）

基线提交：`feat/v2-wave9 @ 44210d7`。全部外部语料隔离于 `/tmp/utiny-corpus/`（测试全程复制至 `TempDir`，零入库第三方源码、零修改 `/tmp/utiny-corpus/`）。

### 9.1 外部语料锁定版本与哈希

| 语料 | 上游 / 来源 | 锁定版本 / SHA | 生成 / 校验详情 |
|---|---|---|---|
| `sqlite3` amalgamation | `https://github.com/sqlite/sqlite.git` (`version-3.49.2`) | `1b571af11a0348773889f45b66d319577026b775` | `scripts/corpus/fetch-corpus.sh` 扩展为 `10/10` 锁定语料（`sh ./configure && make sqlite3.c`）：`sqlite3.c` = **`261,463`** 行（SHA256 `a891421dc9eb944bfa696458fa55e2676d6187378632563126b0d98c34c7ad07`），`sqlite3.h` = **`13,715`** 行（SHA256 `2198c66d4c59ae86421590c27fd53309ec14a595ae31c0c7143247444018a0bd`） |
| `cpp/fmt` | `/tmp/utiny-corpus/cpp/fmt`（零下载） | `40626af88bd7df9a5fb80be7b25ac85b122d6c21` | `git status -s` 为空 |
| `nlohmann/json` | `/tmp/utiny-corpus/cpp/json`（零下载） | `9cca280a4d0ccf0c08f47a99aa71d1b0e52f8d03` | `git status -s` 为空 |
| `blake3` + `crc32fast`（离线 Rust） | `/opt/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/` | `blake3-1.8.9`（`pure` + `std`）、`crc32fast-1.5.6`（`default`） | 离线 `[patch.crates-io]`：`arrayvec-0.7.9`、`cfg-if-1.0.5`、`constant_time_eq-0.6.2`、`cpufeatures-0.3.2`、`cc-1.16.0`、`find-msvc-tools-0.1.18`、`shlex-2.0.1`、`rustversion-1.0.23`、`libc-0.2.191` |

### 9.2 差分实测指标（`0 SKIP`）

| 测试 ID | 目标与对比 | 结果与关键指标 |
|---|---|---|
| `TEST-V2-W9-9C-SQLITE-01` | `sqlite3.c`（`c11-native/0.5`、`SQLITE_THREADSAFE=0`、`SQLITE_OMIT_LOAD_EXTENSION=1`、`-O2 -lm`）：`:memory:` 多表/参数化预编译/`JOIN`/`GROUP BY`/`HAVING`/CTE/窗口函数/`SAVEPOINT`/`ROLLBACK`/`UNIQUE` 约束错误/`PRAGMA integrity_check` | x86_64 (`clang-18`) 与 ARM64 (`aarch64-linux-gnu-gcc` + `qemu-aarch64-static`, `ELF64 EM_AARCH64`) 均 **`BYTE_IDENTICAL`**（**`488 B`**，跨架构亦逐字节一致）；debug `utiny`：`ref_x86=33.74s` / `utiny_x86=98.24s` / `ref_arm64=48.47s` / `utiny_arm64=96.69s`（单测 `277.54s`，`/tmp/utiny-w9c-sqlite-run2.log`）；**release `utiny`**（`--emit obj -O2`，单次 stdout 观察，未落盘于 `/tmp/utiny-w9c-*.log`：`1.5M`、`41.504s`、`1.23x` vs `clang-18`） |
| `TEST-V2-W9-9C-CPP-01` | ARM64 `cpp/fmt` 与 `nlohmann/json`（`c++20 -O2`、`--linker aarch64-linux-gnu-g++ --sysroot /usr/aarch64-linux-gnu`、`qemu-aarch64-static`, `ELF64 EM_AARCH64`） | **`BYTE_IDENTICAL`**：`fmt` **`106 B`**（`utiny=7.03s`），`nlohmann/json` **`171 B`**（`utiny=6.63s`，`/tmp/utiny-w9c-probe-c.log:7`，含 `json::parse_error` / `json::out_of_range` 跨 ARM64 异常展开） |
| `TEST-V2-W9-9C-RUST-01` | 离线 `blake3-1.8.9`（`pure` + `std`）+ `crc32fast-1.5.6`（`debug` / `--release` / 隔离 SSA 优化） | 全部 **`BYTE_IDENTICAL`**（**`820 B`**）；`.ll` 含 `blake3.`、`crc32fast.`、`w9c_hash_app.`；`debug_allocas=31,590`、`release_allocas=6,741`；隔离归因（`UTINY_CG_DISABLE_SSA_OPT=1` vs `0`）：**`17,765 → 6,741`**（`delta = 11,024`，`-62.05%`）；单测 `50.40s` |

### 9.3 暴露并修复的真实缺陷（严格 R2 TDD）

1. **C 语义分析（`crates/utiny-frontend-c/src/c_v2/sema/exprs.rs`，`1,695` LOC）**：
   - **成员链赋值左值误报 `E-CHECK-UNINIT-READ`**（`sqlite3.c` `yylhsminor` `35` 处，`switch` 跳过声明的 Lemon 模式）：新增 `member_write_root_sym` 与 `check_member_write_lhs`，在 `check_assign`（`AssignOp::Assign`）中对根为 `Ident` 的 `.` 成员链按 `is_read = false` 检查并在 RHS 检查后登记 `initialized_locals`/`written_locals`（注：`sema/stmts/dataflow.rs:704,1034` 仅在 `UnaryOp::AddrOf` 下剥离 `Paren`/`Member`，成员链直接赋值的根标记由 `exprs.rs` 独立补齐；`u.yy9 = u.yy9 + 1;` 仍报 `E-CHECK-UNINIT-READ`）。
   - **`&&` / `||` 后盲目恢复 `null_ptr_locals` 误报 `E-CHECK-NULL-DEREF`**（`sqlite3.c:162890-162891` `isLikeOrGlob(..., &pStr1, ...)` `2` 处）：在 `BinaryOp::LogAnd | BinaryOp::LogOr` 中记录 `before_rhs`，回写时保留在 RHS 被清除（取址/重赋值）的指针移除结果（`p != 0 && p->v` 仍保留 `p` 为 must-be-null）。
   - **RED/GREEN**：`TEST-V2-W9-9C-SQLITE-SEMA-01`（`crates/utiny-frontend-c/tests/c_sema_v3.rs`），RED `/tmp/utiny-w9c-red.log`（`EXIT=101`，同时复现 `E-CHECK-UNINIT-READ` 与 `E-CHECK-NULL-DEREF`），GREEN `/tmp/utiny-w9c-green.log`（`c_sema_v3` `62 passed; 0 failed`，`SEMA_EXIT=0`）。
   - 注：`sqlite3.c` 切换为匹配 `clang-18`/`gcc -std=gnu11` 的 `c11-native/0.5` 后，`18` 处 `a[1]` flexible-array 误报自动消除，降低/后端/IR 零缺陷一次性跑通（`inst.rs` 维持 `33/35`）。
2. **Rust 插件（`plugins/rustc_codegen_utiny/src/`）**：
   - `intrinsics/simd.rs`（`981` LOC）与 `intrinsics/mod.rs`（`1,647` LOC）：实现 `llvm.x86.pclmulqdq` / `.128` / `.256` / `.512`（逐 128-bit lane 的 64x64→128 GF(2) 无进位乘法循环）、`simd_select`（逐 lane 掩码选择）、`llvm.prefetch` / `llvm.prefetch.p0`（纯缓存提示 no-op）及 `llvm.x86.xgetbv`（内联 `xgetbv` 返回 `(edx << 32) | eax`）。
   - `lower/term.rs`（`1,280` LOC）：支持 `X86InlineAsmRegClass::xmm_reg`（`"x"` 约束，128-bit `I128` `In`/`Out`/`InOut`）、显式 x86 GPR 约束（`{ax}`/`{bx}`/`{cx}`/`{dx}`/`{si}`/`{di}`）及多输出 `InlineAsm`（结构体返回 + `ExtractValue` 解包，满足 `constant_time_eq-0.6.2` 与 `__cpuid_count`）。
   - **RED/GREEN**：RED 见 `/tmp/utiny-w9c-probe-rust.log`（`llvm.x86.pclmulqdq.256`、`RegClass(X86(xmm_reg))`、`llvm.x86.pclmulqdq`、`simd_select`、`llvm.prefetch.p0`、`Reg(X86(ax))`、`llvm.x86.xgetbv`），GREEN `/tmp/utiny-w9c-plugin-green.log`（`EXIT=0`，`50.40s`）。

### 9.4 门禁、语料与棘轮实测

| 门禁 / 指标 | 结果 | 证据日志 |
|---|---|---|
| `cargo fmt --all -- --check` + `bash -n`（含插件修改文件 `rustfmt`） | PASS（`FMT_EXIT=0`, `BASH_N_EXIT=0`） | `/tmp/utiny-w9c-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS（`0` warnings，`CLIPPY_EXIT=0`） | `/tmp/utiny-w9c-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets` | PASS（**`141` unique suites / `0` dup / `1,084` passed / `0` failed / `0` ignored**，含 `TEST-V2-W9-9C-SQLITE-01` & `CPP-01`，`v2_w9_track9c_corpus` `283.27s`，全量 wall **`~833s`** / `13m53s`）\* | `/tmp/utiny-w9c-tests.log` |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`, `SYSROOT_LIB`, `CARGO_INCREMENTAL=0`） | PASS（**`23/23 PASS` / `0 SKIP` / `0` warnings**，`116.60s`，`PLUGIN_EXIT=0`） | `/tmp/utiny-w9c-plugin.log` |
| `9/9` 仓外 C 语料（release `utiny`：`cjson`/`xxhash`/`lz4`/`expat`/`libuv`/`musl`/`busybox`/`zlib`/`sqlite3`） | PASS（**`passed=9 failed=0`**，`CORPUS_EXIT=0`） | `/tmp/utiny-w9c-corpus.log` |
| `bash scripts/self-check.sh` | PASS（**`4/4 PASS`**，`SELFCHECK_EXIT=0`） | `/tmp/utiny-w9c-selfcheck.log` |

\* 注：`TEST-V2-W9-9C-SQLITE-01` 使用 debug `utiny`（`98.24s` x86_64 + `96.69s` ARM64 + `82.21s` 参考编译），导致全量 `cargo test --workspace` 总耗时约 `833s`（超出工具单次 `~600s` 等待上限，已在后台等该原进程自然退出，无重叠运行、无跳过）；release `utiny` 编译 `sqlite3.c` 仅需 `41.504s`。

- **文件规模与卫生核验**：`crates/*/src = 145 <= 150`（`101,580` LOC，最大 `c_v2/mod.rs = 2,710 <= 2,720`，`exprs.rs = 1,695`）；`plugins/*/src = 10`（`9,046` LOC，最大 `intrinsics/mod.rs = 1,647 <= 1,800`，`term.rs = 1,280`，`simd.rs = 981`）；`use super::*; = 0`；`*_fn.rs = 0`；仓内零入库第三方源码、零遗留 `*.profraw`/`lcov.info`/`*.o`；保护文件（`Cargo.toml`/`Cargo.lock` `71/71`/`plugins/rustc_codegen_utiny/Cargo.toml`/`crates/utiny-ir/src/ssa/inst.rs` `33/35`）相对 `main` 零 diff；`rustup default = stable-x86_64-unknown-linux-gnu`。


## 10. Track 9D 实测记录（2026-12-30）

### 10.1 关键改动与 3 项 P2 抛光

1. **`TEST-V2-W9-9C-SQLITE-01` 并行加速（`tests/v2_w9_track9c_corpus.rs`）**：通过 `std::thread::scope` 并行执行 4 个独立的 `sqlite3` 构建（`clang-18` x86_64、`utiny` x86_64、`aarch64-linux-gnu-gcc` ARM64、`utiny` ARM64），并修复 2 处 `clippy::needless_borrows_for_generic_args`（`Command::new(&utiny)` → `Command::new(utiny)`）。
   - 单测 `TEST-V2-W9-9C-SQLITE-01`：`277.54s` → **`101.11s`**（`-63.6%`，`/tmp/utiny-w9d-sqlite-par.log`，`stdout_bytes=488`，`EXIT=0`；`ref_x86=33.59s`、`utiny_x86=100.29s`、`ref_arm64=49.12s`、`utiny_arm64=100.63s`）。
   - `v2_w9_track9c_corpus` 2-test 套件（含 `nlohmann/json` ARM64）：`283.27s` → **`110.41s`**（`-61.0%`，`/tmp/utiny-w9d-tests.log`）。
2. **位域浮点全局初始化（`crates/utiny-frontend-c/src/c_v2/lower/global_init.rs`）**：修复未显式强转的 `float`/`double`/`long double` 位域全局初始化（其中 `_Bool` 位域先执行 `cv.is_nonzero()` 再判断 `is_finite()`，因此 `±inf` 求值为 `1`，与 `clang-18` 对齐）；其余非有限浮点（`inf`/`nan`）fail-closed 报 `E-C-INIT`。
   - **RED/GREEN**：`TEST-V2-W9-9D-BITFIELD-FLOAT-01`（`tests/v2_w9_track9d_coverage.rs`），RED `/tmp/utiny-w9d-red.log`（`EXIT=101`，`b1=0 raw=0 ...` vs `clang-18` `b1=1 raw=1 ...`），GREEN `/tmp/utiny-w9d-green.log`（`EXIT=0`，`2.06s`）。
3. **Rust 插件 `llvm.x86.xgetbv` 目标架构守卫（`plugins/rustc_codegen_utiny/src/intrinsics/simd.rs:442-451`）**：非 `Arch::X86 | Arch::X86_64` 目标 fail-closed 调 `dcx().fatal(...)`（使用 `nightly-2026-12-28` 的 `rustc_target::spec::Arch` 枚举与 `.desc()`，非 `.as_ref()`）。
4. **文档勘误（本文件 §9.3）**：修正 `sema/stmts/dataflow.rs:704,1034` 引用（该处仅在 `UnaryOp::AddrOf` 下剥离 `Paren`/`Member`）及 `sqlite3` `stdout_bytes`/耗时注释。

### 10.2 覆盖率提升（clean from-scratch `llvm-cov`）

新增真实行为与错误路径测试（零空壳填充、零 `crates/*/src` 凑数编辑，均 in-process 调用 `Session` / `utiny-ir` 公共 API）：
- `tests/v2_w9_track9d_coverage.rs`：`15` 个测试（`TEST-V2-W9-9D-BITFIELD-FLOAT-01` 与 `TEST-V2-W9-9D-COV-*`）
- `crates/utiny-ir/tests/v2_w9_track9d_ir.rs`：`2` 个测试（`TEST-V2-W9-9D-IR-TYPES-01`、`TEST-V2-W9-9D-IR-LINKER-01`）

| 指标 | Track 9D 基线（`/tmp/utiny-w9d-baseline-lcov.info`） | Track 9D 终态（`/tmp/utiny-w9d-lcov.info`） | 变化 |
|---|---|---|---|
| **LH / LF** | `66,958 / 75,163`（**`89.0837%`**） | **`67,848 / 75,163`（`90.2678%`）** | **`+890 / +0`（`+1.1841 pp`）** |
| **DA** | `66,566 / 74,125`（**`89.8024%`**） | **`67,488 / 74,125`（`91.0462%`）** | **`+922 / +0`（`+1.2438 pp`）** |

按模块 LH/LF 增量（`/tmp/utiny-w9d-lcov.info` vs `/tmp/utiny-w9d-baseline-lcov.info`）：

| 模块 | 基线 | 终态 | 增量 |
|---|---|---|---|
| `crates/utiny-frontend-c/src/c_v2/lower/expr/builtins.rs` | `2065/2410` (`85.7%`) | `2342/2410` (`97.2%`) | `+277` |
| `crates/utiny-frontend-c/src/c_v2/lower/expr/ops.rs` | `787/937` (`84.0%`) | `904/937` (`96.5%`) | `+117` |
| `crates/utiny-frontend-c/src/preproc/macro_expand.rs` | `850/1019` (`83.4%`) | `935/1019` (`91.8%`) | `+85` |
| `crates/utiny-bridge-python/src/ssa_lower/func_emit.rs` | `1718/1963` (`87.5%`) | `1767/1963` (`90.0%`) | `+49` |
| `crates/utiny-frontend-c/src/c_v2/sema/const_eval.rs` | `940/1138` (`82.6%`) | `989/1138` (`86.9%`) | `+49` |
| `crates/utiny-driver/src/workspace/manifest.rs` | `446/533` (`83.7%`) | `495/533` (`92.9%`) | `+49` |
| `crates/utiny-frontend-c/src/c_v2/lower/expr/mod.rs` | `1075/1287` (`83.5%`) | `1110/1287` (`86.2%`) | `+35` |
| `crates/utiny-frontend-c/src/c_v2/lower/stmt/mod.rs` | `717/829` (`86.5%`) | `749/829` (`90.3%`) | `+32` |
| `crates/utiny-bridge-python/src/ssa_lower/mod.rs` | `1044/1243` (`84.0%`) | `1072/1243` (`86.2%`) | `+28` |
| `crates/utiny-frontend-c/src/preproc/directives.rs` | `1000/1133` (`88.3%`) | `1028/1133` (`90.7%`) | `+28` |
| `crates/utiny-ir/src/ssa/types.rs` | `265/317` (`83.6%`) | `292/317` (`92.1%`) | `+27` |
| `crates/utiny-driver/src/compile.rs` | `131/156` (`84.0%`) | `154/156` (`98.7%`) | `+23` |
| `crates/utiny-frontend-c/src/c_v2/lower/expr/lvalue.rs` | `634/722` (`87.8%`) | `656/722` (`90.9%`) | `+22` |
| `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs` | `1647/2008` (`82.0%`) | `1661/2008` (`82.7%`) | `+14` |
| `crates/utiny-driver/src/artifact_io.rs` | `905/1079` (`83.9%`) | `919/1079` (`85.2%`) | `+14` |
| `crates/utiny-driver/src/abi_manifest.rs` | `109/133` (`82.0%`) | `120/133` (`90.2%`) | `+11` |
| `crates/utiny-frontend-c/src/c_v2/sema/exprs.rs` | `1064/1210` (`87.9%`) | `1074/1210` (`88.8%`) | `+10` |
| `crates/utiny-frontend-c/src/c_v2/lower/mod.rs` | `1698/1955` (`86.9%`) | `1706/1955` (`87.3%`) | `+8` |
| `crates/utiny-backend-llvm/src/emit/fmt.rs` | `220/252` (`87.3%`) | `225/252` (`89.3%`) | `+5` |
| `crates/utiny-frontend-c/src/c_v2/sema/stmts/dataflow.rs` | `992/1084` (`91.5%`) | `995/1084` (`91.8%`) | `+3` |
| `crates/utiny-frontend-c/src/c_v2/types.rs` | `738/790` (`93.4%`) | `740/790` (`93.7%`) | `+2` |
| `crates/utiny-frontend-c/src/c_v2/sema/decls.rs` | `1765/2005` (`88.0%`) | `1766/2005` (`88.1%`) | `+1` |
| `crates/utiny-frontend-c/src/preproc/lexer.rs` | `921/1020` (`90.3%`) | `922/1020` (`90.4%`) | `+1` |
| `crates/utiny-ir/src/ssa/linker.rs` | `517/607` (`85.2%`) | `518/607` (`85.3%`) | `+1` |
| `crates/utiny-bridge-python/src/ast_bridge/types_scope.rs` | `317/353` (`89.8%`) | `318/353` (`90.1%`) | `+1` |
| `crates/utiny-backend-llvm/src/toolchain/probe_cache.rs` | `863/955` (`90.4%`) | `861/955` (`90.2%`) | `-2` |

### 10.3 测试中发现的待办缺陷（记录供 Track 9E 跟踪，9D 未越界修改）

1. **`__builtin_huge_val` / `__builtin_huge_valf` / `__builtin_inf` / `__builtin_inff` / `__builtin_nan` / `__builtin_nanf` 缺语义与降低实现**：`crates/utiny-frontend-c/src/preproc/directives.rs:1438-1443` 的 `__has_builtin` 宣称支持上述非 `l` 变体内建，但 `c_v2/sema/exprs.rs` 与 `c_v2/lower/expr/builtins.rs` 尚未实现；调用 `__builtin_infl()` / `__builtin_nanl("")` 等未实现内建会落入 `inttoptr i32 0 to ptr` 间接调用并在运行时 SIGSEGV（`TEST-V2-W9-9D-COV-C-BUILTINS-01` 暂以 `1.0L / 0.0L`、`0.0L / 0.0L` 校验 `long double` 分类内建）。
2. **指数级宏展开在触达 `MAX_EXPAND_STEPS = 200_000` 前先耗尽内存/时间**：`E0(x) = x x; E1(x) = E0(E0(x)); ... E10(1)` 在单步参数展开期间呈指数增长，未受步数/token 上限及时截断。

### 10.4 全套门禁与棘轮实测

| 门禁 / 指标 | 结果 | 证据日志 |
|---|---|---|
| Clean `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w9d-lcov.info --fail-under-lines 90` | PASS（**`67,848 / 75,163 = 90.2678%` LH/LF**，**`67,488 / 74,125 = 91.0462%` DA**，`0 FAILED`）\* | `/tmp/utiny-w9d-cov.log` |
| `cargo fmt --all -- --check` + 插件 `rustfmt` + `gofmt -l` | PASS（`EXIT=0`） | `/tmp/utiny-w9d-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS（`0` warnings，`EXIT=0`） | `/tmp/utiny-w9d-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets` | PASS（**`143` unique suites / `0` dup / `1,101` passed / `0` failed / `0` ignored / `0 SKIP`**；`suite_sum=580.23s`，wall `~695s`；`v2_w9_track9c_corpus=110.41s`，`v2_w9_track9d_coverage=3.57s`，`v2_w9_track9d_ir=0.00s`）\* | `/tmp/utiny-w9d-tests.log` |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`, `SYSROOT_LIB`, `CARGO_INCREMENTAL=0`） | PASS（**`23/23 PASS` / `0 SKIP` / `0` warnings**，`118.83s`，`EXIT=0`） | `/tmp/utiny-w9d-plugin.log` |
| `bash scripts/self-check.sh` | PASS（**`4/4 PASS`**，`EXIT=0`） | `/tmp/utiny-w9d-selfcheck.log` |

\* 注：clean `llvm-cov` 与全量 `cargo test --workspace` 均超过工具单次 `~600s` 等待上限，均已等待原进程自然完成（无并发重叠、无跳过）；`target/llvm-cov-target` 与 `*.profraw` 已于测量完成后立即清理。

- **棘轮与卫生核验**：`crates/*/src = 145 <= 150`（最大 `crates/utiny-frontend-c/src/c_v2/mod.rs = 2,710 <= 2,720`）；`plugins/*/src = 10`（最大 `plugins/rustc_codegen_utiny/src/intrinsics/mod.rs = 1,647 <= 1,800`）；`use super::*; = 0`；`*_fn.rs = 0`；保护文件（`Cargo.toml`/`Cargo.lock` `71/71`/`plugins/rustc_codegen_utiny/Cargo.toml`/`crates/utiny-ir/src/ssa/inst.rs` `33/35`）相对 `main` 零 diff；`target/llvm-cov-target` 已删除；仓内零遗留 `*.profraw`/`lcov.info`/非缓存 `*.o`；`rustup default = stable-x86_64-unknown-linux-gnu`。

## 11. Track 9E 实测记录与 Wave 9 收口总结（2026-12-30）

基线提交：`feat/v2-wave9 @ 9fe9542`。本轨严格遵循“剖析先行 → 移除 100% 探针 → 针对唯一主导热点零 `Cargo.lock` 精准优化 → 空闲 BEFORE/AFTER + SHA256 逐字节等价 → 全套终门禁”。

### 11.1 分阶段耗时剖析（临时探针已 100% 移除，`/tmp/utiny-w9e-profile.log`）

| 阶段 | `kernel/sysctl.c` (`-O2 --full --jobs 1`) | `sqlite3.c` (`-O2 --full --jobs 1`) |
|---|---|---|
| `preproc` 总计（含 `entry_lex`/`process_tokens`/`unused_warn`） | **`1,225.09 ms`（`38.6%`）**（`forced=2.66`, `entry_lex=2.23`, `process_tokens=1,181.94`, `unused_warn=15.41`; `out_toks=901,716`, `inc_files=850`） | `555.12 ms`（`1.4%`）（`forced=0.29`, `entry_lex=288.07`, `process_tokens=235.08`, `unused_warn=0.00`; `out_toks=676,858`, `inc_files=130`） |
| ├ `lex_all`（含头文件与 `##` 重词法） | `228.80 ms`（`7,738` calls） | `304.21 ms`（`3,127` calls） |
| ├ `chunk_fast` / `chunk_clone`（`pending_chunk`） | `7.77 ms` / `21.53 ms`（非热点） | `2.65 ms` / `22.26 ms`（非热点） |
| └ `flush_expand`（`macro_expand.rs`） | **`866.76 ms`**（`2,751` calls / `304,219` toks；`2,849 ns/tok`） | `171.65 ms`（`2,824` calls / `587,648` toks；`292 ns/tok`） |
| &nbsp;&nbsp;&nbsp;├ `paste` / `args` / `inst_calls` | `13.78 ms` (`6,935`) / `27.25 ms` (`23,402`) / `61,053` | `4.42 ms` (`4,459`) / `7.82 ms` (`19,787`) / `28,294` |
| &nbsp;&nbsp;&nbsp;└ **`set_exp`（`set_expansion_from`）** | **`292.56 ms`**（**`695,771` calls / `2,792,936` `Arc::make_mut` walks**） | `25.19 ms`（`120,987` calls / `199,013` walks） |
| `parse`（`convert_pp_tokens` + `parse_body`） | `335.23 ms`（`91.83` + `217.89`） | `248.52 ms`（`69.37` + `163.39`） |
| `sema` | `337.77 ms` | `320.76 ms` |
| `lower + verify` | `119.70 ms`（`111.13` + `8.49`） | `470.89 ms`（`408.79` + `62.03`） |
| **`drop`（释放 `checked`/`parsed`/`pp.tokens`）** | **`324.58 ms`（`10.2%`）** | `90.97 ms`（`0.2%`） |
| `backend_emit`（`ssa_opt` + `llvm_emit`） | `45.87 ms` + `7.76 ms`（`ir=465,702 B`） | `3,926.69 ms` + `152.26 ms`（`ir=7,724,333 B`）\* |
| `clang_obj`（外部 `clang -O2`） | `330.06 ms`（`obj=31,408 B`） | `32,647.74 ms`（`80.7%`, `obj=1,572,152 B`） |
| **端到端总墙钟** | **`3,177.27 ms`** | **`40,477.33 ms`** |

\* 注：`sqlite3.c` 的 `ssa_passes(rounds=4)` 明细为 `simplify-cfg:576.35ms(4) sroa:40.27ms(4) mem2reg:472.09ms(4) inst-combine:215.54ms(4) const-prop:224.15ms(4) cse:550.98ms(4) licm:423.46ms(4) dce:804.45ms(4) inline:499.60ms(4) | verify=53.79ms`。相比之下，`pending_chunk` 仅占 `0.7%`（`21.53 ms`），**实测证实唯一主导非 `clang` 热点为 `kernel/sysctl.c` 的宏溯源链 `set_expansion_from` 重复 `Arc::make_mut` 克隆及连带 `drop` 释放风暴**（每 token 耗时较 `sqlite3.c` 高近 10 倍）。全部临时探针已于进入优化前通过 `git checkout -- .` 100% 清除。

### 11.2 零 `Cargo.lock` 精准优化与确定性证明

1. **改动位置**：
   - `crates/utiny-frontend-c/src/preproc/lexer.rs`（`1,401` LOC）：新增 `provenance_depth_capped`（`L318`）、`chain_len_capped`（`L332`）、`strip_expansion_from`（`L346`）、`clone_spine_append`（`L357`）、`set_expansion_from_cached`（`L395`），并更新 `set_expansion_from_arc`（`L385`）与 `set_expansion_from`（`L430`）。在分配 `outer_arc` 或调用 `Arc::make_mut` 之前先执行只读深度检查（已达 `MAX_PROVENANCE_DEPTH = 8` 时零分配立即返回）；在单次宏展开内复用 `outer_arc` 与容量上限 `PROV_CACHE_CAP = 16` 的 `(Arc<PpLocation>, Arc<PpLocation>)` 不可变溯源脊共享缓存。
   - `crates/utiny-frontend-c/src/preproc/macro_expand.rs`（`1,333` LOC）：在 `instantiate_body`（`L715`/`L811`/`L831`/`L866`/`L924`）对全部参数替换与 `##` 拼接路径切换至 `set_expansion_from_cached`（保留 `use super::*; = 0`，无新依赖）。
2. **确定性与等价性保证**：
   - 无任何无序哈希迭代；缓存键采用 `Arc::ptr_eq`，仅针对生命周期内被强引用钉住的不可变 `PpLocation` 脊节点复用结果；
   - 每个 `PpLocation` 的值与链表顺序 `[innermost -> ... -> outermost]` 及 `MAX_PROVENANCE_DEPTH = 8` 截断规则与原实现逐字段 100% 一致，仅消除冗余堆拷贝与连带释放开销。
3. **回归测试**：新增 `tests/v2_w9_track9e_perf.rs`（`270` LOC，`TEST-V2-W9-9E-PERF-01`），覆盖 12 层宏嵌套、`##`、`#` 与宏内诊断溯源，断言 `--full --jobs 1`（两次）、增量 `--jobs 1`、`--full --jobs 4`、增量 `--jobs 4` 五次构建的 `.o` 字节与 JSON 诊断（含 `W-UNUSED-PARAM`、`W-C11-IMPLICIT-NARROWING` 及 `"in expansion of macro"` 溯源，零丢失警告）完全一致。
4. **文档勘误（Track 9D 审计 `P2-3`）**：同步修正本文件 §10.1（区分单测 `277.54s -> 101.11s` 与 2-test 套件 `283.27s -> 110.41s`，及 `_Bool` 位域先 `is_nonzero()` 再 `is_finite()`）与 §10.3（`directives.rs:1438-1443` 非 `l` 变体内建名）。

### 11.3 空闲环境 BEFORE/AFTER 基准与 `.o` SHA256 逐字节等价

| 基准项（release `utiny`，隔离硬链目录，未触碰 `/tmp/utiny-corpus/`） | BEFORE（`/tmp/utiny-w9e-bench-before.log`） | AFTER（`/tmp/utiny-w9e-bench-after.log`） | 变化 / 加速比 | 产物字节与 SHA256 校验 |
|---|---|---|---|---|
| `Linux v6.6.70` 24-TU `-O2` **`w=1`** | `wall=35.110s` (`sum=35.018s`) | **`wall=32.710s`** (`sum=32.599s`) | **`-6.8%` (`1.07x`)**（vs 5B `52.394s`：`1.60x`） | `183,128 B`；`24/24 IDENTICAL`（`598891f0794e5762...`） |
| `Linux v6.6.70` 24-TU `-O2` **`w=4`** | `wall=9.330s` (`sum=36.090s`) | **`wall=8.191s`** (`sum=30.846s`) | **`-12.2%` wall / `-14.5%` sum（`1.14x` wall / `1.17x` sum）**（vs 5B `13.555s`：`1.65x`；vs 8B-fix `8.992s`：`-8.9%`） | `183,128 B`；`24/24 IDENTICAL`（`w=1 == w=4`） |
| 其中 `kernel/sysctl.c`（`w=1` / `w=4`） | `3.46s` / `4.68s` | **`2.78s` / `2.90s`** | **`-19.7%` (`1.24x`) / `-38.0%` (`1.61x`)** | `31,408 B`；`sha256=024b79a7dde15b1a` |
| `sqlite3.c` release `--emit obj -O2` | `wall=39.312s` | `wall=39.148s` | `-0.4%`（`clang_obj` 占 ~80%，符合预期） | `1,572,152 B`；`IDENTICAL`（`aeb50f61ff4a78b0...`） |

SHA256 逐文件校验：`diff -u /tmp/utiny-w9e-linux-before.sha256 /tmp/utiny-w9e-linux-after.sha256` 与 `diff -u /tmp/utiny-w9e-sqlite-before.sha256 /tmp/utiny-w9e-sqlite-after.sha256` 均为空（`EXIT=0`）；综合摘要 `598891f0794e5762dfcf97f5b7f15aa718b76fe98fa0309e0d09c0b77261f0d1`（Linux 24-TU）与 `aeb50f61ff4a78b0cb818202f4230b40f07ffaf76f20026687b5abb1f1fecc8e`（`sqlite3.c`）。

### 11.4 Wave 9 终门禁结果（全部串行无重叠）

| 门禁 / 指标 | 结果 | 证据日志 |
|---|---|---|
| `cargo fmt --all -- --check` + 插件 `rustfmt` + `gofmt -l` + `bash -n` | PASS（`EXIT=0`） | `/tmp/utiny-w9e-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS（`0` warnings，`EXIT=0`） | `/tmp/utiny-w9e-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets` | PASS（**`144` unique suites / `0` dup / `1,102` passed / `0` failed / `0` ignored / `0 SKIP`**，`suite_sum=576.07s`，`WALL_SECS=578s`，`EXIT=0`） | `/tmp/utiny-w9e-tests.log` |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`, `SYSROOT_LIB`, `CARGO_INCREMENTAL=0`） | PASS（**`23/23 PASS` / `0 SKIP` / `0` warnings**，`118.67s`，`EXIT=0`） | `/tmp/utiny-w9e-plugin.log` |
| `9/9` 仓外 C 语料（release `utiny`：`cjson`/`xxhash`/`lz4`/`expat`/`libuv`/`musl`/`busybox`/`zlib`/`sqlite3`） | PASS（**`passed=9 failed=0`**，`EXIT=0`） | `/tmp/utiny-w9e-corpus.log` |
| Clean `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w9e-lcov.info --fail-under-lines 90` | PASS（**`67,962 / 75,275 = 90.2850%` LH/LF**，**`67,598 / 74,234 = 91.0607%` DA**，`144` suites / `1,102` passed / `0` failed / `0` ignored）\* | `/tmp/utiny-w9e-cov.log` + `/tmp/utiny-w9e-lcov.info` |
| `bash scripts/self-check.sh`（于 `INSTANCE.md` 同步后复跑） | PASS（**`4/4 PASS`**，`EXIT=0`） | `/tmp/utiny-w9e-selfcheck.log` |

\* 注：`cargo llvm-cov` 超过单次 `~600s` 工具等待窗，已等待原 PID `2779511` 自然退出并生成完整 `/tmp/utiny-w9e-lcov.info`（`Finished report saved to /tmp/utiny-w9e-lcov.info`），`target/llvm-cov-target` 与 `*.profraw` 已随后立即清除（外层包装未回写 `EXIT=`，不伪造该行）。

- **棘轮与卫生核验**：`crates/*/src` `.rs = 145 <= 150`（外加外置 `analyzer.go`，总 `103,374` LOC，最大 `c_v2/mod.rs = 2,710 <= 2,720`，`lexer.rs = 1,401`，`macro_expand.rs = 1,333`）；`plugins/*/src = 10`（`9,056` LOC，最大 `intrinsics/mod.rs = 1,647 <= 1,800`）；`use super::*; = 0`；`*_fn.rs = 0`；保护文件（`Cargo.toml` / `Cargo.lock` `71/71` / `plugins/rustc_codegen_utiny/Cargo.toml` / `crates/utiny-ir/src/ssa/inst.rs` `33/35`）相对 `main` 零 diff；零入库第三方源码、零 `target/llvm-cov-target`、零仓内 `*.profraw`/`lcov.info`/非缓存 `*.o`；`rustup default = stable-x86_64-unknown-linux-gnu`。

### 11.5 `AC-W9-01..09` 最终收口核对表

| ID | 状态 | 核心证据锚点 |
|---|---|---|
| `AC-W9-01` | ✅ 完成（9A） | §7，`ca1a815`：`crates/*/src` `.rs = 145 <= 150`、`<= 2,720`、`plugins/*/src` `<= 1,800`、`gofmt` 通过、符号 100% 守恒 |
| `AC-W9-02` | ✅ 完成（9B/9B-fix） | §8，`95ca620` / `44210d7`：`global_init.rs` 非常量发 `E-C-INIT`、`TEST-V2-W9-9B-01/04` |
| `AC-W9-03` | ✅ 完成（9B/9B-fix） | §8，`95ca620` / `44210d7`：`InlineHint` 全链路贯通、`InlinePass` 跨轮累积预算 `16/256` + `reset_state()`、`TEST-V2-W9-9B-02/03` |
| `AC-W9-04` | ✅ 完成（9C/9D/9E） | §9/§10/§11：`sqlite3 3.49.2`（`261,463` LOC）x86_64 & ARM64 `BYTE_IDENTICAL` `488 B` + `9/9` C 语料 `/tmp/utiny-w9e-corpus.log` |
| `AC-W9-05` | ✅ 完成（9C） | §9，`3299698`：盘上 `cpp/fmt` (`106 B`) & `nlohmann/json` (`171 B`) ARM64 `BYTE_IDENTICAL` |
| `AC-W9-06` | ✅ 完成（9C/9E） | §9/§11：`blake3-1.8.9` + `crc32fast-1.5.6` `BYTE_IDENTICAL` (`820 B`)；插件 **`23/23 PASS` / `0 SKIP` / `0` warnings** `/tmp/utiny-w9e-plugin.log` |
| `AC-W9-07` | ✅ 完成（9D/9E） | §10/§11：clean `llvm-cov` **`90.2850%` LH/LF**（`67,962/75,275`）、**`91.0607%` DA**（`67,598/74,234`） `/tmp/utiny-w9e-lcov.info` |
| `AC-W9-08` | ✅ 完成（9E） | §11：`set_expansion_from` / `set_expansion_from_cached` 优化、Linux 24-TU `-O2` `w=4 9.330s → 8.191s (-12.2%)`、`24/24` + `sqlite3` SHA256 `IDENTICAL`、`TEST-V2-W9-9E-PERF-01` |
| `AC-W9-09` | ✅ PASS（已签核并合入 `main`） | 保护文件零 diff（`inst.rs = 33/35`）、零入库第三方源码、五轨门禁与 `self-check.sh` `4/4 PASS`（`/tmp/utiny-w9-merge-selfcheck.log`）；全分支终审 `a1d78aa9` 结论 `PASS WITH NOTES (0 P0 / 0 P1 / 4 P2)`，已修正 `P2-1`（`13.555 / 8.191 = 1.6549`，四舍五入修正为 `1.65x`）并获用户签核，fast-forward 合入 `main` |

Wave 9 五轨及全分支终审收口（`a1d78aa9`，`PASS WITH NOTES 0 P0 / 0 P1 / 4 P2`，含 `P2-1` 加速比舍入修正至 `1.65x`）已获用户签核并 fast-forward 合入 `main`。
