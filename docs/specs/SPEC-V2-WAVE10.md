# SPEC-V2-WAVE10 · UTinyCompiler Wave 10 主计划规格（10A → 10B → 10C → 10D → 10E）

- **状态**：已批准并 fast-forward 合入 `main`（2026-12-30；全分支独立只读终审 `0 P0 / 0 P1 / 3 P2`，3 项文档 P2 已收口；经用户对话框签核合入）
- **基线提交**：`main @ a01c5f5d06b1b35241896ae41a7aeea52c8f7a4e`（短 SHA：`a01c5f5`）
- **上游规格**：[SPEC-V2-WAVE9](./SPEC-V2-WAVE9.md)、[SPEC-V2-WAVE8](./SPEC-V2-WAVE8.md)、[SPEC-V2-WAVE7](./SPEC-V2-WAVE7.md)、[SPEC-V2-WAVE6](./SPEC-V2-WAVE6.md)、[SPEC-V2-WAVE5](./SPEC-V2-WAVE5.md)、[SPEC-V2-WAVE4](./SPEC-V2-WAVE4.md)、[SPEC-V2-REBUILD](./SPEC-V2-REBUILD.md)、[SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md)、[constitution.md](./constitution.md)（C11、R2 TDD、R5 零 `Cargo.lock` 变更）
- **执行原则**：宪法 **C11「每一行代码都是负担」**、严格 TDD（R2，红态先于实现）、零虚假标准库/零入库第三方源码、零未经批准依赖变更（R5）、严禁修改 `/tmp/utiny-corpus/`。

## 1. 背景与定量基线（`main @ a01c5f5`，2026-12-30）

Wave 9（`9A → 9B/9B-fix → 9C → 9D → 9E` 及终审收口）已合入 `main @ a01c5f5`，现行实测基线如下：

- **文件与代码规模**：
  - `crates/*/src = 145/150` `.rs` 文件（`101,725` `.rs` + `1,649` `crates/utiny-bridge-go/src/analyzer.go` = **`103,374`** 总 LOC）。
  - `crates/*/src` Top-3 单文件：`crates/utiny-frontend-c/src/c_v2/mod.rs = 2,710`、`crates/utiny-frontend-c/src/c_v2/lower/expr/builtins.rs = 2,683`、`crates/utiny-frontend-c/src/c_v2/lower/mod.rs = 2,636`（其后 `global_init.rs = 2,535`、`sema/decls.rs = 2,513`）。
  - `plugins/*/src = 10` `.rs` 文件（**`9,056`** LOC；最大单文件 `plugins/rustc_codegen_utiny/src/intrinsics/mod.rs = 1,647 <= 1,800`）。
- **测试与语料基线**：`144` suites / **`1,102` passed** / `0` failed / `0` ignored；nightly 插件 **`23/23 PASS`**（`0 SKIP`、`0` warnings）；仓外 C 语料 **`9/9 PASS`**（含锁定版 `sqlite3 3.49.2`）。
- **干净覆盖率基线**（`/tmp/utiny-w9e-lcov.info`）：**`90.2850%` LH/LF（`67,962 / 75,275`）** / **`91.0607%` DA（`67,598 / 74,234`）**。
- **空闲性能基线**（`Linux v6.6.70` 24-TU `-O2`）：`w=1 32.710s / w=4 8.191s`（较 Wave 5B `13.555s` 达 **`1.65x`**，产物 `183,128 B`）。
- **IR、依赖与卫生**：`crates/utiny-ir/src/ssa/inst.rs = 33/35` 变体、`Cargo.lock = 71/71` 外部 crates（共 `88` 个 `[[package]]` 条目，含 `17` 个 workspace 成员）、`use super::*; = 0`、`*_fn.rs = 0`、`rustup default = stable-x86_64-unknown-linux-gnu`。

## 2. R5 与宪法硬约束（2026-12-30）

| 约束项 | 范围与阈值 | 第三方 `Cargo.lock` 影响 | 状态 |
|---|---|---|---|
| 第三方依赖清单冻结 | `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml`：`0` diff（`71/71` 外部 crates） | `0` | **硬约束（R5）** |
| `inst.rs` 变体上限 | `crates/utiny-ir/src/ssa/inst.rs`：`33/35`（`0` 新增 `Inst` 变体） | `0` | **硬约束** |
| 零入库第三方源码 | 所有外部语料严格隔离存于 `/tmp/utiny-corpus/`（锁定上游 SHA，禁止修改 `/tmp/utiny-corpus/`） | `0` | **硬约束** |
| 源文件数与单文件棘轮 | `crates/*/src <= 150` `.rs` 文件（10A：`145 → 147`，10B：`147 → 148`）；max `crates/*/src <= 2,720` LOC；max `plugins/*/src <= 1,800` LOC | `0` | **硬约束** |
| 代码与仓库卫生 | `use super::*; = 0`、`*_fn.rs = 0`、仓内零遗留 `*.profraw`/`lcov.info`/`*.o`（输出至 `/tmp/utiny-w10*-lcov.info` 并删 `target/llvm-cov-target`）、`rustup default = stable-x86_64-unknown-linux-gnu` | `0` | **硬约束** |

## 3. 五轨路线图与任务分解（`10A → 10B → 10C → 10D → 10E`，2026-12-30 用户签核）

### Track 10A：`builtins.rs` 无损拆分（`+2` → `147/150`）、4 项真实缺陷修复与微抛光

- **无损领域拆分（`+2` `.rs` 槽位 → `147/150`）**：
  - 将 `crates/utiny-frontend-c/src/c_v2/lower/expr/builtins.rs`（`2,683` LOC）按职责无损拆分为 `builtins/{mod,atomics,float_meta}.rs`（显式导入，零 `use super::*;`，零 `*_fn.rs`，符号与测试计数 100% 守恒，单文件远低于 `2,720` LOC）。
- **Bug 1（`__has_builtin` 完整闭环 + 未知 `__builtin_*` 改发 `E-C-UNDEF`）**：
  - 实现并同步在 `preproc/directives.rs` `__has_builtin` 表中登记 4 个 `l` 变体（`__builtin_huge_vall`、`__builtin_infl`、`__builtin_nanl`、`__builtin_fabsl`）及现行 `directives.rs:1390-1487` 已宣称但缺失语义/降低闭环的全部 14 个内建名（`__builtin_huge_val{,f}`、`__builtin_inf{,f}`、`__builtin_nan{,f}`、`__builtin_fabs{,f}`、`__builtin_bzero`、`__builtin_expect_with_probability`、`__builtin_assume_aligned`、`__builtin_launder`、`__builtin_classify_type`、`__builtin_bit_cast`）；
  - 在 `crates/utiny-frontend-c/src/c_v2/sema/const_eval.rs` 补齐浮点内建常量求值；
  - 移除 `crates/utiny-frontend-c/src/c_v2/sema/exprs.rs:644-646` 对未知 `__builtin_*` 的静默放行（原返回 `CTypeArena::ERROR` 后落入 `inttoptr 0` 运行时 SIGSEGV），改为发射 **`E-C-UNDEF`**。
- **Bug 2（指数级宏展开 DoS 防护）**：
  - 在 `crates/utiny-frontend-c/src/preproc/macro_expand.rs` 与 `directives.rs` 引入共享 `steps` 计数器与 `MAX_EXPAND_TOKENS` 预算，在调用 `try_expand_macro` **之前**执行预算检查，一旦超限立即跳出展开循环并仅发射单条诊断（瞬间阻断 `E20(1)` 指数爆炸，同时相对 Linux kernel 与 `sqlite3.c` 保留 `>= 10x` 余量）。
- **Bug 3（C11 §6.3.1.4p1 位域浮点范围校验）**：
  - 在 `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs:1089-1115` 中先向零截断（`v.trunc()`），再按 `f.ty` 的精确 `int_bit_width` 与符号性执行精确 2 的幂边界检查（严禁使用 `i64::MAX as f64` 等有损转换），越界浮点统一发射 **`E-C-INIT`**。
- **Bug 4 与微抛光**：
  - 标量指针 `CompoundLiteral`（如 `(int *){ &g }`）直接降低，消除冗余 `.compound.N` 间接层；
  - 收紧 `is_ptr_preserving_cast` 为精确指针位宽比较（`(int *)(unsigned __int128)&g` 发 **`E-C-INIT`**，与 `clang-18` 对齐）；
  - `crates/utiny-frontend-c/src/preproc/lexer.rs:411-420` 在 `chain_len_capped` 缓存命中时跳过冗余写回；
  - `macro_expand.rs` 去重 4 处重复 `call_loc_arc.get_or_insert_with`；
  - `crates/utiny-frontend-c/src/c_v2/sema/stmts/dataflow.rs` 统一 `Assign` 与 `AddrOf` 的 `unwrap_paren_member`；
  - `tests/v2_w9_track9d_coverage.rs` 收紧 3 处断言与注释（`:679-695`、`:797-804`、`:884-889`）。

### Track 10B：中端 `mem_opt`（Store-to-Load Forwarding + DSE）与 `utiny-db` 单 TU 头文件闭包失效精度（`+1` → `148/150`）

- **新增 `crates/utiny-ir/src/ssa/passes/mem_opt.rs`（`+1` `.rs` 槽位 → `148/150`，`inst.rs = 33/35`）**：
  - 实现保守、基本块内（intra-block）、别名安全的 **Store-to-Load Forwarding** 与 **Dead Store Elimination (DSE)**；
  - 严格尊重 `volatile`、原子访存、函数调用、`Memcpy`/`Memset`/`InlineAsm` 内存屏障，以及逃逸或潜在别名指针。
- **`utiny-db` 单 TU 头文件闭包精度收敛（`0` 新增 `.rs` 槽位）**：
  - 将 `parse_unit` 的失效粒度从全工作区 `ws.headers` 收敛为各 TU 实际 `#include` 依赖闭包；
  - 完整保留 `-D`/`-I`/`forced_includes` 失效语义以及所有诊断与警告，严格满足增量/并行与 `--full --jobs 1` 等价。

### Track 10C：重型多语言与跨架构仓外语料扩充（零入库第三方源码）

- **新增锁定版 C 语料（`fetch-corpus.sh` `10/10 → 12/12`，`v2-native-corpus.sh` `9/9 → 11/11`）**：
  - **`zstd v1.5.7`**（`f8745da6ff1ad1e7bab384bd1f9d742439278e99`）与 **`lua v5.4.7`**（`1ab3208a1fceb12fca8f24ba57d6e13c5bff15e3`），均隔离存 `/tmp/utiny-corpus/`，完成 x86_64 与 ARM64 `qemu-aarch64-static` 差分验证（`BYTE_IDENTICAL`）。
- **零下载 ARM64 核心子系统验证**：
  - 复用盘上 **`musl 1.2.5`** 与 **`busybox 1.36.1`** 核心子系统，在 `qemu-aarch64-static` 下完成 ARM64 交叉差分验证（`BYTE_IDENTICAL`、`0 SKIP`）。
- **离线 Rust 插件语料扩展（`rustc_codegen_utiny`，`23/23 → 25/25 PASS`）**：
  - 离线验证 **`object-0.41.1` + `memchr-2.8.4` + `hashbrown-0.17.2` + `indexmap-2.15.0`** 组合，以及 **`rayon-1.12.0` + `clap-4.6.10`** 组合（`debug` / `--release` / 隔离 SSA 优化归因，对比 stock `rustc` 达到 **`BYTE_IDENTICAL`**、`0 SKIP`、`0` warnings）。

### Track 10D：真测试冲刺干净覆盖率 `90.2850%` → `>= 91.0%` LH/LF

通过补强真实边界与错误路径测试（严禁空壳或为凑行数编辑 `crates/*/src`），将全工作区干净 `llvm-cov` LH/LF 提升至 **`>= 91.0%`**（内部目标 `>= 91.2%`）。重点加固模块：

- `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs`
- `crates/utiny-driver/src/parallel.rs`
- `crates/utiny-frontend-c/src/c_v2/lower/mod.rs`
- `crates/utiny-frontend-c/src/c_v2/mod.rs`
- `crates/utiny-frontend-c/src/c_v2/sema/decls.rs`
- `crates/utiny-bridge-cpp/src/compiler.rs`
- `crates/utiny-bridge-go/src/compiler.rs`
- `crates/utiny-frontend-c/src/c_v2/lower/stmt/labels.rs`
- `crates/utiny-bridge-python/src/ast_bridge/mod.rs`
- `crates/utiny-ir/src/ssa/verify/inst_checks.rs`

产物统一输出至 `/tmp/utiny-w10*-lcov.info` 并立即清理 `target/llvm-cov-target`。

### Track 10E：剖析门控性能核验、终门禁与 Wave 10 收口

- 在空闲环境下执行 `Linux v6.6.70` 24-TU `-O2` 与 `sqlite3.c` 的 BEFORE/AFTER 实测对比（仅对实测主导瓶颈采取零 `Cargo.lock` 改动，核验 `.o` SHA256 逐字节等价与增量/并行等价）；
- 跑通 `11/11` 仓外 C 语料、`25/25` nightly 插件（`0 SKIP`、`0` warnings）、干净 `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w10e-lcov.info --fail-under-lines 91`、`bash scripts/self-check.sh`（`4/4 PASS`）；
- 同步本规格实测章节与 [INSTANCE.md](../project/INSTANCE.md)（保持 `<= 80` 行）；
- 完成全分支独立终审（`0 P0 / 0 P1`）并获得**用户签核**后方可合入 `main`。

## 4. EARS 验收准则总表（`AC-W10-01..10`）

| ID | 归属 | EARS 准则 | 对应测试 ID / 证据 |
|---|---|---|---|
| `AC-W10-01` | 10A | WHEN 将 `builtins.rs`（`2,683` LOC）无损拆分为 `builtins/{mod,atomics,float_meta}.rs`, THEN `crates/*/src` SHALL 为 `147 <= 150` 且最大单文件 `<= 2,720` LOC、`use super::*; = 0`、`*_fn.rs = 0`，符号与测试计数 100% 守恒。 | `TEST-V2-W10-10A-SPLIT-*` + 布局/行数校验 |
| `AC-W10-02` | 10A | WHEN 编译调用 4 个 `l` 变体（`huge_vall`/`infl`/`nanl`/`fabsl`）、14 个缺失 `__has_builtin` 内建、浮点常量内建或未知 `__builtin_*`, THEN 18 项内建 SHALL 全部闭环可用且与 `__has_builtin` 一致、`const_eval.rs` 支持浮点内建常量求值、未知 `__builtin_*` SHALL 在 `sema/exprs.rs` 发 `E-C-UNDEF` 而非静默落入 `inttoptr 0` SIGSEGV。 | `TEST-V2-W10-10A-BUILTIN-*` |
| `AC-W10-03` | 10A | WHEN 预处理遇到指数级宏展开（如 `E20(1)`）, THEN `macro_expand.rs` + `directives.rs` SHALL 在 `try_expand_macro` 之前校验共享 `steps` 与 `MAX_EXPAND_TOKENS` 预算并立即跳出仅发单条诊断，同时相对 Linux kernel 与 `sqlite3.c` 保留 `>= 10x` 余量。 | `TEST-V2-W10-10A-PREPROC-*` |
| `AC-W10-04` | 10A | WHEN 执行位域浮点全局初始化、`CompoundLiteral` 标量指针初始化或超宽整型转指针全局初始化，及微抛光项（`lexer.rs`/`macro_expand.rs`/`dataflow.rs`/`tests/v2_w9_track9d_coverage.rs`）, THEN `global_init.rs` SHALL 按 `v.trunc()` 与精确 `int_bit_width` 发 `E-C-INIT`、`CompoundLiteral` 标量指针直降无冗余 `.compound.N`、`(int *)(unsigned __int128)&g` 发 `E-C-INIT`（对齐 `clang-18`），微抛光全部通过。 | `TEST-V2-W10-10A-INIT-*` / `TEST-V2-W10-10A-POLISH-*` |
| `AC-W10-05` | 10B | WHEN 对 `SsaModule<Verified>` 运行新增 `passes/mem_opt.rs`, THEN SHALL 执行保守块内别名安全的 Store-to-Load Forwarding 与 DSE，严格遵守 `volatile`/原子/调用/`Memcpy`/`Memset`/`InlineAsm`/逃逸别名屏障，`crates/*/src = 148 <= 150`、`inst.rs = 33/35`。 | `TEST-V2-W10-10B-MEMOPT-*` |
| `AC-W10-06` | 10B | WHEN 工作区中修改某个未被目标 TU `#include` 的头文件或修改其依赖头文件/`-D`/`-I`/`forced_includes`, THEN `utiny-db` 的 `parse_unit` SHALL 仅按该 TU 实际头文件闭包失效并保留全部诊断/警告，且与 `--full --jobs 1` 严格等价。 | `TEST-V2-W10-10B-DB-*` |
| `AC-W10-07` | 10C | WHEN 通过 `fetch-corpus.sh`（`12/12`）与 `v2-native-corpus.sh`（`11/11`）验证锁定版 `zstd v1.5.7` 与 `lua v5.4.7`（x86_64 + ARM64）及零下载 ARM64 `musl 1.2.5` + `busybox 1.36.1` 核心子系统, THEN 全部差分 SHALL 达到 `BYTE_IDENTICAL`（`0 SKIP`、零入库第三方源码、不修改 `/tmp/utiny-corpus/`）。 | `TEST-V2-W10-10C-C-*` / `TEST-V2-W10-10C-ARM64-*` |
| `AC-W10-08` | 10C | WHEN 使用 `rustc_codegen_utiny` 离线构建并实跑 `object-0.41.1`+`memchr-2.8.4`+`hashbrown-0.17.2`+`indexmap-2.15.0` 以及 `rayon-1.12.0`+`clap-4.6.10`（`debug`/`--release`/隔离 SSA 归因）, THEN SHALL 全部达到 `BYTE_IDENTICAL`（`25/25 PASS`、`0 SKIP`、`0` warnings）。 | `TEST-V2-W10-10C-RUST-*` |
| `AC-W10-09` | 10D | WHEN 补强 10 个重点模块的真实边界与错误路径测试, THEN 全工作区干净 `llvm-cov` LH/LF SHALL `>= 91.0%`（目标 `>= 91.2%`），输出至 `/tmp/utiny-w10*-lcov.info` 并及时清理 `target/llvm-cov-target`。 | `TEST-V2-W10-10D-COV-*` + `llvm-cov` 报告 |
| `AC-W10-10` | 10E / 全局 | WHEN Wave 10 收口申请合入 `main`, THEN `Cargo.toml`/`Cargo.lock`（`71/71`）/`plugins/rustc_codegen_utiny/Cargo.toml` 零 diff、`inst.rs = 33/35`、空闲 `Linux`/`sqlite3.c` BEFORE/AFTER SHA256 等价、`11/11` C 语料、`25/25` 插件、`llvm-cov --fail-under-lines 91`、`self-check.sh` `4/4 PASS`、`INSTANCE.md <= 80` 行、每轨与全分支独立只读审计 `0 P0 / 0 P1` 以及用户签核 SHALL 全部达成。 | 出口门禁与终审证据 |

## 5. 稳定测试 ID 登记（`TEST-V2-W10-*`）

- `TEST-V2-W10-10A-SPLIT-*`：`builtins/{mod,atomics,float_meta}.rs` 无损拆分与棘轮检查测试
- `TEST-V2-W10-10A-BUILTIN-*`：4 个 `l` 变体、14 个缺失 `__has_builtin` 内建、浮点常量求值及未知 `__builtin_*` 报 `E-C-UNDEF` 回归测试
- `TEST-V2-W10-10A-PREPROC-*`：`E20(1)` 指数级宏展开 DoS 预算瞬断单诊断测试与 Linux/`sqlite3.c` 余量回归
- `TEST-V2-W10-10A-INIT-*`：C11 §6.3.1.4p1 位域浮点向零截断与精确位宽越界报 `E-C-INIT`、标量指针 `CompoundLiteral` 直降及 `(int *)(unsigned __int128)&g` 拒收测试
- `TEST-V2-W10-10A-POLISH-*`：`lexer.rs` 缓存命中无冗余写回、`dataflow.rs` `unwrap_paren_member` 统一与 `v2_w9_track9d_coverage.rs` 断言收紧回归
- `TEST-V2-W10-10B-MEMOPT-*`：`mem_opt.rs` 块内 Store-to-Load Forwarding、DSE 及 `volatile`/原子/调用/内存屏障/别名逃逸安全性测试
- `TEST-V2-W10-10B-DB-*`：`utiny-db` 单 TU `#include` 闭包精确失效（含 `-D`/`-I`/`forced_includes`）与 `--full --jobs 1` 等价测试
- `TEST-V2-W10-10C-C-*`：`zstd v1.5.7`、`lua v5.4.7` x86_64/ARM64 差分测试
- `TEST-V2-W10-10C-ARM64-*`：零下载 ARM64 `musl 1.2.5` + `busybox 1.36.1` 核心子系统 `qemu-aarch64-static` 差分测试
- `TEST-V2-W10-10C-RUST-*`：离线 `object`+`memchr`+`hashbrown`+`indexmap` 与 `rayon`+`clap` 插件 `debug`/`--release`/隔离 SSA 归因测试
- `TEST-V2-W10-10D-COV-*`：10 个重点模块真实边界与错误路径加固测试
- `TEST-V2-W10-10E-PERF-*`：剖析门控性能核验与 `.o` SHA256 / 增量并行等价回归测试

## 6. 执行治理与出口门禁（Exit Gates）

1. **严格 R2 TDD**：每一项新增行为或缺陷修复必须先编写稳定测试 ID（`TEST-V2-W10-*`）并保留红态输出，最小实现转绿后保留绿态输出。
2. **保护文件与仓外语料**：零修改 `Cargo.toml` / `Cargo.lock`（`71/71`）/ `plugins/rustc_codegen_utiny/Cargo.toml` / `crates/utiny-ir/src/ssa/inst.rs`（`33/35`）；零入库第三方源码；所有仓外语料隔离存 `/tmp/utiny-corpus/` 并记录锁定 SHA，严禁修改 `/tmp/utiny-corpus/`。
3. **每轨完整验证**：
   - `cargo fmt --all -- --check`（及 `gofmt -l crates/utiny-bridge-go/src/analyzer.go`、插件修改文件 `rustfmt`）
   - `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`
   - `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`
   - `plugins/rustc_codegen_utiny` nightly 测试全量通过（`0 SKIP`、`0` warnings）
   - `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w10*-lcov.info --fail-under-lines 90`（Track 10D/10E 收紧至 `--fail-under-lines 91`；结束后立即删除 `target/llvm-cov-target`）
   - `bash scripts/self-check.sh`（`4/4 PASS`）
4. **独立只读审计**：每一轨（`10A / 10B / 10C / 10D / 10E`）完成后须通过独立只读审计达成 **`0 P0 / 0 P1`** 方可推进下一轨。
5. **终审与合入守卫**：Wave 10 全轨完成后须完成全分支独立只读终审（`0 P0 / 0 P1`）、活体文档同步（本规格实测章节与 `INSTANCE.md <= 80` 行）并获得**用户签核**，此前严禁合入 `main`。

## 7. Track 10A 实测记录（2026-12-30）

### 7.1 无损拆分：`builtins.rs`（`2,683` LOC）→ `builtins/{mod,atomics,float_meta}.rs`（`145 → 147 / 150`）

| 文件 | LOC | 职责 |
|---|---:|---|
| `crates/utiny-frontend-c/src/c_v2/lower/expr/builtins/mod.rs` | `856` | 统一分发、`lower_overflow_builtin`、mem/str/varargs/control 及新增 `__builtin_bzero` |
| `crates/utiny-frontend-c/src/c_v2/lower/expr/builtins/atomics.rs` | `962` | `__atomic_*`、`__c11_atomic_*`、`__sync_*`、`lower_atomic_rmw`、`lower_atomic_nand`、`cmpxchg`、fences |
| `crates/utiny-frontend-c/src/c_v2/lower/expr/builtins/float_meta.rs` | `1,175` | 位操作、浮点分类与常量、`fabs{,f,l}`、`expect_with_probability`、`assume_aligned`、`launder`、`classify_type` |

显式导入，`use super::*; = 0`，`*_fn.rs = 0`，零新增 `Inst` 变体（`inst.rs = 33/35`）。

### 7.2 4 项真实缺陷修复与 4 处微抛光

- **Bug 1（18 项内建闭环 + 浮点常量求值 + 未知 `__builtin_*` 发 `E-C-UNDEF`）**：
  - `preproc/directives.rs` 注册 4 个 `l` 变体（`__builtin_huge_vall`、`__builtin_infl`、`__builtin_nanl`、`__builtin_fabsl`），与现行 14 项缺失内建组成完整 18 项闭环；
  - `c_v2/mod.rs` 新增 `ExprKind::BitCast`（`+1` LOC → `2,711 <= 2,720`），`parser/expr.rs` 解析 `__builtin_bit_cast(type-name, expr)`，`lower/expr/mod.rs` 通过等宽 `Inst::BitCast` 或临时 `alloca` +（`f80`/异宽清零）`Store` + `Load` 降低；
  - `sema/const_eval.rs`、`lower/const_eval.rs` 与 `builtins/float_meta.rs` 共享 `nan_tag_from_expr`、`parse_nan_payload_tag`、`classify_c_type`，补齐浮点内建常量求值及 80-bit `f80` 折叠；
  - 修复 `crates/utiny-backend-llvm/src/emit/fmt.rs` `format_float_const` 对 `F32` NaN 丢失符号与 23-bit payload 的缺陷（按 LLVM hex 规则展开至 `f64` 位模式，对齐 `clang-18` `0x7FF8000020000000` / `__builtin_nanf("1") == 0x7fc00001`）；
  - 移除 `sema/exprs.rs` 对未知 `__builtin_*` 的静默放行，未知 `__builtin_*` 统一发射 `E-C-UNDEF`。9/9 C 语料与 Linux 24-TU `-O2` 均无回归。
- **Bug 2（指数级宏展开 DoS 防护）**：
  - `preproc/macro_expand.rs` 新增共享 `ExpandBudget { steps, tokens, tripped }`（`MAX_EXPAND_STEPS = 200_000`、`MAX_EXPAND_TOKENS = 524_288`），接入 `directives.rs` 全部 5 处 `ExpandState` 与单元测试 2 处；在 `try_expand_macro` 之前校验预算，并在 `instantiate_body` 按参数拷贝累加 token 预算，超限立即停机且仅发单条 `E-C-PREPROC`；
  - `E20(1)` 在 debug 构建下 `< 2s` 终止（全套件 `v2_w10_track10a` `1.53s`–`1.78s`），100 层链式宏与 4,096-token 扁平初始化器正常通过；`sqlite3.c` 与 `Linux v6.6.70` 24-TU（含 `kernel/sysctl.c`）均零限流诊断通过（注：精确单 flush 峰值 token 数本轨未单独插桩采集，标 `UNKNOWN`）。
- **Bug 3（C11 §6.3.1.4p1 位域浮点范围校验）**：
  - `lower/global_init.rs` 先做 `v.trunc()`，再按 `f.ty` 的精确 `int_bit_width`（`1..=128`）与符号性执行精确 2 的幂边界检查，越界/非有限统一发 `E-C-INIT`；
  - `lower/const_eval.rs` `f80_bits_to_const_val` 同步校验 `w` 位目标整型范围，覆盖 `long double` 越界（如 `18446744073709551616.0L`、`unsigned a : 3 = -1.0L`），15 项越界用例均发 `E-C-INIT`，4 项合法边界（`-0.9`、`-2^63`、`18446744073709549568.0`、`18446744073709551615.0L`）与 `clang-18` 逐字节一致。
- **Bug 4 与 4 处微抛光**：
  - `lower/global_init.rs` 新增 `unwrap_scalar_ptr_compound_literal` 直降标量指针 `CompoundLiteral`（`@p`/`@p2`/`@p3 = global ptr @g`，消除 `.compound.N` 间接层，保留数组/结构体物化），并将 `is_ptr_preserving_cast` 收紧为精确指针位宽 `==`（`(int *)(unsigned __int128)&g` 发 `E-C-INIT`）；
  - `preproc/lexer.rs` `set_expansion_from_cached` 缓存命中且 `Arc::ptr_eq(head, cached)` 时跳过冗余写回；
  - `preproc/macro_expand.rs` 提取 `get_call_loc_arc` 消除 4 处重复 `call_loc_arc.get_or_insert_with`；
  - `sema/stmts/dataflow.rs` 提取 `unwrap_paren_member` 统一 `Assign` 与 `AddrOf` 剥壳（`c_sema_v3` `TEST-V2-W9-9C-SQLITE-SEMA-01` 通过）；
  - `tests/v2_w9_track9d_coverage.rs` 收紧 3 处断言/注释（显式校验 Go `wasm32-unknown-unknown` 返回 `E-ABI-TARGET-UNSUPPORTED`、动态 Python `LlvmIr` 返回值校验、`pp-expand-chain` 注释与断言对齐）。

### 7.3 R2 TDD 与全量门禁证据（2026-12-30）

| 门禁 / 证据 | 结果 | 日志路径 |
|---|---|---|
| R2 RED（`tests/v2_w10_track10a.rs`） | `4` 用例全部红态失败：首跑 `3` 项（`bitfield`、`ptrinit` 断言失败；`builtins` 先因测试内 `clang-18` 拒收 `_Static_assert(__builtin_signbit)` 与 `-Wsuspicious-bzero` 失败），`E20(1)` 在 `timeout 8` 下 `RC_MACRO=124`；随后 `--exact` 补跑确认 `builtins-utiny` 因缺失 `__builtin_bit_cast` 报 `E-C-EXPR-01`/`E-C-PARSE-01` 失败（`EXIT=101`） | `/tmp/utiny-w10a-red.log` |
| R2 GREEN（`v2_w10_track10a`） | `4/4 PASS`（`1.78s`，`EXIT=0`） | `/tmp/utiny-w10a-green.log` |
| `cargo fmt --all -- --check` + `gofmt -l analyzer.go` | `PASS`（`EXIT=0`） | `/tmp/utiny-w10a-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `PASS`（`0` warnings，`EXIT=0`） | `/tmp/utiny-w10a-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（因主机 `load≈4.87` 下 `v03_m6_go1_large` 单测抖动至 `185s`，分 `part1` `134` suites `342s` + `part2` `11` suites `224s` 零重叠执行） | **`145` suites / `1,106` passed / `0` failed / `0` ignored / `0` dup / `0` SKIP**（较 `w9e` `+1` suite / `+4` tests，`566s`，`EXIT=0`） | `/tmp/utiny-w10a-tests.log`（及 `-part1.log` / `-part2.log`） |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`） | **`23/23 PASS`**（`0 SKIP`、`0` warnings，`117.28s`，`EXIT=0`） | `/tmp/utiny-w10a-plugin.log` |
| 仓外 C 语料 `9/9`（release `utiny` `-O2`） | **`passed=9 failed=0`**（`sqlite3.c` `sha256:aeb50f61ff4a78b0cb818202f4230b40f07ffaf76f20026687b5abb1f1fecc8e`，`EXIT=0`） | `/tmp/utiny-w10a-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2`（`w=4`，隔离硬链副本） | **`24/24 PASS`**（`wall=11.981s`，`sum=46.747s`，`183,128 B`，24 个 `.o` SHA256 前 16 位全部对齐 `w9e`，`EXIT=0`） | `/tmp/utiny-w10a-linux.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`PASS: self-check`，`EXIT=0`） | `/tmp/utiny-w10a-selfcheck.log` |

### 7.4 棘轮核验

- `crates/*/src`：**`147 <= 150`** `.rs` 文件（`102,615` `.rs` + `1,649` `analyzer.go` = **`104,264`** LOC）；Top-3：`c_v2/mod.rs = 2,711 <= 2,720`、`c_v2/lower/mod.rs = 2,636`、`c_v2/lower/global_init.rs = 2,615`。
- `plugins/*/src`：**`10`** `.rs` 文件（`9,056` LOC）；最大单文件 `intrinsics/mod.rs = 1,647 <= 1,800`。
- 保护文件零变更（`git diff --name-only main` 为空）：`Cargo.toml`、`Cargo.lock`（`71/71`）、`plugins/rustc_codegen_utiny/Cargo.toml`、`crates/utiny-ir/src/ssa/inst.rs`（`33/35`）。
- 卫生：`use super::*; = 0`、`*_fn.rs = 0`、零入库第三方源码、零遗留追踪/未追踪 `*.profraw`/`lcov.info`/`*.o`、`rustup default = stable-x86_64-unknown-linux-gnu`。

### 7.5 Track 10A-fix 收口注（2026-12-30）

依据独立审计 `e34cbd0e9ddef6fb72124f277c9691e3` 的 3 项 `P1` 与相关 `P2` 发现，在 `feat/v2-wave10` 上按严格 R2 TDD 完成闭环修复：

- **`P1-1`（`__builtin_c11_atomic_*` 别名闭环）**：在 `c_v2/sema/exprs.rs` 新增零分配 `canonical_c11_atomic_name`（经 `sema/mod.rs` 导出），在 `sema/exprs.rs` 与 `lower/expr/builtins/atomics.rs` 复用同一分发路径，将 `is_known_builtin` 宣称的全部 12 个 `__builtin_c11_atomic_*` 映射至 `__c11_atomic_*`；全表 **`103/103`** 项在 `c_v2` 中 0 缺失、0 `E-C-UNDEF`。
- **`P1-2`（元内建参数副作用保序）**：`lower/expr/builtins/float_meta.rs` 中 `__builtin_expect_with_probability` 与 `__builtin_assume_aligned` 在返回 `args[0]` 之前补齐 `args.get(1)` 与 `args.get(2)` 的副作用求值（与 `clang-18` 输出 `42 11` 逐字节一致，修复原 `42 0` 丢失副作用）。
- **`P1-3`（`>64`-bit 位域全局初始化）**：`lower/global_init.rs` `write_bitfield_const` 改为原生 `u128` 掩码与逐位写入（`width.min(128)`、`w == 0` 提前返回、`w >= 128` 满掩码防移位溢出），修复 `s`/`s2`/`s3`/`s4`/`s5`（含 `-2^127`、`100`/`28`-bit 跨字节位域及 `±1e30`）高 64 位截断（与 `clang-18` 逐字节一致）。注：非位域标量全局浮点转整型 `global_init.rs:440`（`cv.as_u128().unwrap_or(0)`）按范围控制保持未动，留作后续独立跟进。
- **`P2-2`（`_Bool` 位域 `inf`/`-inf`/`nan` 折叠）**：`lower/const_eval.rs` `eval_const_expr_depth` 补齐 `ExprKind::Call` 分支（复用 `nan_tag_from_expr` / `parse_nan_payload_tag` 折叠 `__builtin_inf`/`huge_val`/`nan`/`fabs`/`expect` 家族），`struct S { _Bool a : 1; }` 配合 `__builtin_inf()` / `-__builtin_inf()` / `__builtin_nan("")` 对齐 `clang-18` 输出 `1 1 1`。
- **`P2-3`（深度超限与 `_Pragma` 炸弹单诊断）**：`preproc/macro_expand.rs` 中 `MAX_EXPAND_DEPTH` 改走 `self.trip_expand_limit(...)` 共享 `ExpandBudget.tripped`（`264` 层嵌套调用 `W(...EMPTY...)` 由 `18` 条收敛至 `1` 条 `E-C-PREPROC`），`try_consume_pragma_op` 与调用处遇到 `budget.tripped` 立即早退，不再发出次生 `_Pragma takes a single string literal` 诊断。
- **`P2-4`（内建元数校验与文档勘误）**：`c_v2/sema/exprs.rs` 对 `__builtin_launder`、`__builtin_fabs{,f,l}`、`__builtin_nan{,f,l}` 强制精确 `1` 参数校验（错误元数报类型错误）；修正上表 `7.3` `w10a` R2 RED 日志描述。

| 门禁 / 证据（Track 10A-fix） | 结果 | 日志路径 |
|---|---|---|
| R2 RED（`tests/v2_w10_track10a.rs` 新增 `TEST-V2-W10-10A-FIX-01..06`） | `4 passed; 6 failed`（全部 6 项新增回归按预期失败，`EXIT=101`） | `/tmp/utiny-w10a-fix-red.log` |
| R2 GREEN（`v2_w10_track10a`） | `10 passed; 0 failed`（`2.00s`，`EXIT=0`） | `/tmp/utiny-w10a-fix-green.log` |
| `cargo fmt --all -- --check` + `gofmt -l analyzer.go` | `PASS`（`gofmt clean`，`EXIT=0`） | `/tmp/utiny-w10a-fix-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `PASS`（`0` warnings，`EXIT=0`） | `/tmp/utiny-w10a-fix-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（单次全跑接近主机 10m 命令上限，按 `part1` `124` suites `815` passed + `part2` `21` suites `297` passed 零重叠执行） | **`145` suites / `1,112` passed / `0` failed / `0` ignored / `0` dup / `0` SKIP**（较 `w10a` `+6` tests，`EXIT=0`） | `/tmp/utiny-w10a-fix-tests.log`（及 `-part1.log` / `-part2.log`） |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`） | **`23/23 PASS`**（`0 SKIP`、`0` warnings，`112.46s`，`EXIT=0`） | `/tmp/utiny-w10a-fix-plugin.log` |
| 仓外 C 语料 `9/9`（release `utiny` `-O2`） | **`passed=9 failed=0`**（`sqlite3.c` `sha256:aeb50f61ff4a78b0cb818202f4230b40f07ffaf76f20026687b5abb1f1fecc8e`，`EXIT=0`） | `/tmp/utiny-w10a-fix-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2`（`w=4`，隔离硬链副本） | **`24/24 PASS`**（`wall=8.767s`，`sum=32.306s`，`183,128 B`，`24/24` `.o` SHA256 前 16 位对齐 `w10a`/`w9e`，`EXIT=0`） | `/tmp/utiny-w10a-fix-linux.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`PASS: self-check`，`EXIT=0`） | `/tmp/utiny-w10a-fix-selfcheck.log` |

收口棘轮：`crates/*/src = 147 <= 150` `.rs`（`102,708` `.rs` + `1,649` `analyzer.go` = `104,357` LOC；Top-3：`c_v2/mod.rs = 2,711 <= 2,720`、`c_v2/lower/mod.rs = 2,636`、`c_v2/lower/global_init.rs = 2,622`）；`plugins/*/src = 10` `.rs`（`9,056` LOC；max `intrinsics/mod.rs = 1,647 <= 1,800`）；`inst.rs = 33/35`；保护文件 vs `main` 零 diff；`use super::*; = 0`；`*_fn.rs = 0`；`is_known_builtin = 103/103`；`rustup default = stable-x86_64-unknown-linux-gnu`。

## 8. Track 10B 实测记录（2026-12-30）

### 8.1 实现摘要

- **中端 `MemOptPass`（`crates/utiny-ir/src/ssa/passes/mem_opt.rs`，初始 `794` LOC → `10B-fix` `973` LOC，`+1` `.rs` → `148/150`，`inst.rs = 33/35`）**：
  - 实现保守、基本块内（intra-block）、别名安全的 **Store-to-Load Forwarding**、**冗余 Load 消除（Load-to-Load）** 与 **Dead Store Elimination (DSE)**（含覆盖写 DSE 与 `Term::Ret(_)` / `Term::Unreachable` 前对非逃逸 `Alloca` 的死写消除），在 `PassManager::for_opt_level(opt_level >= 1)` 中紧接 `Mem2RegPass` 后注册并经 `utiny_ir::ssa` 重导出；
  - `BasePtr` 溯源 `Alloca { count: None }`、`ConstAddr(SymbolRef::Global)`（经 `10B-fix` `SymbolAlias` 双向弱/循环投毒解析）、`Param` 与 `Unknown`，通过 `Gep` / `BitCast` 链做 `i128` 溢出安全偏移与 `abi_layouts` 核验（超 `MAX_PTR_TRACE_DEPTH = 32` 链在 `10B-fix` 中标记根 `Alloca` 逃逸且截断结果禁止写入 `ptr_memo`）；全量穷举 33 个 `Inst` 变体判定逃逸 `Alloca`；
  - 严格阻断 `volatile` / `atomic`、类型/宽度不匹配（`10B-fix` 补充非整字节整数如 `i1` 禁止覆盖杀除整字节 `store i8`）、可能别名的 `Param`/`Unknown` 指针、逃逸 `Alloca`、非 `Ret`/`Unreachable` 终结符及 `Call`/`CallIndirect`/`InlineAsm`/`Fence`/`AtomicRmw`/`CmpXchg`/`Memcpy`/`Memset`/`VaCtl`/`VaArg` 屏障（同时允许非逃逸 `Alloca` 跨越无关屏障）。
- **`utiny-db` 单 TU 头文件闭包精度收敛（`+0` `.rs` 文件）**：
  - `crates/utiny-db/src/{inputs,queries,lib}.rs` 新增 `UnitHeaderDepsInput`、`unit_header_closure_digest`、`parse_unit_scoped`、`unit_interface_digest_scoped`、`compile_unit_ir_scoped`、`emit_object_scoped`（保留全部旧查询兼容），提取共享 `hash_closure_flags`；当 `deps.headers` 为 `Some` 时绝不读取 `ws.headers`，同时绑定 `header_paths_digest` 以捕获 `__has_include` 与新头文件遮蔽，`None` 时保守回退至 `header_closure_digest`（`10B-fix` 修正为同时混入 `header_paths_digest`）；
  - `crates/utiny-driver/src/cache.rs`（`667` LOC）在 `InlinedDepsRecord` 中以 `#[serde(default)]` 持久化 `included_files` 与 `has_included_closure`，`load_inlined_deps` 返回完整记录；`10B-fix` 新增有界递归目录面摘要 `include_surface_paths_digest` 覆盖工作区 `-I` 子目录、绝对外部 `-I` 目录及符号链接（增/改目标/删）；
  - `crates/utiny-driver/src/parallel.rs`（初始 `2,657` LOC → `10B-fix` **`2,649 <= 2,720`** LOC）移除整会话 `included_files_fresh` 清空逻辑，按 TU 拆分工作区头文件（写入 `UnitHeaderDepsInput`）与外部磁盘头文件（实时 BLAKE3 写入 `pack_ssa_unit_bytes`；`10B-fix` 对存在/缺失文件加 `b'F'` / `b"M"` 域分离标签），仅在 `ssa_cfg.opt_level == 0` 时启用预发现闭包（因 `CFrontend::discover_unit_inlined_deps` 未携带 `__OPTIMIZE__`，`-O1+` 保守回退至 `None`）。

### 8.2 R2 TDD 与全量门禁证据（2026-12-30）

| 门禁 / 证据 | 结果 | 日志路径 |
|---|---|---|
| R2 RED（`TEST-V2-W10-10B-MEMOPT-01` + `TEST-V2-W10-10B-DB-01`） | 仅因缺失 `MemOptPass` 与 `utiny_db::UnitHeaderDepsInput` / `*_scoped` 编译失败（`RC_MEMOPT=101 RC_DB=101`，`EXIT=101`） | `/tmp/utiny-w10b-red.log` |
| R2 GREEN（`ssa_passes` + `v2_w10_track10b_db`） | `ssa_passes` **`21/21 PASS`**（`0.02s`），`v2_w10_track10b_db` **`1/1 PASS`**（`0.17s`，覆盖 Salsa 查询级与端到端 `Session` Build #1–#5，`EXIT=0`） | `/tmp/utiny-w10b-green.log` |
| `cargo fmt --all -- --check` + `gofmt -l analyzer.go` | `PASS`（`EXIT=0`） | `/tmp/utiny-w10b-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `PASS`（`0` warnings，`EXIT=0`） | `/tmp/utiny-w10b-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（单命令触发 10m 上限后按零重叠切分：`part1` `125` suites / `816` passed + `part2` `21` suites / `299` passed） | **`146` suites / `1,115` passed / `0` failed / `0` ignored / `0` dup / `0` SKIP**（较 `w10a-fix` `+1` suite / `+3` tests，`EXIT=0`） | `/tmp/utiny-w10b-tests.log`（及 `-part1.log` / `-part2.log`） |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`，`-- --nocapture`） | **`23/23 PASS`**（`0 SKIP`、`0` warnings，`113.04s`，`EXIT=0`） | `/tmp/utiny-w10b-plugin.log` |
| 仓外 C 语料 `9/9`（release `utiny` `-O2`） | **`passed=9 failed=0`**（`8/9` 与 `w10a-fix` 逐字节一致；`sqlite3.o` 为 `sha256:bdee1093234679b6916eb370e2820091bcd0b4db15e285d6eac67bda29409286`，且 `test_v2_w9_9c_sqlite_01_x86_64_and_arm64_differential` 通过双架构 `BYTE_IDENTICAL`，`EXIT=0`） | `/tmp/utiny-w10b-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2`（`w=4`，隔离硬链副本） | **`24/24 PASS`**（`wall=8.061s`，`sum=30.996s`，`183,128 B`，**`LINUX_24_SHA_IDENTICAL`** vs `w10a-fix` `8.767s`/`32.306s`，`EXIT=0`） | `/tmp/utiny-w10b-linux.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`PASS: self-check`，`EXIT=0`） | `/tmp/utiny-w10b-selfcheck.log` |

### 8.3 插件 `alloca` 归因与棘轮核验

- **插件隔离 `alloca` 实测**（`/tmp/utiny-w10b-plugin.log`）：
  - `serde_json`：`debug=53,155`、`release=13,287`、`iso_no_opt=47,701 → iso_opt=13,287`（`delta=34,414`）；
  - `blake3+crc32fast`：`debug=31,590`、`release=6,741`、`iso_no_opt=17,765 → iso_opt=6,741`（`delta=11,024`，与 Wave 9C 一致）；
  - `serde_derive+anyhow`（`w7b`）：`debug=27,439`、`release=10,939`、`iso_no_opt=28,375 → iso_opt=10,939`（`delta=17,436`）。
  - 注：`/tmp/utiny-w10a-fix-plugin.log` 未加 `--nocapture` 未打印 `alloca` 行，故 `serde_json`/`w7b` 对 `w10a-fix` 增量标 `UNKNOWN`。
- **棘轮与卫生**：
  - `crates/*/src`：**`148 <= 150`** `.rs`（`103,782` `.rs` + `1,649` `analyzer.go` = **`105,431`** LOC）；Top-3：`c_v2/mod.rs = 2,711 <= 2,720`、`parallel.rs = 2,657 <= 2,720`、`c_v2/lower/mod.rs = 2,636`；
  - `plugins/*/src`：**`10`** `.rs`（`9,056` LOC）；max `intrinsics/mod.rs = 1,647 <= 1,800`；
  - 保护文件 vs `main` 零 diff：`Cargo.toml`、`Cargo.lock`（`88` `[[package]]` / `71/71` 外部 crates）、`plugins/rustc_codegen_utiny/Cargo.toml`、`crates/utiny-ir/src/ssa/inst.rs`（`33/35`）；
  - 卫生：`use super::*; = 0`、`*_fn.rs = 0`、零入库第三方源码、仓内零遗留追踪/未追踪 `*.profraw`/`lcov.info`/`*.o`、`rustup default = stable-x86_64-unknown-linux-gnu`；`/tmp/utiny-corpus/` 未修改。

### 8.5 Track 10B-fix 收口注（2026-12-30）

依据独立只读审计 `39f5f7025a66a9cde257e37b9bcbfb1e` 的全部 3 项 `P1`（`P1-1`/`P1-2`/`P1-3`）与相关 `P2`（`P2-2`/`P2-3`/`P2-4`/`P2-5`）发现，在 `feat/v2-wave10` 上按严格 R2 TDD 完成闭环修复：

- **`P1-1`（32 步 `Gep`/`BitCast` 链逃逸与 `ptr_memo` 防投毒）**：`crates/utiny-ir/src/ssa/passes/mem_opt.rs` 以迭代 `trace_root_alloca` 取代递归 `resolve_root_alloca`，精确记录跳数并在 `dist >= MAX_PTR_TRACE_DEPTH`（`32`）时将根 `Alloca` 标记为逃逸；`resolve_ptr_loc` 改为返回 `(PtrLoc, truncated: bool)`，仅在 `!truncated` 时写入 `ptr_memo`，消除 `%g32` 截断回溯污染 `%g1` 导致的前向误折叠与反向误 DSE。
- **`P1-2`（`SymbolAlias` 全局别名解析与双向弱/循环投毒）**：`mem_opt.rs` 新增 `build_global_alias_resolution(data)`，在 `MemOptPass::run_on_module` 一次构建 `BTreeMap<GlobalId, Option<GlobalId>>` 并传入 `mem_opt_function`：强别名链按 `visited` 防环归并到根 `GlobalId`；任何 `Weak`/`ExternWeak` 别名、指向弱全局变量的别名、函数目标别名、重复别名名或环均经双向闭包投毒至 `None`（映射到 `BasePtr::Unknown(val)`），确保兄弟强别名亦同步保守降级。
- **`P2-4`（非整字节 `store i1` 禁止杀除 `store i8`）**：`MemRange` 增加 `ty: TypeId` 并新增 `is_partial_byte_int`，反向覆盖写 DSE 仅允许 `i1`（及其他位宽非 8 倍数整数）杀除同类型 `store`，禁止 `store i1` 杀除 `store i8`（同时保留 `i1` 杀 `i1` 与 `i8` 杀 `i1`）。
- **`P1-3`（递归有界头文件目录面摘要 + `queries.rs` `None` 回退修复）**：在 `crates/utiny-driver/src/cache.rs` 新增 `include_surface_paths_digest(ws)`（`MAX_INCLUDE_SURFACE_DEPTH = 8`、`MAX_INCLUDE_SURFACE_ENTRIES = 8_192`，基于 `fs::symlink_metadata` 不跟随符号链接目录，确定性排序记录 `(inc_idx, rel, 'F'|'D'|'L'|'T', read_link_target)` 及截断标记），每轮编译仅计算一次并同时注入 `Cache::inlined_deps_key` 与 `UnitHeaderDepsInput.header_paths_digest`；同步修复 `crates/utiny-db/src/queries.rs` 中 `unit_header_closure_digest` 的 `None` 回退分支此前丢弃 `deps.header_paths_digest(db)` 的真实缺陷（覆盖 `-O2` 与单 TU/无 `modules` 场景）。
- **`P2-3`（外部文件存在/缺失域分离）**：`crates/utiny-driver/src/parallel.rs` `split_unit_headers` 对存在文件使用 `b'F' || blake3(bytes)`、对缺失文件使用 `blake3(b"M")`，消除字面内容 `"\0missing"` 与缺失文件的哈希碰撞。
- **`P2-2` 与 `P2-5`**：`tests/v2_w10_track10b_db.rs` 新增 `TEST-V2-W10-10B-FIX-DB-01` 覆盖未变更全命中（`3 hits / 0 misses`）、外部 `-I` 新增 `ext_new.h`、工作区 `-I` 子目录新增 `inc/sub/sub_new.h`、外部 `-I` 符号链接增/改目标/删回退（注：工作区 `capture.rs` 按安全策略拒收工作区相对 `inc/` 内符号链接）、`a.h` 新增 `#include "c.h"`（验证 `b.c` 保持 `session_hit`）及 `-O2` `build_native_artifact(EmitKind::Object)` 经 `b.h`+`ext_o2.h` 修改后与 `--full --jobs 1` 逐字节一致；同步修正上文 `§8.1` 精确措辞。

| 门禁 / 证据（Track 10B-fix） | 结果 | 日志路径 |
|---|---|---|
| R2 RED（`TEST-V2-W10-10B-FIX-MEMOPT-01` + `TEST-V2-W10-10B-FIX-DB-01`） | 精准复现 `P1-1 Case A`（`Some(1)` 误折叠）与 `P1-3A`（`"session_hit"` 漏失效）（`RC_MEMOPT=101 RC_DB=101`，`EXIT=101`） | `/tmp/utiny-w10b-fix-red.log` |
| R2 GREEN（`ssa_passes` + `v2_w10_track10b_db`） | `ssa_passes` **`22/22 PASS`**（`0.02s`），`v2_w10_track10b_db` **`2/2 PASS`**（`0.73s`，`EXIT=0`） | `/tmp/utiny-w10b-fix-green.log` |
| `cargo fmt --all -- --check` + `gofmt -l analyzer.go` | `PASS`（`EXIT=0`） | `/tmp/utiny-w10b-fix-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `PASS`（`0` warnings，`EXIT=0`） | `/tmp/utiny-w10b-fix-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（零重叠分片：`part1` `33` suites / `429` passed + `part2` `109` suites / `665` passed + `part3` `4` suites / `23` passed） | **`146` suites / `1,117` passed / `0` failed / `0` ignored / `0` dup / `0` SKIP**（较 `w10b` `+2` tests，`EXIT=0`） | `/tmp/utiny-w10b-fix-tests.log`（及 `-part{1,2,3}.log`） |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`） | **`23/23 PASS`**（`0 SKIP`、`0` warnings，`116.08s`，`EXIT=0`） | `/tmp/utiny-w10b-fix-plugin.log` |
| 仓外 C 语料 `9/9`（release `utiny` `-O2`） | **`passed=9 failed=0`**（`sqlite3.o` `sha256:bdee1093234679b6916eb370e2820091bcd0b4db15e285d6eac67bda29409286`，对齐 `w10b`，`EXIT=0`） | `/tmp/utiny-w10b-fix-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2`（`w=4`，隔离硬链副本） | **`24/24 PASS`**（`wall=8.625s`，`sum=32.544s`，`183,128 B`，**`LINUX_24_SHA_IDENTICAL`** vs `w10b`，`EXIT=0`） | `/tmp/utiny-w10b-fix-linux.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`PASS: self-check`，`EXIT=0`） | `/tmp/utiny-w10b-fix-selfcheck.log` |

收口棘轮：`crates/*/src = 148 <= 150` `.rs`（`104,094` `.rs` + `1,649` `analyzer.go` = **`105,743`** LOC；Top-3：`c_v2/mod.rs = 2,711 <= 2,720`、`parallel.rs = 2,649 <= 2,720`（较 `w10b` **`-8`** 行）、`c_v2/lower/mod.rs = 2,636`；`cache.rs = 667`、`mem_opt.rs = 973`、`queries.rs = 330`）；`plugins/*/src = 10` `.rs`（`9,056` LOC；max `intrinsics/mod.rs = 1,647 <= 1,800`）；`inst.rs = 33/35`；保护文件 vs `main` 零 diff（`Cargo.lock = 88` `[[package]]` / `71/71` 外部 crates）；`use super::*; = 0`（`crates/`、`plugins/`）；`*_fn.rs = 0`；零遗留 `*.profraw`/`lcov.info`/`*.o`；`rustup default = stable-x86_64-unknown-linux-gnu`；`/tmp/utiny-corpus/` 未修改。

## 9. Track 10C 实测记录（2026-12-30）

### 9.1 外部语料锁定与多架构差分实测（零入库第三方源码）

- **脚本扩展**：
  - `scripts/corpus/fetch-corpus.sh`：`10/10 → 12/12` 锁定语料，新增 **`zstd v1.5.7`**（`https://github.com/facebook/zstd.git`，`ZSTD_REF=f8745da6ff1ad1e7bab384bd1f9d742439278e99`）与 **`lua v5.4.7`**（`https://github.com/lua/lua.git`，`LUA_REF=1ab3208a1fceb12fca8f24ba57d6e13c5bff15e3`）；均经 `git -C /tmp/utiny-corpus/{zstd,lua} rev-parse HEAD` 核验一致且工作树洁净。
  - `scripts/acceptance/v2-native-corpus.sh`：`9/9 → 11/11` 单 TU 门禁，新增 `zstd`（`lib/compress/zstd_compress.c`，`include_dirs: ["lib","lib/common"]`，`ZSTD_DISABLE_ASM=1`/`ZSTD_LEGACY_SUPPORT=0`/`ZSTD_TRACE=0`）与 `lua`（`lvm.c`，`include_dirs: []` 修复 `E-PROJECT-INVALID-PATH`，`LUA_USE_LINUX=1`）。
- **C 与跨架构差分套件 `tests/v2_w10_track10c_corpus.rs`（全部在 `TempDir` 副本执行，绝不修改 `/tmp/utiny-corpus/`，全量 `BYTE_IDENTICAL` / `0 SKIP`，`97.22s`）**：
  - **`TEST-V2-W10-10C-ZSTD-01`**（`zstd v1.5.7`，26 个核心 C TU，`c11-native/0.5 -O2`，4 路 `BYTE_IDENTICAL`：`clang-18` / `utiny` x86_64 / `aarch64-linux-gnu-gcc` / `utiny` ARM64 `ELF64 EM_AARCH64` + `qemu-aarch64-static`）：`tus=26`、`stdout_bytes=1507`、`wall=69.50s`（`ref_x86=43.02s utiny_x86=69.48s ref_arm64=65.20s utiny_arm64=67.14s`）。
  - **`TEST-V2-W10-10C-LUA-01`**（`lua v5.4.7`，32 个核心/辅助/库 C TU，`c11-native/0.5 -O2 -DLUA_USE_LINUX`，4 路 `BYTE_IDENTICAL`）：`tus=32`、`stdout_bytes=307`、`wall=96.82s`（`ref_x86=23.33s utiny_x86=96.78s ref_arm64=29.38s utiny_arm64=95.41s`）。
  - **`TEST-V2-W10-10C-ARM64-MUSL-BB-01`**（零下载复用 `musl 1.2.5` `0784374d561435f7c787a555aeab8ede699ed298` + `busybox 1.36.1` `1a64f6a20aaf6ea4dbba68bbfa8cc1ab7e5c57c4`，`ELF64 EM_AARCH64` + `qemu-aarch64-static`，`BYTE_IDENTICAL`）：`musl_tus=25 musl_stdout_bytes=323`、`bb_tus=12 bb_stdout_bytes=245`、`wall=25.91s`（`musl_utiny=5.82s musl_ref=4.25s bb_utiny=25.91s bb_ref=5.18s`）。
- **离线 Rust 插件语料 `plugins/rustc_codegen_utiny/tests/codegen_e2e.rs`（`23/23 → 25/25 PASS`，`0 SKIP`，`0` warnings，`/tmp/utiny-w10c-plugin.log`）**：
  - **`TEST-V2-W10-10C-RUST-OBJ-01`**（离线 `object-0.41.1` + `memchr-2.8.4` + `hashbrown-0.17.2` + `indexmap-2.15.0`）：`debug_allocas=74975`、`release_allocas=16982`、`iso_no_opt_allocas=60763 → iso_opt_allocas=16982`（`delta=43781`）、`stdout_bytes=202`，`debug`/`--release`/隔离 SSA 全路 `BYTE_IDENTICAL`。
  - **`TEST-V2-W10-10C-RUST-RAYON-CLAP-01`**（离线 `rayon-1.12.0` + `clap-4.6.10`）：`debug_allocas=114964`、`release_allocas=39760`、`iso_no_opt_allocas=116133 → iso_opt_allocas=39760`（`delta=76373`）、`stdout_bytes=328`，`debug`/`--release`/隔离 SSA 全路 `BYTE_IDENTICAL`。
  - 既有插件套件隔离 `alloca` 对照（受 `dyn drop_in_place` 空指针守卫影响略增）：`serde_json` `debug=53155 release=13292 iso_no_opt=47701 → iso_opt=13292 delta=34409 stdout_bytes=697`（较 `w10b` `+5`）；`blake3+crc32fast` `debug=31590 release=6769 iso_no_opt=17765 → iso_opt=6769 delta=10996 stdout_bytes=820`（较 `w10b` `+28`）；`serde_derive+anyhow`（`w7b`）`debug=27439 release=10939 iso_no_opt=28375 → iso_opt=10939 delta=17436 stdout_bytes=773`（与 `w10b` 持平）。

### 9.2 R2 缺陷修复清单（零新增 `Inst` 变体、零 `Cargo.lock` 改动、零伪桩）

- **C 前端与 LLVM 后端（3 项）**：
  1. `crates/utiny-frontend-c/src/preproc/predefined.rs`：移除虚假 x86_64 预定义宏 `__SSE__` / `__SSE2__` / `__MMX__`（对齐 Wave 6 移除虚假 `__ARM_NEON`），消除 `zstd/lib/common/xxhash.h` 误引入 `<emmintrin.h>` 触发 266 个 `E-C-UNDEF`（回归 `preproc_v3::test_v2_w10_10c_no_false_x86_sse_predefined_macros`）。
  2. `crates/utiny-frontend-c/src/c_v2/lower/{mod.rs,global_init.rs,stmt/labels.rs,stmt/mod.rs}`：新增 `active_label_tags` 与 `collect_static_init_label_tags`，支持函数内静态常量数组引用局部标签地址（`ExprKind::LabelAddr`，解阻塞 Lua `ljumptab.h` `&&L_OP_*` 跳转表）。
  3. `crates/utiny-backend-llvm/src/emit/inst.rs`：为 `emit_inst` 传入 `cur_bb` 并新增 `term_emitted_edge_count`，省略指向 `default_bb` 的冗余 `Term::Switch` case，并按实际终结符边重数重复 `Inst::Phi` 入边，修复 `luaV_execute` `-O2` `opt-18 -passes=verify` 失败与运行时 SIGSEGV（回归 `backend_llvm_v3::test_v2_w10_10c_phi_switch_multiedge_llvm_verify`）。
- **IR 与 Rust 插件（7 项；连同上列 C 前端/LLVM 共 10 项，含 TLS 侧表与 `dyn` drop 空指针守卫）**：
  4. `plugins/rustc_codegen_utiny/src/intrinsics/atomic_float.rs`：修正 `atomic_xchg`/`max`/`min`/`umax`/`umin` 的 `ord_idx=1`（其余 `2`），并对 `SsaTypeTable::PTR` 类型的 `Inst::AtomicRmw` 包裹 `PtrToInt`/`IntToPtr`。
  5. `crates/utiny-ir/src/ssa/verify/inst_checks.rs`：按 LLVM 18 / Rust 1.66+ / C++20 / C23 放宽 `CmpXchg` 序校验为 `!matches!(failure, AtomicOrdering::Release | AtomicOrdering::AcqRel)`。
  6. `plugins/rustc_codegen_utiny/src/intrinsics/simd.rs`：新增 x86/x86_64 `llvm.x86.sse2.pause`（`Inst::InlineAsm "pause"`）。
  7. `plugins/rustc_codegen_utiny/src/intrinsics/mod.rs`：在 `!panic_strategy().unwinds()` 下新增 `catch_unwind`（调用 `try_fn(data)` 并返回 `0`）。
  8. `plugins/rustc_codegen_utiny/src/lower/place.rs` 与 `rvalue.rs`：`find_unsize_tails` 扫描全部 ADT 字段并解包 `RawPtr`/`Ref`/`Pat`（修复 `Arc<Id> -> Arc<dyn Any + Send + Sync>`）；补充 `unsupported Unsize` 诊断上下文。
  9. `plugins/rustc_codegen_utiny/src/lower/term.rs`：拦截 `core`/`std` `Simd::splat` 转交 `simd_splat` intrinsic；**并对 `TerminatorKind::Drop` 的 `TyKind::Dynamic(..)` 增加 `vtable[0] != null` 判空分支**（修复 Rust nightly 对 `!needs_drop` 具体类型写入 NULL `drop_in_place` 引发的 `clap_builder` SIGSEGV）。
  10. `crates/utiny-ir/src/ssa/{module.rs,text.rs,linker.rs,visitor.rs,verify/module_checks.rs}` + `crates/utiny-backend-llvm/src/emit/mod.rs` + `plugins/rustc_codegen_utiny/src/constant.rs`：在 `SsaModuleData` 新增 `#[serde(default, skip_serializing_if = "BTreeSet::is_empty")] thread_local_globals: BTreeSet<GlobalId>` 侧表（`0` 新增 `Inst` 变体），贯通文本转储、JSON 往返、跨模块链接重映射、遍历重写、越界 `E-SSA-GLOBAL` 校验、`thread_local` LLVM IR 输出；插件侧传播 `CodegenFnAttrFlags::THREAD_LOCAL` 并在 `get_or_declare_static` 中同步校验 `.is_freeze(...)`（修复 `std::hash::random::RandomState` TLS 偏移被当作绝对地址导致的 `object` SIGSEGV；回归 `backend_llvm_v3::test_v2_w10_10c_thread_local_globals_roundtrip_link_and_emit` 与 `ssa_ir_v3::test_v2_w10_10c_thread_local_globals_serde_roundtrip`）。

### 9.3 R2 RED/GREEN 与全量门禁证据（2026-12-30）

| 门禁 / 证据 | 结果 | 日志路径 |
|---|---|---|
| R2 RED logs（C/IR/Plugin/TLS/Drop） | SSE/zstd (`EXIT=101`)、Lua `ljumptab.h` (`EXIT=101`)、`Phi`/`Switch` (`EXIT=101`)、plugin 3 轮 (`EXIT=101`)、`obj`/`rayon_clap` SIGSEGV `RC=139` (`EXIT=1`) | `/tmp/utiny-w10c-red{,-lua,-phi,-plugin,-plugin2,-plugin3,-tls-drop}.log` |
| R2 GREEN（C/IR + 3 C/ARM64 语料 + 2 Rust 语料） | `backend_llvm_v3`+`preproc_v3`+`v2_w10_track10c_corpus` `EXIT=0`；`test_v2_w10_10c_rust_` `2/2` (`148.04s`, `EXIT=0`) | `/tmp/utiny-w10c-green.log`、`/tmp/utiny-w10c-green-plugin-tls.log` |
| `cargo fmt --all -- --check` + nightly `rustfmt` + `gofmt` + `bash -n` | `PASS`（`rc_fmt=0 rc_plugin_fmt=0 rc_gofmt=0 rc_bash=0`，`EXIT=0`） | `/tmp/utiny-w10c-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `PASS`（`0` warnings，`14.96s`，`EXIT=0`） | `/tmp/utiny-w10c-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（5 个严格零重叠分片：`part1` `33/433`、`part2` `1/3`、`part3` `103/643`、`part4` `9/40`、`part5` `1/5`） | **`147` suites / `1,124` passed / `0` failed / `0` ignored / `0` overlap / `0` filtered / `0` SKIP**（较 `w10b-fix` `+1` suite / `+7` tests，`EXIT=0`） | `/tmp/utiny-w10c-tests.log`（及 `-part{1..5}.log`） |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`，`-- --nocapture`） | **`25/25 PASS`**（`0 SKIP`、`0` warnings，`225.01s`，`EXIT=0`） | `/tmp/utiny-w10c-plugin.log` |
| 仓外 C 语料 **`11/11`**（release `utiny` `-O2`） | **`passed=11 failed=0`**（`zstd.o` `sha256:e15b28b5330bfdcb21a00f64088c4379959a652bf1b8b2185e90900be6c3f11d`、`lua.o` `sha256:9ad2368560d25ff18f8a2a411f0f50f8a36ade5bfd3d74996291ad74917ce7b2`、`sqlite3.o` `sha256:bdee1093234679b6916eb370e2820091bcd0b4db15e285d6eac67bda29409286` 与 `w10b-fix` 逐字节一致，`EXIT=0`） | `/tmp/utiny-w10c-corpus.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`PASS: self-check`，`EXIT=0`） | `/tmp/utiny-w10c-selfcheck.log` |

收口棘轮：`crates/*/src = 148 <= 150` `.rs`（`+0` 新增文件；`104,292` `.rs` + `1,649` `analyzer.go` = **`105,941`** LOC；Top-5：`c_v2/mod.rs = 2,711 <= 2,720`、`parallel.rs = 2,649 <= 2,720`、`c_v2/lower/mod.rs = 2,639`、`global_init.rs = 2,634`、`sema/decls.rs = 2,513`）；`plugins/*/src = 10` `.rs`（**`9,182`** LOC；max `intrinsics/mod.rs = 1,672 <= 1,800`）；`inst.rs = 33/35`；保护文件 vs `main` 零 diff（`Cargo.lock = 88` `[[package]]` / `71/71` 外部 crates）；`use super::*; = 0`（`crates/`、`plugins/`）；`*_fn.rs = 0`；零入库第三方源码；零遗留 `*.profraw`/`lcov.info`/`*.o`；`rustup default = stable-x86_64-unknown-linux-gnu`；`/tmp/utiny-corpus/{zstd,lua,musl,busybox}` 未被本轮修改。

## 10. Track 10D 实测记录（2026-12-30）

### 10.1 3 项低风险 P2 收口与覆盖率口径修正

1. `plugins/rustc_codegen_utiny/src/constant.rs:321-328`：`reserve_static` 的 `is_const` 同步加入 `.normalize_erasing_regions(TypingEnv::fully_monomorphized(), ...).is_freeze(self.tcx, TypingEnv::fully_monomorphized())`（与 `get_or_declare_static` 一致）。
2. `crates/utiny-driver/src/cache.rs:619-625`：`include_surface_paths_digest(ws)` 串联并去重模块级 `ws.modules[*].include_dirs`（回归 `test_v2_w10_10d_cov_module_include_dirs_invalidation`，覆盖 Track 10B-fix `P2-NEW-1`）。
3. `scripts/corpus/fetch-corpus.sh:59` 注释补充 `zstd v1.5.7` 与 `lua v5.4.7`；`docs/specs/SPEC-V2-WAVE10.md:305` 文案修正 `8 项` → `10 项`。
4. `tests/v2_w10_track10a.rs:377-383`：`macro_bomb` 在 `llvm-cov` 插桩下耗时 `4.31s`（未插桩 debug `1.57s < 2.0s`），增加 `#[allow(unexpected_cfgs)] let max_secs = if cfg!(coverage) { 10.0 } else { 2.0 };`，保持常规测试严格 `< 2.0s`。

### 10.2 Clean Sharded `llvm-cov` 覆盖率基线与终值（零重叠 6 分片、17 个 `-p` 全覆盖）

- **Post-10C 基线**（`/tmp/utiny-w10d-baseline-lcov.info`、`/tmp/utiny-w10d-cov-baseline.log`、`--fail-under-lines 80`、`EXIT=0`）：**`69,810 / 77,241 = 90.3795%` LH/LF**，**`69,416 / 76,169 = 91.1342%` DA**（`dup_sf=0`、`dup_da=0`）。
- **Track 10D 终值**（`/tmp/utiny-w10d-lcov.info`、`/tmp/utiny-w10d-cov.log`、`--fail-under-lines 91`、`EXIT=0`）：**`70,306 / 77,241 = 91.0216%` LH/LF**（**`+496` LH**、`dLF=0`、`+0.6421 pp`，达标 **`>= 91.0%`**；注：距 `91.2%` 弹性目标差 `0.1784 pp`），**`69,911 / 76,169 = 91.7841%` DA**（**`+495` DA**、`+0.6499 pp`，`dup_sf=0`、`dup_da=0`）。

| Crate / Top 模块 | Baseline LH/LF | Final LH/LF | 增量 (`dLH`) |
|---|---:|---:|---:|
| `crates/utiny-frontend-c` | `28,768 / 31,856` (`90.31%`) | `28,997 / 31,856` (`91.03%`) | **`+229`** |
| `crates/utiny-bridge-python` | `6,106 / 6,824` (`89.48%`) | `6,220 / 6,824` (`91.15%`) | **`+114`** |
| `crates/utiny-ir` | `6,391 / 6,950` (`91.96%`) | `6,462 / 6,950` (`92.98%`) | **`+71`** |
| `crates/utiny-backend-llvm` | `6,459 / 7,192` (`89.81%`) | `6,492 / 7,192` (`90.27%`) | **`+33`** |
| `crates/utiny-driver` | `7,525 / 8,340` (`90.23%`) | `7,554 / 8,340` (`90.58%`) | **`+29`** |
| `crates/utiny-cli` | `893 / 969` (`92.16%`) | `903 / 969` (`93.19%`) | **`+10`** |
| `crates/utiny-bridge-go` | `2,909 / 3,268` (`89.01%`) | `2,916 / 3,268` (`89.23%`) | **`+7`** |
| `crates/utiny-bridge-rust` | `3,022 / 3,346` (`90.32%`) | `3,025 / 3,346` (`90.41%`) | **`+3`** |

主要文件增益：`c_v2/mod.rs` (`+86` → `1,374/1,531 = 89.7%`)、`mem_opt.rs` (`+68` → `699/739 = 94.6%`，含 Track 10B-fix `P2-NEW-4` 直接单测)、`bridge-python/ssa_lower/mod.rs` (`+54` → `1,126/1,243 = 90.6%`)、`emit/inst.rs` (`+30` → `1,615/1,698 = 95.1%`)、`sema/exprs.rs` (`+29`)、`sema/decls.rs` (`+26`)、`bridge-python/lib.rs` (`+22`)、`artifact_io.rs` (`+19`)、`bridge-python/ssa_lower/func_emit.rs` (`+19`)、`bridge-python/ast_bridge/mod.rs` (`+19`)、`inline_asm.rs` (`+16`)、`const_eval.rs` (`+14`)、`preproc/lexer.rs` (`+13`)、`labels.rs` (`+11`)、`lower/mod.rs` (`+11`)、`lower/expr/mod.rs` (`+10`)、`cli/main.rs` (`+10` → `120/130 = 92.3%`)、`span.rs` (`+9`)、`graph.rs` (`+8`)、`bridge-go/abi.rs` (`+7`)、`bridge-rust/compiler.rs` (`+3`)。

### 10.3 新增测试与全量门禁证据（2026-12-30）

新增真实行为与错误路径测试（`+1 suite / +13 tests`，零虚假覆盖、零 `SKIP`、零 `use super::*;`）：
- `crates/utiny-ir/tests/ssa_passes.rs`：`test_v2_w10_10d_cov_mem_opt_edges_and_aliases`（`TEST-V2-W10-10D-COV-MEMOPT-01`，覆盖 `P2-NEW-4` 多跳强别名 `a2->a1->g0`、`ExternWeak`、函数/全局名冲突、重复/循环别名、`dist==31/32`、`i2/i4/i7/i12` 与 `i8->i1`/`i16->i12` DSE、易失 `Memcpy`/`Memset` 屏障）。
- `crates/utiny-ir/tests/v2_w9_track9d_ir.rs`：`test_v2_w10_10d_cov_verify_variadic_unsized`（`TEST-V2-W10-10D-COV-IR-VERIFY-01`）。
- `crates/utiny-cli/tests/compiler_cli.rs`：`test_v2_w10_10d_cov_cli_usage_edges`（`TEST-V2-W10-10D-COV-CLI-01`）。
- `tests/v2_w10_track10d_coverage.rs`：`10` 项（`TEST-V2-W10-10D-COV-*`，含 `m.include_dirs` 缓存失效、C23/aarch64 ABI 扁平化、二合符/C23 浮点后缀/`f80` 边界、全局初始化/标签/内联汇编、C `sema` 错误、`transparent_union`、纯 AOT Python `infer_scalar_ty_with` + 6 路 `FCmp`、非 UTF-8 Python `E-PY-LEX`、隔离环境变量子进程 `E-PY-TOOLCHAIN`/`E-RUST-COMPILE`/无 `HOME` Go、混合 C+C++ LTO、`artifact_io` 写失败、`BitCast`/`VaArg`）。

| 门禁 | 结果 | 日志路径 |
|---|---|---|
| `llvm-cov` baseline（6 分片，零重叠） | **`69,810 / 77,241 = 90.3795%`** LH/LF，`EXIT=0` | `/tmp/utiny-w10d-cov-baseline.log`、`/tmp/utiny-w10d-baseline-lcov.info` |
| `llvm-cov` final（6 分片，零重叠，`--fail-under-lines 91`） | **`70,306 / 77,241 = 91.0216%`** LH/LF、**`91.7841%`** DA，`EXIT=0` | `/tmp/utiny-w10d-cov.log`、`/tmp/utiny-w10d-lcov.info` |
| `cargo fmt --all -- --check` + nightly `rustfmt` + `gofmt` + `bash -n` | `PASS`（`rc_fmt=0 rc_plugin_fmt=0 rc_gofmt=0 rc_bash=0`，`EXIT=0`） | `/tmp/utiny-w10d-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `PASS`（`0` warnings，`3.91s`，`EXIT=0`） | `/tmp/utiny-w10d-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（4 个零重叠分片：`part1` `33/436`、`part2` `2/5`、`part3` `57/366`、`part4` `56/330`） | **`148` suites / `1,137` passed / `0` failed / `0` ignored / `0` filtered / `0` SKIP / `overlap=0` / `missed=0`**，`EXIT=0` | `/tmp/utiny-w10d-tests.log`（及 `-part{1..4}.log`） |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`） | **`25/25 PASS`**（`0 SKIP`、`0` warnings，`227.33s`，`EXIT=0`） | `/tmp/utiny-w10d-plugin.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`PASS: self-check`，`EXIT=0`） | `/tmp/utiny-w10d-selfcheck.log` |

收口棘轮：`crates/*/src = 148 <= 150` `.rs`（`+0` 新增文件；`104,298` `.rs` + `1,649` `analyzer.go` = **`105,947`** LOC；Top-5：`c_v2/mod.rs = 2,711 <= 2,720`、`parallel.rs = 2,649 <= 2,720`、`c_v2/lower/mod.rs = 2,639`、`global_init.rs = 2,634`、`sema/decls.rs = 2,513`）；`plugins/*/src = 10` `.rs`（**`9,189`** LOC；max `intrinsics/mod.rs = 1,672 <= 1,800`）；`inst.rs = 33/35`；保护文件 vs `main` 零 diff（`Cargo.lock = 88` `[[package]]` / `71` 外部 crates）；非测试 `use super::*; = 0`；`*_fn.rs = 0`；`target/llvm-cov-target` 已删除；仓内零遗留 `*.profraw`/`lcov.info`/非缓存 `*.o`；`rustup default = stable-x86_64-unknown-linux-gnu`。

## 11. Track 10E 实测记录与 Wave 10 收口总结（2026-12-30）

### 11.1 空闲基准核验与 `walk_include_surface_dir` 热点微修

在隔离临时副本（严禁修改 `/tmp/utiny-corpus/`）上执行 release `utiny` 基准核验，首轮剖析发现 Track 10B-fix 新增的 `crates/utiny-driver/src/cache.rs` `walk_include_surface_dir` 逐条调用 `fs::symlink_metadata(&path)`（Linux `include/` 8,192 条目触发 8,192 次 `lstat` 系统调用，内联 Python 微基准对照 `use_lstat=True 66.58–80.05 ms` vs `d_type 19.71–20.18 ms`［临时内联微基准，`/tmp/utiny-w10e-*` 未保留独立日志文件］，`gcd.c` 从 `w9e` `0.15–0.16s` 升至 `/tmp/utiny-w10e-bench-before.log` 记录的 BEFORE `0.20s`）。施加零 `Cargo.lock` 最小修复：改为复用 `DirEntry::file_type()`（不跟随符号链接，语义与排序 100% 等价，`cache.rs` `673 → 672` LOC，+6/-7，净 `-1` 行）。

| 基准项（release `utiny`，隔离副本，`-O2 --full`） | Wave 9E (`a01c5f5`) | 10E BEFORE（`lstat`，`/tmp/utiny-w10e-bench-before.log`） | 10E AFTER（`DirEntry::file_type()`，`/tmp/utiny-w10e-bench.log`） | 对比与 SHA256 等价证明 |
|---|---:|---:|---:|---|
| `Linux v6.6.70` 24-TU **`w=1`** | `32.710s` (`sum=32.599s`) | `33.419s` (`sum=33.332s`) \* | **`31.348s`** (`sum=31.266s`) | **`-4.2%`** vs `w9e` / **`-6.2%`** vs BEFORE / **`1.67x`** vs 5B (`52.394s`)；`183,128 B`；`598891f0794e5762dfcf97f5b7f15aa718b76fe98fa0309e0d09c0b77261f0d1`（`IDENTICAL` vs `w9e`） |
| `Linux v6.6.70` 24-TU **`w=4`** | `8.191s` (`sum=30.846s`) | `9.159s` (`sum=35.000s`) \* | **`8.847s`** (`sum=33.438s`) | **`-3.4%`** vs BEFORE / **`+8.0%`** vs `w9e`（`loadavg_before=1.76`，`sysctl.c`/`mprotect.c`/`backing-dev.c` 存在多核调度波动）/ **`1.53x`** vs 5B (`13.555s`)；`w=1 == w=4` `24/24 IDENTICAL` |
| `sqlite3.c`（`261,463` LOC） | `39.148s` / `1,572,152 B` | `38.439s` / `1,572,072 B` | **`39.354s`** / **`1,572,072 B`** | **`+0.5%`** vs `w9e`，体积 **`-80 B`**（`MemOptPass`）；`sha256=bdee1093234679b6916eb370e2820091bcd0b4db15e285d6eac67bda29409286`（与 10B/10B-fix/10C 一致） |
| `zstd` `lib/compress/zstd_compress.c` | — | `2.498s` / `107,592 B` | **`2.596s`** / **`107,592 B`** | `sha256=e15b28b5330bfdcb21a00f64088c4379959a652bf1b8b2185e90900be6c3f11d`（与 10C 一致） |
| `lua` `lvm.c` | — | `10.555s` / `233,376 B` | **`11.378s`** / **`233,376 B`** | `sha256=9ad2368560d25ff18f8a2a411f0f50f8a36ade5bfd3d74996291ad74917ce7b2`（与 10C 一致） |

\* 注：BEFORE 复测（仅 Linux 24-TU：`w=1 31.870s (sum=31.787s)` / `w=4 9.663s (sum=35.733s)` 及第三轮 `w=4 8.901s (sum=34.258s)`）为临时敏感性复测，未保留独立日志文件；上表全部正式数值均逐字取自 `/tmp/utiny-w10e-bench-before.log` 与 `/tmp/utiny-w10e-bench.log`（其中 `lib/math/gcd.c` 由 BEFORE `0.20s` 回落至 AFTER `0.17–0.18s`）。

### 11.2 确定性与增量/并行等价回归（`TEST-V2-W10-10E-PERF-01`）

新增 `tests/v2_w10_track10e_perf.rs`（`+1 suite / +1 test`）：构建 3 TU C 工程（`a.c -> a.h`、`b.c -> b.h`、`c.c`），包含深层嵌套宏（`##`/`#` 及 9 层转发）、`W-UNUSED-PARAM` 与 `W-C11-IMPLICIT-NARROWING` 警告溯源、块内 Store-to-Load Forwarding 与 DSE 候选；在 **`-O0`**（单 TU `utiny-db` 闭包生效）与 **`-O2`**（`MemOptPass` 生效）两档下分别验证 5 种模式（`--full --jobs 1` 两次、增量 `--jobs 1`、`--full --jobs 4`、增量 `--jobs 4`），断言 `.o` 字节与全部 JSON 诊断（含警告与宏溯源，零丢警告）100% 逐字节一致，且 `bytes_o0 != bytes_o2`（实测 `1.75s` 通过）。

### 11.3 `AC-W10-01..10` 闭环验收表

| ID | 状态 | 关键证据与日志 |
|---|---|---|
| `AC-W10-01` | ✅ 完成（10A） | §7.1：`builtins.rs` → `builtins/{mod,atomics,float_meta}.rs`；`crates/*/src = 148 <= 150`、max `2,711 <= 2,720`、`use super::*; = 0`、`*_fn.rs = 0` |
| `AC-W10-02` | ✅ 完成（10A/10A-fix） | §7.2/§7.5：18 项内建 + 12 个 `__builtin_c11_atomic_*`（`103/103` 全闭环）、浮点常量求值、未知 `__builtin_*` 发 `E-C-UNDEF` |
| `AC-W10-03` | ✅ 完成（10A/10A-fix） | §7.2/§7.5：`ExpandBudget` + `MAX_EXPAND_DEPTH` 单诊断停机；`E20(1)` debug `< 2s` |
| `AC-W10-04` | ✅ 完成（10A/10A-fix） | §7.2/§7.5：128-bit 位域精确范围校验与写入、标量指针 `CompoundLiteral` 直降、`(int *)(unsigned __int128)&g` 发 `E-C-INIT`、微抛光完成 |
| `AC-W10-05` | ✅ 完成（10B/10B-fix） | §8.1/§8.5：`MemOptPass` 块内转发/DSE、32 步截断逃逸、`SymbolAlias` 双向投毒、非整字节整数 DSE 守卫、`inst.rs = 33/35` |
| `AC-W10-06` | ✅ 完成（10B/10B-fix/10D/10E） | §8.1/§8.5/§10.1/§11.1：`utiny-db` 单 TU `#include` 闭包、`include_surface_paths_digest` 改用 `DirEntry::file_type()`、`TEST-V2-W10-10E-PERF-01` |
| `AC-W10-07` | ✅ 完成（10C/10E） | §9.1/§11.4：`zstd v1.5.7`（26 TUs `1,507 B`）、`lua v5.4.7`（32 TUs `307 B`）、ARM64 `musl 1.2.5`/`busybox 1.36.1` `BYTE_IDENTICAL`；`11/11` `/tmp/utiny-w10e-corpus.log` |
| `AC-W10-08` | ✅ 完成（10C/10E） | §9.1/§11.4：离线 `object`/`memchr`/`hashbrown`/`indexmap`（`202 B`）+ `rayon`/`clap`（`328 B`）`BYTE_IDENTICAL`；`25/25` `/tmp/utiny-w10e-plugin.log` |
| `AC-W10-09` | ✅ 完成（10D/10E） | §10.2/§11.4：clean sharded `llvm-cov` **`70,307 / 77,241 = 91.0229%` LH/LF**、**`69,912 / 76,169 = 91.7854%` DA**（`--fail-under-lines 91`, `/tmp/utiny-w10e-lcov.info`） |
| `AC-W10-10` | ✅ 完成（已合入 main） | 全部技术门禁达成（见 §11.4）；全分支独立只读终审 `PASS WITH NOTES (0 P0 / 0 P1 / 3 P2)`，3 项文档 P2 已收口；经用户对话框签核，已 fast-forward 合入并推送至 `origin/main`，保留 `origin/feat/v2-wave10` |

### 11.4 最终全量门禁与宪法棘轮（2026-12-30）

| 门禁 | 结果 | 日志路径 |
|---|---|---|
| `cargo fmt --all -- --check` + nightly `rustfmt` + `gofmt -l analyzer.go` + `bash -n` | `PASS`（`rc_fmt=0 rc_plugin_fmt=0 rc_gofmt=0 rc_bash=0`，`EXIT=0`） | `/tmp/utiny-w10e-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `PASS`（`0` warnings，`12.41s`，`EXIT=0`） | `/tmp/utiny-w10e-clippy.log` |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（4 个严格零重叠分片：`part1` `33/436`、`part2` `2/5`、`part3` `57/366`、`part4` `57/331`） | **`149` suites / `1,138` passed / `0` failed / `0` ignored / `0` filtered / `0` SKIP / `dup=0` / `overlap=0` / `missed=0`**，`EXIT=0` | `/tmp/utiny-w10e-tests.log`（及 `-part{1..4}.log`） |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`, `SYSROOT_LIB`, `-- --nocapture`） | **`25/25 PASS`**（`0 SKIP`、`0` warnings，`229.76s` / `ELAPSED=230.07s`，`EXIT=0`） | `/tmp/utiny-w10e-plugin.log` |
| 仓外 C 语料 **`11/11`**（release `utiny` `-O2`） | **`passed=11 failed=0`**（`ELAPSED=71.83s`，`EXIT=0`） | `/tmp/utiny-w10e-corpus.log` |
| Clean sharded `llvm-cov`（6 零重叠分片、17 个 `-p` 全覆盖，`--fail-under-lines 91`） | **`70,307 / 77,241 = 91.0229%` LH/LF**、**`69,912 / 76,169 = 91.7854%` DA**（`dup_sf=0`、`dup_da=0`，`target/llvm-cov-target` 与 `*.profraw` 已清除，`EXIT=0`） | `/tmp/utiny-w10e-cov.log`、`/tmp/utiny-w10e-lcov.info` |
| `bash scripts/self-check.sh`（于 `INSTANCE.md` 同步后运行） | **`4/4 PASS`**（`PASS: self-check`，`EXIT=0`） | `/tmp/utiny-w10e-selfcheck.log` |

最终棘轮核验：`crates/*/src = 148 <= 150` `.rs`（`104,297` `.rs` + `1,649` `analyzer.go` = **`105,946`** LOC；Top-5：`c_v2/mod.rs = 2,711 <= 2,720`、`parallel.rs = 2,649 <= 2,720`、`c_v2/lower/mod.rs = 2,639`、`global_init.rs = 2,634`、`sema/decls.rs = 2,513`）；`plugins/*/src = 10` `.rs`（**`9,189`** LOC；Top-3：`intrinsics/mod.rs = 1,672 <= 1,800`、`lower/rvalue.rs = 1,308`、`lower/term.rs = 1,305`）；`inst.rs = 33/35`；保护文件 vs `main` 零 diff（`Cargo.toml`、`Cargo.lock = 88` `[[package]]` / `71/71` 外部 crates、`plugins/rustc_codegen_utiny/Cargo.toml`、`crates/utiny-ir/src/ssa/inst.rs`）；`docs/project/INSTANCE.md = 78 <= 80` 行且保留全部必需标记；`use super::*; = 0`（非测试 `crates/` 与 `plugins/`）；`*_fn.rs = 0`；零入库第三方源码；`target/llvm-cov-target` 不存在；仓内零遗留 `*.profraw`/`lcov.info`/非目标 `*.o`；`rustup default = stable-x86_64-unknown-linux-gnu`。
