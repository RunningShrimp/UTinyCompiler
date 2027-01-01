# SPEC-V2-WAVE11 · UTinyCompiler Wave 11 主计划规格（11A → 11B → 11C → 11D → 11E）

- **状态**：已批准并 fast-forward 合入 `main`（2026-12-31；全分支独立只读终审 `0 P0 / 0 P1 / 4 P2`，4 项文档/卫生 P2 已收口；经用户对话框签核合入，基线 `main @ 317b0a9`）
- **基线提交**：`main @ 317b0a91630ae00902b141dac85e469bc600e5be`（短 SHA：`317b0a9`）
- **上游规格**：[SPEC-V2-WAVE10](./SPEC-V2-WAVE10.md)、[SPEC-V2-WAVE9](./SPEC-V2-WAVE9.md)、[SPEC-V2-WAVE8](./SPEC-V2-WAVE8.md)、[SPEC-V2-WAVE7](./SPEC-V2-WAVE7.md)、[SPEC-V2-WAVE6](./SPEC-V2-WAVE6.md)、[SPEC-V2-WAVE5](./SPEC-V2-WAVE5.md)、[SPEC-V2-WAVE4](./SPEC-V2-WAVE4.md)、[SPEC-V2-REBUILD](./SPEC-V2-REBUILD.md)、[SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md)、[constitution.md](./constitution.md)（C11、R2 TDD、R5 零 `Cargo.lock` 变更）
- **执行原则**：宪法 **C11「每一行代码都是负担」**、严格 TDD（R2，红态先于实现）、零虚假标准库/零入库第三方源码、零未经批准依赖变更（R5）、严禁修改 `/tmp/utiny-corpus/`。

## 1. 背景与定量基线（`main @ 317b0a9`，2026-12-30）

Wave 10（`10A → 10B → 10C → 10D → 10E` 及终审文档 P2 收口）已 fast-forward 合入 `main @ 317b0a9`，现行实测基线如下：

- **文件与代码规模**：
  - `crates/*/src = 148/150` `.rs` 文件（`104,297` `.rs` + `1,649` `crates/utiny-bridge-go/src/analyzer.go` = **`105,946`** 总 LOC）。
  - `crates/*/src` Top-5 单文件：`crates/utiny-frontend-c/src/c_v2/mod.rs = 2,711`、`crates/utiny-driver/src/parallel.rs = 2,649`、`crates/utiny-frontend-c/src/c_v2/lower/mod.rs = 2,639`、`crates/utiny-frontend-c/src/c_v2/lower/global_init.rs = 2,634`、`crates/utiny-frontend-c/src/c_v2/sema/decls.rs = 2,513`。
  - `plugins/*/src = 10` `.rs` 文件（**`9,189`** LOC；最大单文件 `plugins/rustc_codegen_utiny/src/intrinsics/mod.rs = 1,672 <= 1,800`）。
- **测试与语料基线**：`149` suites / **`1,138` passed** / `0` failed / `0` ignored；nightly 插件 **`25/25 PASS`**（`0 SKIP`、`0` warnings）；仓外 C 语料 **`11/11 PASS`**（含锁定版 `sqlite3 3.49.2`、`zstd v1.5.7`、`lua v5.4.7`）。
- **干净覆盖率基线**（`/tmp/utiny-w10e-lcov.info`）：**`91.0229%` LH/LF（`70,307 / 77,241`）** / **`91.7854%` DA（`69,912 / 76,169`）**。
- **空闲性能基线**（release `utiny`，`-O2 --full`）：`Linux v6.6.70` 24-TU `-O2` **`w=1 31.348s`**（较 Wave 5B **`1.67x`**）/ **`w=4 8.847s`**（较 Wave 5B **`1.53x`**），`sqlite3.c` **`39.354s`**（`1,572,072 B`），`zstd_compress.c` **`2.596s`**（`107,592 B`），`lua lvm.c` **`11.378s`**（`233,376 B`）。
- **IR、依赖与卫生**：`crates/utiny-ir/src/ssa/inst.rs = 33/35` 变体、`Cargo.lock = 71/71` 外部 crates（共 `88` 个 `[[package]]` 条目，含 `17` 个 workspace 成员）、`use super::*; = 0`、`*_fn.rs = 0`、`rustup default = stable-x86_64-unknown-linux-gnu`。

## 2. R5 与宪法硬约束（2026-12-30）

| 约束项 | 范围与阈值 | 第三方 `Cargo.lock` 影响 | 状态 |
|---|---|---|---|
| 第三方依赖清单冻结 | `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml`：`0` diff（`71/71` 外部 crates，`88` `[[package]]`） | `0` | **硬约束（R5）** |
| `inst.rs` 变体上限 | `crates/utiny-ir/src/ssa/inst.rs`：`33/35`（`0` 新增 `Inst` 变体） | `0` | **硬约束** |
| 零入库第三方源码 | 所有外部语料严格隔离存于 `/tmp/utiny-corpus/`（锁定上游 SHA，严禁修改 `/tmp/utiny-corpus/`） | `0` | **硬约束** |
| 源文件数与单文件棘轮 | `crates/*/src` 目标 **`<= 143`**（11A 收口后 **`<= 142`**；宪法硬顶 `<= 150`）；max `crates/*/src <= 2,650` LOC（11A 由 `2,720` 收紧）；max `plugins/*/src <= 1,800` LOC | `0` | **硬约束** |
| 代码与仓库卫生 | `use super::*; = 0`、`*_fn.rs = 0`、仓内零遗留 `*.profraw`/`lcov.info`/`target/llvm-cov-target`/`*.o`（输出至 `/tmp/utiny-w11*-lcov.info` 并删 `target/llvm-cov-target`）、`rustup default = stable-x86_64-unknown-linux-gnu` | `0` | **硬约束** |

## 3. 五轨路线图与任务分解（`11A → 11B → 11C → 11D → 11E`，2026-12-30 用户签核决策 A1/A2/A3/A4）

### Track 11A：激进 C11 槽位回收（`148 → 142/150`）、棘轮收紧（`<= 2,650`）与 8 项真实缺陷修复

- **激进 C11 槽位回收（净 `-6` `.rs` 文件，`148 → 142/150`）**：
  - `crates/utiny-base/src/intern.rs`：若确认 `0` 外部调用方与契约引用则直接删除（`-1`），否则内联至消费模块（`-1`）；
  - 内联 5 个微小/单职责转发文件：`crates/utiny-bridge-kit/src/process.rs`（`-1`）、`crates/utiny-db/src/inputs.rs`（`-1`）、`crates/utiny-frontends/src/registry.rs`（`-1`）、`crates/utiny-frontend-kit/src/{diag.rs,token_stream.rs}`（`-2`）；
  - 合并私有 `crates/utiny-driver/src/{abi_header.rs,abi_manifest.rs}` → `abi_export.rs`（`-1`）；
  - 无损抽离 `crates/utiny-frontend-c/src/c_v2/f80.rs`（`+1`，`c_v2/mod.rs` 由 `2,711 → ~1,750` LOC）；
  - 净变化：`-7 + 1 = -6`，即 `148 → 142/150`；零 `use super::*;`，零 `*_fn.rs`，符号与契约 100% 守恒。
- **测试外移与单文件棘轮收紧**：
  - 将 `crates/utiny-driver/src/parallel.rs` 尾部 281-LOC `#[cfg(test)]` 迁至 `crates/utiny-driver/tests/`（`parallel.rs` 由 `2,649 → ~2,370` LOC）；
  - 将 `crates/*/src` 单文件 LOC 棘轮由 `<= 2,720` 收紧至 **`<= 2,650`**（max `plugins/*/src <= 1,800` 保持不变）。
- **8 项真实缺陷修复（严格 R2 TDD，先红后绿）**：
  1. `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs`：修复非位域标量全局浮点转整型处理，并修复大端（BE）下 `write_bitfield_const` 的字节/位序写入；
  2. `crates/utiny-ir/src/ssa/linker.rs`：跨模块链接检测 TLS 与非 TLS 同名全局冲突，发射 **`E-SSA-GLOBAL`**；
  3. `crates/utiny-ir/src/ssa/passes/simplify_cfg.rs`：修复带掩码（masked）`ConstInt` 分支/开关折叠；
  4. `crates/utiny-frontend-c/src/c_v2/lower/stmt/labels.rs`：补齐 `collect_label_tags_in_expr` 对子表达式的递归标签收集；
  5. `crates/utiny-frontend-c/src/c_v2/sema/exprs.rs`：补齐 `__builtin_expect*` 与 `__builtin_assume_aligned` 的参数个数（arity）与常量性校验；
  6. `plugins/rustc_codegen_utiny/src/lower/place.rs`：`find_unsize_tails` 跳过 ZST / `PhantomData` 字段，避免错误尾字段匹配；
  7. `crates/utiny-driver/src/cache.rs` + `crates/utiny-driver/src/parallel.rs`：`cache.rs` 改为 fail-closed `Option<[u8; 32]>` 并对 `include_dirs` 执行规范化（canonical）去重；`parallel.rs` 在 `-O1/-O2/-O3` 下经 `__OPTIMIZE__` 精确启用单 TU 作用域 `#include` 闭包（消除保守全量回退）；
  8. `tests/v2_w10_track10d_coverage.rs`：修复 `test_v2_w10_10d_cov_module_include_dirs_invalidation` 单 `Session` 下的遮蔽缺陷，确保真实覆盖模块级 `include_dirs` 失效路径。

### Track 11B：中端优化升级（`inst.rs = 33/35`，`<= 142/150` 文件，`+0` 新增 `.rs`）

- **`SroaPass`（`crates/utiny-ir/src/ssa/passes/sroa.rs`）**：
  - 支持定长结构体 `Memcpy` 拆解为逐字段标量读写；
  - 支持嵌套标量结构体（深度上限 `4` / 字段总上限 `32`）；
  - 支持小型定长标量数组（`N <= 8`）标量替换。
- **`MemOptPass`（`crates/utiny-ir/src/ssa/passes/mem_opt.rs`）**：
  - 实现跨基本块支配树（dominator-tree）Store-to-Load 与冗余 Load 转发（在汇合点与循环头保守失效，严格遵守 `volatile`/原子/调用/别名逃逸屏障）；
  - 支持 `Memset(0)` 零值前向转发；
  - 实现区间精确（range-precise）的 `Memcpy` / `Memset` 杀除与反向死写消除（backward DSE）。
- **`InlinePass`（`crates/utiny-ir/src/ssa/passes/inline.rs`）**：
  - 将被内联函数体内的入口静态 `Alloca { count: None }` 上提至调用方入口块，避免循环内栈增长；
  - 收尾轮次执行后内联清理管线（`SimplifyCfg → Sroa → Mem2Reg → MemOpt → Dce`）；
  - 区分 `-O1` 与 `-O2/-O3` 内联与优化策略档位。

### Track 11C：旗舰自举与重型多语言语料扩张（插件 `25 → 28/28`，C 语料 `11 → 13/13`，零入库第三方源码）

- **Rust 插件自举（`rustc_codegen_utiny`）**：
  - 自举编译并实跑本仓库 **`utiny-abi` + `utiny-base` + `utiny-ir`**（约 `14.5k` LOC），执行 `verify_ssa` + `-O2` `PassManager` + `link_ssa_modules`，对比 stock `rustc` 达到 **`BYTE_IDENTICAL`**。
- **离线重型 Rust 生态语料扩展（`25/25 → 28/28 PASS`，`0 SKIP`，`0` warnings）**：
  - 离线验证 **`syn-3.0.12` + `quote` + `proc-macro2`** 组合；
  - 离线验证 **`parking_lot` + `crossbeam` + `smallvec` + `sha2`** 组合；
  - 均完成 `debug` / `--release` / 隔离 SSA 优化归因，对比 stock `rustc` 达到 **`BYTE_IDENTICAL`**。
- **新增锁定版仓外 C 语料（`fetch-corpus.sh` `12/12 → 14/14`，`v2-native-corpus.sh` `11/11 → 13/13`）**：
  - **`pcre2`** 与 **`quickjs`**（锁定上游 SHA，隔离存于 `/tmp/utiny-corpus/`，严禁修改 `/tmp/utiny-corpus/`），完成 4 路（`clang-18` / `utiny` x86_64 / `aarch64-linux-gnu-gcc` / `utiny` ARM64 `qemu-aarch64-static`）**`BYTE_IDENTICAL`** 差分验证。
- **ARM64 `Linux v6.6.70` 核心 TU**：
  - 在 `TempDir` 隔离副本下交叉编译 `Linux v6.6.70` 核心 TUs 为 `ELF64 EM_AARCH64` 并核验有效性与结构约束。
- **五语言原生混编**：
  - 基于 `utiny.abi.v1` 打通 **C + C++ + Rust + Go `c-archive` + Python C-ABI** 五语言原生混编与端到端实跑校验。

### Track 11D：真实边界覆盖率冲刺 `91.0229%` → `>= 92.0%` LH/LF

- 补强真实行为与错误路径测试（约 `+755` LH；严禁空壳测试或为凑覆盖率改动 `crates/*/src`），并顺带收口 11A–11C 审计中确认安全的 `P2` 项。重点目标模块：
  - `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs`
  - `crates/utiny-frontend-c/src/c_v2/lower/mod.rs`（`_Complex` / `__int128` / `_BitInt` 的 SysV / AAPCS64 ABI）
  - `crates/utiny-frontend-c/src/c_v2/lower/expr/mod.rs`（VLA 指向类型维度求值）
  - `crates/utiny-frontend-c/src/c_v2/sema/decls.rs`
  - `crates/utiny-bridge-{cpp,go,rust}/src/compiler.rs`
  - `crates/utiny-driver/src/{parallel,artifact_io}.rs`
  - `crates/utiny-ir/src/ssa/{verify/inst_checks,linker}.rs`
- 统一输出至 `/tmp/utiny-w11*-lcov.info` 并立即清理 `target/llvm-cov-target`。

### Track 11E：剖析门控零行为变更编译提速、终门禁与 Wave 11 收口

- **剖析门控性能优化（零行为变更、零 `Cargo.lock` 改动、`.o` SHA256 BEFORE==AFTER 精确相等）**：
  - `crates/utiny-backend-llvm/src/emit/inst.rs`：消除 `blocks_out.insert_str` memmove 以及热路径 `val_str` / `format!` 分配抖动；
  - 在不改变 CFG 的连续 Pass 间共享/缓存 `SsaCfg`，并在 `InlinePass` 每模块一次预计算 callee 内联资格；
  - 在热点 `passes/` 中用稠密 `Vec` 表替代 `BTreeMap` / `BTreeSet<ValueId>`。
- **确定性与 `-O2` 复用回归（`TEST-V2-W11-11E-PERF-01`）**：
  - 5 模式（`--full --jobs 1` 两次、增量 `--jobs 1`、`--full --jobs 4`、增量 `--jobs 4`）`-O0` / `-O2` 逐字节产物与诊断（零丢警告）等价校验；
  - `-O2` 单 TU 作用域头文件 **`Reuse`** 命中校验。
- **空闲 release 基准与终门禁**：
  - 复跑 `Linux v6.6.70` 24-TU `-O2`（`w=1`/`w=4`）、`sqlite3.c`、`zstd_compress.c`、`lua lvm.c` BEFORE/AFTER（精确 SHA256 等价）；
  - 跑通 `13/13` C 语料、`28/28` nightly 插件（`0 SKIP`、`0` warnings）、干净 `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w11e-lcov.info --fail-under-lines 92`、`bash scripts/self-check.sh`（`4/4 PASS`）；
  - 同步本规格实测章节与 [INSTANCE.md](../project/INSTANCE.md)（`<= 80` 行），通过全分支独立只读终审（`0 P0 / 0 P1`）并获得**用户签核**后方可合入 `main`。

## 4. EARS 验收准则总表（`AC-W11-01..10`）

| ID | 归属 | EARS 准则 | 对应测试 ID / 证据 |
|---|---|---|---|
| `AC-W11-01` | 11A | WHEN 执行 C11 槽位回收（`intern.rs`、`process.rs`、`inputs.rs`、`registry.rs`、`diag.rs`、`token_stream.rs`、`abi_header.rs`+`abi_manifest.rs`→`abi_export.rs`）、抽离 `c_v2/f80.rs` 并外移 `parallel.rs` 281-LOC `#[cfg(test)]`, THEN `crates/*/src` SHALL 为 **`142 <= 143`**（硬顶 `<= 150`）、max `crates/*/src <= 2,650` LOC、`c_v2/mod.rs ~ 1,750`、`parallel.rs ~ 2,370`、`use super::*; = 0`、`*_fn.rs = 0`，符号与契约 100% 守恒。 | `TEST-V2-W11-11A-SLOTS-*` + 布局/行数校验 |
| `AC-W11-02` | 11A | WHEN 触发 8 项缺陷对应场景（非位域 float→int 与 BE `write_bitfield_const`、TLS/非 TLS 链接冲突、masked `ConstInt` 折叠、标签子表达式收集、`__builtin_expect*`/`__builtin_assume_aligned` 元数与常量检查、插件 ZST/`PhantomData` `find_unsize_tails`、`cache.rs` fail-closed/规范化去重与 `-O1/-O2/-O3` `__OPTIMIZE__` 闭包、单 `Session` 模块 `include_dirs` 失效）, THEN 8 项缺陷 SHALL 全部按 R2 TDD 红转绿闭环（TLS 冲突发 `E-SSA-GLOBAL`）。 | `TEST-V2-W11-11A-BUG-*` |
| `AC-W11-03` | 11B | WHEN 在 `SsaModule<Verified>` 上运行升级后的 `SroaPass`, THEN SHALL 支持定长结构体 `Memcpy` 拆解、嵌套标量结构体（深度 `4` / 上限 `32`）与小型定长标量数组（`N <= 8`），`inst.rs = 33/35`、`crates/*/src <= 142`。 | `TEST-V2-W11-11B-SROA-*` |
| `AC-W11-04` | 11B | WHEN 运行升级后的 `MemOptPass` 与 `InlinePass`, THEN `MemOptPass` SHALL 支持跨块支配树转发（汇合点/循环头保守失效）、`Memset(0)` 零转发与区间精确 `Memcpy`/`Memset` 杀除/反向 DSE；`InlinePass` SHALL 支持入口静态 `Alloca { count: None }` 上提、末轮后内联清理（`SimplifyCfg → Sroa → Mem2Reg → MemOpt → Dce`）与 `-O1` vs `-O2/-O3` 档位区分。 | `TEST-V2-W11-11B-MEMOPT-*` / `TEST-V2-W11-11B-INLINE-*` |
| `AC-W11-05` | 11C | WHEN 使用 `rustc_codegen_utiny` 自举编译 `utiny-abi`+`utiny-base`+`utiny-ir` 并运行 `verify_ssa`+`-O2` `PassManager`+`link_ssa_modules`，以及离线构建 `syn-3.0.12`+`quote`+`proc-macro2` 与 `parking_lot`+`crossbeam`+`smallvec`+`sha2`, THEN SHALL 全部对比 stock `rustc` 达到 `BYTE_IDENTICAL`（`28/28 PASS`、`0 SKIP`、`0` warnings）。 | `TEST-V2-W11-11C-SELFHOST-*` / `TEST-V2-W11-11C-RUST-*` |
| `AC-W11-06` | 11C | WHEN 通过 `fetch-corpus.sh`（`14/14`）与 `v2-native-corpus.sh`（`13/13`）验证锁定版 `pcre2` 与 `quickjs`（x86_64 + ARM64 `qemu-aarch64-static`）, THEN 4 路差分 SHALL 全部达到 `BYTE_IDENTICAL`（零入库第三方源码、严禁修改 `/tmp/utiny-corpus/`）。 | `TEST-V2-W11-11C-C-*` |
| `AC-W11-07` | 11C | WHEN 交叉编译 ARM64 `Linux v6.6.70` 核心 TUs（`ELF64 EM_AARCH64`）并执行五语言原生混编（C + C++ + Rust + Go `c-archive` + Python C-ABI over `utiny.abi.v1`）, THEN 产物与输出 SHALL 全部通过验证（`0 SKIP`）。 | `TEST-V2-W11-11C-ARM64-*` / `TEST-V2-W11-11C-POLYGLOT-*` |
| `AC-W11-08` | 11D | WHEN 补强目标模块真实边界与错误路径测试（含 `_Complex`/`__int128`/`_BitInt`、VLA 维度、`sema/decls.rs`、桥接编译器、`driver`、`ir/ssa`）, THEN 干净 `llvm-cov` LH/LF SHALL **`>= 92.0%`**（零空壳测试，输出至 `/tmp/utiny-w11*-lcov.info` 并删 `target/llvm-cov-target`）。 | `TEST-V2-W11-11D-COV-*` + `llvm-cov` 报告 |
| `AC-W11-09` | 11E | WHEN 实施 `emit/inst.rs`、共享 `SsaCfg`/预计算 `InlinePass` 资格与稠密 `Vec` 表优化并运行 `TEST-V2-W11-11E-PERF-01`, THEN 空闲 release 基准（`Linux` 24-TU、`sqlite3.c`、`zstd_compress.c`、`lua lvm.c`）BEFORE==AFTER SHA256 SHALL 完全相等，5 模式 `-O0`/`-O2` 等价与 `-O2` 头文件 `Reuse` 命中 SHALL 全部通过。 | `TEST-V2-W11-11E-PERF-01` + 基准日志 |
| `AC-W11-10` | 11E / 全局 | WHEN Wave 11 收口申请合入 `main`, THEN `Cargo.toml`/`Cargo.lock`（`71/71`）/`plugins/rustc_codegen_utiny/Cargo.toml` 零 diff、`inst.rs = 33/35`、`crates/*/src <= 143`（`<= 142`）、max `<= 2,650` / `<= 1,800`、`13/13` C 语料、`28/28` 插件、`llvm-cov --fail-under-lines 92`、`self-check.sh` `4/4 PASS`、`INSTANCE.md <= 80` 行、每轨与全分支独立只读终审 `0 P0 / 0 P1` 以及用户签核 SHALL 全部达成。 | 出口门禁与终审证据 |

## 5. 稳定测试 ID 登记（`TEST-V2-W11-*`）

- `TEST-V2-W11-11A-SLOTS-*`：C11 槽位回收（`148 → 142/150`）、`c_v2/f80.rs` 抽离、`parallel.rs` 测试外移与 `<= 2,650` 棘轮验证
- `TEST-V2-W11-11A-BUG-*`：8 项缺陷修复回归测试（非位域 float→int/BE `write_bitfield_const`、TLS `E-SSA-GLOBAL`、masked `ConstInt`、标签子表达式、`__builtin_expect*`/`__builtin_assume_aligned`、`find_unsize_tails` ZST/`PhantomData`、`cache.rs` fail-closed/canonical dedup 与 `-O1/-O2/-O3` `__OPTIMIZE__` 闭包、单 `Session` 模块 `include_dirs` 失效）
- `TEST-V2-W11-11B-SROA-*`：`SroaPass` 定长结构体 `Memcpy` 拆解、嵌套标量结构体（深度 `4`/上限 `32`）与小型定长标量数组（`N <= 8`）测试
- `TEST-V2-W11-11B-MEMOPT-*`：`MemOptPass` 跨块支配树转发、`Memset(0)` 零转发与区间精确 `Memcpy`/`Memset` 杀除/反向 DSE 测试
- `TEST-V2-W11-11B-INLINE-*`：`InlinePass` 入口静态 `Alloca { count: None }` 上提、末轮后内联清理管线与 `-O1` vs `-O2/-O3` 档位测试
- `TEST-V2-W11-11C-SELFHOST-*`：`rustc_codegen_utiny` 自举 `utiny-abi`+`utiny-base`+`utiny-ir`（`verify_ssa` + `-O2` `PassManager` + `link_ssa_modules`）差分测试
- `TEST-V2-W11-11C-RUST-*`：离线 `syn-3.0.12`+`quote`+`proc-macro2` 与 `parking_lot`+`crossbeam`+`smallvec`+`sha2` 插件 `debug`/`--release`/隔离 SSA 归因测试
- `TEST-V2-W11-11C-C-*`：`pcre2`、`quickjs` 4 路 x86_64/ARM64 `qemu-aarch64-static` 差分测试
- `TEST-V2-W11-11C-ARM64-*`：ARM64 `Linux v6.6.70` 核心 TUs（`ELF64 EM_AARCH64`）交叉编译验证
- `TEST-V2-W11-11C-POLYGLOT-*`：C + C++ + Rust + Go `c-archive` + Python C-ABI 基于 `utiny.abi.v1` 五语言原生混编测试
- `TEST-V2-W11-11D-COV-*`：真实边界与错误路径覆盖率加固测试（目标 `>= 92.0%` LH/LF）
- `TEST-V2-W11-11E-PERF-01`：5 模式 `-O0`/`-O2` 确定性、零丢警告与 `-O2` 单 TU 作用域头文件 `Reuse` 命中回归测试

## 6. 执行顺序与审计门禁（Execution Order & Audit Gates）

1. **执行顺序**：严格按 **`11A → 11B → 11C → 11D → 11E`** 串行推进；每项行为变更与缺陷修复严格执行 **R2 TDD**（保留红态与绿态日志证据）。
2. **保护文件与仓外语料**：零修改 `Cargo.toml` / `Cargo.lock`（`71/71`）/ `plugins/rustc_codegen_utiny/Cargo.toml` / `crates/utiny-ir/src/ssa/inst.rs`（`33/35`）；零入库第三方源码；严禁修改 `/tmp/utiny-corpus/`。
3. **每轨全量验证**：
   - `cargo fmt --all -- --check`（含插件 `rustfmt`、`gofmt`、`bash -n`）
   - `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`
   - `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`
   - `plugins/rustc_codegen_utiny` nightly 测试全量通过（11C 起 `28/28`，`0 SKIP`、`0` warnings）
   - 仓外 C 语料全量通过（11C 起 `13/13`）
   - `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w11*-lcov.info --fail-under-lines 91`（11D/11E 收紧至 `--fail-under-lines 92`；结束后立即删除 `target/llvm-cov-target` 与 `*.profraw`）
   - `bash scripts/self-check.sh`（`4/4 PASS`）
4. **逐轨独立只读审计**：每一轨（`11A / 11B / 11C / 11D / 11E`）完成后必须通过独立只读审计达成 **`0 P0 / 0 P1`** 方可进入下一轨。
5. **终审与合入守卫**：Wave 11 全轨完成后须完成全分支独立只读终审（`0 P0 / 0 P1`）、活体文档同步（本规格实测章节与 `INSTANCE.md <= 80` 行）并经 **`ask_question` 获得用户签核**，此前严禁合入 `main`。

## 7. Track 11A 实测记录（2026-12-30，分支 `feat/v2-wave11`）

### 7.1 C11 槽位回收与单文件棘轮（`148 → 142/150`，max `<= 2,650`）

- **净 `-6` `.rs` 文件（`148 → 142/150`）**：
  - 删除 `crates/utiny-base/src/intern.rs`（`-1`，确认全仓零调用方/契约引用，移除 `utiny-base/src/lib.rs` 的 `mod`/`pub use`）；
  - 内联 `crates/utiny-bridge-kit/src/process.rs`（`-1`）、`crates/utiny-db/src/inputs.rs`（`-1`）、`crates/utiny-frontends/src/registry.rs`（`-1`，同步更新 `tests/frontend_crate_layout.rs` 的 `FACADE_SRC_FILES = ["lib.rs"]`）、`crates/utiny-frontend-kit/src/{diag.rs,token_stream.rs}`（`-2`）至各自 `lib.rs`；
  - 合并私有 `crates/utiny-driver/src/{abi_header.rs,abi_manifest.rs}` → `crates/utiny-driver/src/abi_export.rs`（`-1`，更新 `analyze.rs` 的 `ssa_type_key` 引用）；
  - 抽离 `crates/utiny-frontend-c/src/c_v2/f80.rs`（`+1`，`935` LOC，显式导入零 `use super::*;`），`c_v2/mod.rs` 由 `2,711 → 1,786` LOC；
  - 外移 `crates/utiny-driver/src/parallel.rs` 尾部 `#[cfg(test)] mod tests`（281 LOC）至 `crates/utiny-driver/tests/v2_parallel_db_hooks.rs`（`+0` `src/` 槽位；`parallel.rs` 由 `2,649 → 2,389` LOC）。
- **规模与棘轮实测**：
  - `crates/*/src = 142/150` `.rs` 文件（`104,599` `.rs` + `1,649` `crates/utiny-bridge-go/src/analyzer.go` = **`106,248`** 总 LOC）；
  - Top-5 单文件：`global_init.rs = 2,646`、`lower/mod.rs = 2,639`、`sema/decls.rs = 2,513`、`parallel.rs = 2,389`、`emit/inst.rs = 2,343`（全部 **`<= 2,650`**）；
  - `plugins/*/src = 10` `.rs` 文件（`9,195` LOC；最大 `intrinsics/mod.rs = 1,672 <= 1,800`）；
  - `crates/utiny-ir/src/ssa/inst.rs = 33/35` 变体；`Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` / `inst.rs` 相对 `317b0a9` **零 diff**；`use super::*;`（非测试）= `0`；`*_fn.rs = 0`；`rustup default = stable-x86_64-unknown-linux-gnu`。

### 7.2 8 项真实缺陷修复（严格 R2 TDD：红 `/tmp/utiny-w11a-tdd-red.log` → 绿 `/tmp/utiny-w11a-tdd-green.log`）

| # | 文件与修复 | TDD 测试 ID | 红态 | 绿态 |
|---|---|---|---|---|
| 1 | `c_v2/lower/global_init.rs`：抽取共享 `checked_int_const_bits`，修复非位域标量/结构体/fallback 字节路径浮点转整型（C11 §6.3.1.4p1 截断及 NaN/±Inf/越界发 `E-C-INIT`），消除 `as_u128().unwrap_or(0)` 静默归零 | `TEST-V2-W11-11A-BUG-01` (`tests/v2_w11_track11a.rs`) | exit `1`（`g_pos == 0`） | PASS |
| 2 | `c_v2/lower/global_init.rs`：`write_bitfield_const` 大端按 `w - 1 - i` 取位（LE 保持不变） | `TEST-V2-W11-11A-BUG-02` (`crates/utiny-frontend-c/src/adapters.rs`) | `[52, 0] != [88, 0]` | PASS |
| 3 | `utiny-ir/src/ssa/linker.rs`：`GlobalWinner` 增加 `is_tls`，`resolve_global_slot` 检测跨模块 TLS/非 TLS 冲突并发 `E-SSA-GLOBAL` | `TEST-V2-W11-11A-BUG-03` (`crates/utiny-ir/src/ssa/linker.rs`) | 返回 `Ok`（未拦截） | PASS |
| 4 | `utiny-ir/src/ssa/passes/simplify_cfg.rs`：`fold_const_terminators` 对 `ConstInt` 与 `Switch` case 标签按 `mask_u128(bits)` 掩码 | `TEST-V2-W11-11A-BUG-04` (`crates/utiny-ir/src/ssa/passes/mod.rs`) | `cond_mask` 返回 `10`（误走 `then_bb`） | PASS |
| 5 | `c_v2/lower/stmt/labels.rs`：`collect_label_tags_in_expr` 补齐 `Member`/`PtrMember`/`Index`/`Generic`/`ChooseExpr`/`Call`/`StmtExpr` 递归标签收集 | `TEST-V2-W11-11A-BUG-05` (`tests/v2_w11_track11a.rs`) | `E-C-INIT`（`&&L1..&&L7` 未注册） | PASS |
| 6 | `c_v2/sema/exprs.rs`：`__builtin_expect` 校验 2 参；`__builtin_expect_with_probability` 校验 3 参及 `[0.0, 1.0]` 有限常量；`__builtin_assume_aligned` 校验 2–3 参及正 2 的幂整型常量 | `TEST-V2-W11-11A-BUG-06` (`tests/v2_w11_track11a.rs`) | `exp-1` 误判 `ok=true` | PASS |
| 7 | `plugins/rustc_codegen_utiny/src/lower/place.rs`：`find_unsize_tails` 跳过两侧均为 sized ZST（如 `PhantomData<T>`）的字段 | `TEST-V2-W11-11A-BUG-07` (`plugins/rustc_codegen_utiny/tests/codegen_e2e.rs`) | `unsupported Unsize MyPtr<Impl> -> MyPtr<dyn Speak>` | PASS（`BYTE_IDENTICAL`） |
| 8 | `utiny-driver/src/{cache.rs,parallel.rs}` + `utiny-frontend-spi/src/spi.rs` + `utiny-frontend-c/src/adapters.rs` + `tests/v2_w10_track10d_coverage.rs`：`include_surface_paths_digest` 改为 fail-closed `Option<[u8; 32]>` 并规范化去重 `include_dirs`；`inlined_deps_key` 与 `discover_unit_inlined_deps_with_opt` 传入 `opt_level` 以在 `-O1/-O2/-O3` 启用单 TU 作用域头文件闭包；修复 `test_v2_w10_10d_cov_module_include_dirs_invalidation` 单 `Session` 真实遮蔽（`mod_b_inc` 先于 `shared_inc`） | `TEST-V2-W11-11A-BUG-08` (`tests/v2_w11_track11a.rs`、`crates/utiny-driver/tests/v2_parallel_db_hooks.rs`、`tests/v2_w10_track10d_coverage.rs`) | `-O2` `hits: 0, misses: 3` | PASS（`a.c` `session_hit` / 深度 9 fail-closed / 规范化去重 / 单 `Session` 遮蔽均绿） |

### 7.3 全量门禁日志

| 门禁 | 结果 | 日志路径 |
|---|---|---|
| 格式校验（`cargo fmt` + nightly `fmt` + `gofmt` + `bash -n`） | `EXIT=0` | `/tmp/utiny-w11a-fmt.log` |
| `clippy --locked --workspace --all-targets -- -D warnings` | `EXIT=0` | `/tmp/utiny-w11a-clippy.log` |
| 分片全量测试（4 分片 + `frontend_crate_layout` 复跑，`116` 根测试） | **`151` suites / `1,145` passed / `0` failed / `0` ignored / `0` filtered / `0` skips / `0` overlap / `0` missed**（`EXIT=0`） | `/tmp/utiny-w11a-tests.log`（及 `-part{1..4,3-fix}.log`） |
| Nightly 插件测试（`rustc_codegen_utiny`） | **`26/26 PASS`**（`0` warnings、`0` ignored、`0 SKIP`、`EXIT=0`） | `/tmp/utiny-w11a-plugin.log` |
| 仓外 C 语料（release `utiny`，`v2-native-corpus.sh`） | **`11/11 PASS`**（`EXIT=0`） | `/tmp/utiny-w11a-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2 --full`（隔离 `cp -al` 临时副本，`w=4`） | **`24/24 PASS`**、**`24/24 SHA_EQ`** vs `/tmp/utiny-w10e-linux.sha256`（`wall=10.94s`、`EXIT=0`） | `/tmp/utiny-w11a-linux.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`EXIT=0`） | `/tmp/utiny-w11a-selfcheck.log` |
| TDD 红/绿记录 | RED `EXIT=1`（8/8 实测红）→ GREEN `EXIT=0`（8/8 转绿） | `/tmp/utiny-w11a-tdd-red.log`、`/tmp/utiny-w11a-tdd-green.log` |

## 8. Track 11B 实测记录（2026-12-31，分支 `feat/v2-wave11`）

### 8.1 中端优化升级摘要（零新增 `crates/*/src` 文件，零 `inst.rs` 变更）

1. **`SroaPass`（`crates/utiny-ir/src/ssa/passes/sroa.rs`，`851 → 1,496` LOC；11B-fix 后 `1,559` LOC）**：
   - 定长 `Inst::Memcpy` 拆解为逐字段标量 `Load`+`Store`（覆盖 candidate→candidate、candidate→non-candidate、non-candidate→candidate；非 candidate 端使用 `align: 1`；非 volatile 自拷贝 `dst == src` 直接消除；严格拒绝 volatile、动态/不匹配长度、布局不一致、部分字节整型涉及非 candidate 端以及派生 GEP 传入 `Memcpy`；一方失格退化为单侧时通过不动点校验保留部分字节整型安全）。
   - 递归展平嵌套标量 `SsaType::Struct`（`MAX_SROA_DEPTH = 4`、`MAX_SROA_FIELDS = 32`），校验 `FieldOffset` 与字节布局无重叠且与 `abi_layouts` 一致；支持多级与链式 GEP（Pass B1 不动点传播）及 `ExtractValue` 嵌套整结构写入。
   - 支持小型定长标量数组 `SsaType::Array { elem, len }`（`elem` 为标量且 `1 <= len <= 8`；保留 `[N x i8]` 独立 `ByteArray` 分片路径），严格拒绝动态/越界下标与地址逃逸。
2. **`MemOptPass`（`crates/utiny-ir/src/ssa/passes/mem_opt.rs`，`973 → 1,257` LOC；11B-fix 后 `1,273` LOC）**：
   - 复用 `mem2reg::compute_dom_tree`（提升为 `pub(crate)`，`mem2reg.rs` 仅 `1` 行可见性调整），沿支配树迭代 DFS 仅跨**单唯一可达前驱且 `idom == pred`** 的边传播已知内存状态；入口块、多前驱汇合点、循环头及 `Term::CallBr` 屏障后保守清空可变内存状态。
   - 支持 `Memset(dst, 0, const_len)` 零值前向转发（全零字节精确对应的字节对齐整型、浮点及 `ptr` `ConstNull`；跳过 `i1` 等部分字节整型与非零字节填充），原地替换 `Load` 并在后续 DSE 自动消除无读者 `Memset`。
   - 将 `Memcpy`/`Memset` 的杀除改为定长字节区间精确杀除（动态/未知长度回退为整对象杀除），并补齐非 volatile `Memcpy`/`Memset` 的反向 DSE（出口死非逃逸 `alloca` 或被后续全覆盖写完全覆写；严守 `volatile`、部分字节整型覆写及存活读屏障）。
3. **`InlinePass` 与 `PassManager`（`crates/utiny-ir/src/ssa/passes/inline.rs`，`494 → 547` LOC；`mod.rs`，`514 → 545` LOC）**：
   - 允许内联仅在被调函数入口块包含静态 `Inst::Alloca { count: None, .. }` 的内部叶函数（上限 `MAX_HOISTED_ALLOCAS_PER_CALLSITE = 8`），将 `Alloca` 原样保留 `ty`/`align` 上提至调用方入口块（严格拒绝 `count: Some(_)` 动态 `Alloca` 与非入口 `Alloca`）。
   - 末轮实际发生内联时触发轻量后内联清理序列 `SimplifyCfg → Sroa → Mem2Reg → MemOpt → Dce`。
   - 区分优化档位：`-O1` 使用 `max_rounds = 2` 且跳过 `InlinePass`；`-O2`/`-O3` 使用 `max_rounds = 4` + `InlinePass` + 末轮后内联清理。

### 8.2 TDD 红/绿证据（严格 R2）

- 测试文件：`crates/utiny-ir/tests/ssa_passes.rs`（同步更新既有旧上限断言：`test_v2_w6_sroa_01` 中 `TooBig` `17→33` 与 `Nested` 改为 depth-5；`test_v2_w8_opt_01` 中 `alloca_callee` 改为动态 `Alloca { count: Some(2) }`）。
- 红态日志 `/tmp/utiny-w11b-tdd-red.log`（`EXIT=101`）：`TEST-V2-W11-11B-SROA-01`、`TEST-V2-W11-11B-MEMOPT-01`、`TEST-V2-W11-11B-INLINE-01` 3 项正向测试实测失败；2 项 soundness 负向测试通过。
- 绿态日志 `/tmp/utiny-w11b-tdd-green.log`（`EXIT=0`）：`ssa_passes` **`28/28 PASS`**（含新增 5 项 `TEST-V2-W11-11B-{SROA-01,SROA-02,MEMOPT-01,MEMOPT-02,INLINE-01}`，补充了 `diamond_entry_overwrite`、`callbr_barrier`、`rej_derived_gep_memcpy` 等边界验证）。

### 8.3 BEFORE / AFTER `-O2` IR 与 `alloca` 实测（release `utiny`，`9475069` vs 11B）

| 语料 | 指标 | BEFORE (`/tmp/utiny-w11b-before-ir.log`) | AFTER (`/tmp/utiny-w11b-after-ir.log`) | 变化 |
|---|---|---:|---:|---:|
| `sqlite3.c` | `bytes` / `insts` | `7,676,130` / `194,949` | `7,591,841` / `192,716` | `-84,289 B` (`-1.10%`) / `-2,233` |
| `sqlite3.c` | `allocas` / `loads` / `stores` | `966` / `26,243` / `9,518` | `961` / `24,446` / `9,525` | **`-5`** / **`-1,797` (`-6.85%`)** / `+7` |
| `sqlite3.c` | `memcpy` / `memset` / `calls` | `54` / `9` / `11,944` | `50` / `8` / `11,939` | `-4` / `-1` / `-5` |
| `zstd_compress.c` | `bytes` / `insts` | `612,352` / `14,217` | `607,447` / `14,093` | `-4,905 B` / `-124` |
| `zstd_compress.c` | `allocas` / `loads` / `stores` | `274` / `1,666` / `1,025` | `261` / `1,510` / `1,058` | **`-13` (`-4.74%`)** / **`-156` (`-9.36%`)** / `+33` |
| `zstd_compress.c` | `memcpy` / `memset` / `calls` | `98` / `37` / `723` | `91` / `40` / `712` | `-7` / `+3` / `-11` |
| `lua lvm.c` | `bytes` / `insts` | `4,511,782` / `10,829` | `4,508,653` / `10,748` | `-3,129 B` / `-81` |
| `lua lvm.c` | `allocas` / `loads` / `stores` | `32` / `1,043` / `290` | `32` / `994` / `290` | `0` / **`-49` (`-4.70%`)** / `0` |
| Rust `object+memchr+hashbrown+indexmap` | `iso_no_opt → iso_opt` `allocas` | `60,763 → 16,982` (`delta=43,781`) | `60,763 → 17,868` (`delta=42,895`) | `+886`（见注） |
| Rust `rayon+clap` | `iso_no_opt → iso_opt` `allocas` | `116,133 → 39,760` (`delta=76,373`) | `116,133 → 41,658` (`delta=74,475`) | `+1,898`（见注） |
| Rust `w7b` / `serde_json` / `blake3+crc32fast` | `iso_opt` `allocas` | `10,939` / `13,292` / `6,769` | `11,328` / `14,165` / `7,444` | `+389` / `+873` / `+675`（见注） |

> 注：Rust 插件中 `debug_allocas` 与 `iso_no_opt_allocas` 完全未变；`iso_opt_allocas` 上升系 `InlinePass` 新启用的入口静态 `Alloca` 上提将原本被 `call` 封装的局部栈槽复制进调用方入口块（若槽位逃逸或被非内联函数借用则保留在调用方入口，以换取消除函数调用开销），全部 26/26 测试与 stock `rustc` 保持 `BYTE_IDENTICAL`。`zstd_compress.c` 中 `stores` `+33` / `memset` `+3` 分别对应 `Memcpy` 逐字段拆解及内联 11 处调用引入的 `memset` 指令。

### 8.4 全量门禁日志与棘轮核验

| 门禁 | 结果 | 日志路径 |
|---|---|---|
| 格式校验（`cargo fmt` + nightly `fmt` + `gofmt` + `bash -n`） | `EXIT=0` | `/tmp/utiny-w11b-fmt.log` |
| `clippy --locked --workspace --all-targets -- -D warnings` | `EXIT=0` | `/tmp/utiny-w11b-clippy.log` |
| 分片全量测试（4 不相交分片，`116` 根测试） | **`151` suites / `1,150` passed / `0` failed / `0` ignored / `0` filtered / `0` skips / `0` dup / `0` overlap / `0` missed / `0` extra**（`EXIT=0`） | `/tmp/utiny-w11b-tests.log`（及 `-part{1..4}.log`） |
| Nightly 插件测试（`rustc_codegen_utiny`） | **`26/26 PASS`**（`0` warnings、`0` ignored、`0 SKIP`、`EXIT=0`） | `/tmp/utiny-w11b-plugin.log` |
| 仓外 C 语料（release `utiny`，`v2-native-corpus.sh`） | **`11/11 PASS`**（`EXIT=0`） | `/tmp/utiny-w11b-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2 --full`（隔离 `cp -al` 临时副本，`w=1` & `w=4`） | **`24/24 PASS`**、**`w=1 == w=4` `24/24` 相同**（`w=1 34.249s` / `w=4 8.611s`、`combined_sha256=bbb976623a425bf3...`）；总字节 `183,128 → 182,768 B`（**`-360 B`**）；vs `/tmp/utiny-w10e-linux.sha256`：`22/24` 相等、`2/24` 变更（`init/initramfs.o -360 B`、`mm/mprotect.o 0 B`）（`EXIT=0`） | `/tmp/utiny-w11b-linux.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`EXIT=0`） | `/tmp/utiny-w11b-selfcheck.log` |
| TDD 红/绿记录 | RED `EXIT=101`（3/3 正向实测红）→ GREEN `EXIT=0`（`28/28 PASS`） | `/tmp/utiny-w11b-tdd-red.log`、`/tmp/utiny-w11b-tdd-green.log` |

- **棘轮实测**：`crates/*/src = 142/150`；Top-5 单文件 `global_init.rs = 2,646`、`lower/mod.rs = 2,639`、`sema/decls.rs = 2,513`、`parallel.rs = 2,389`、`emit/inst.rs = 2,343`（全部 `<= 2,650`）；`plugins/*/src max = 1,672 <= 1,800`；`inst.rs = 33/35`；`Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` / `inst.rs` 相对 `317b0a9` 零 diff；非测试 `use super::*; = 0`；`*_fn.rs = 0`；`rustup default = stable-x86_64-unknown-linux-gnu`。

### 8.5 Track 11B-fix 审计 P1/P2 修复记录（2026-12-31，分支 `feat/v2-wave11`）

- **P1-1（`crates/utiny-ir/src/ssa/passes/sroa.rs`）**：在 `AggLayout` 中新增 `has_unpreserved_bytes: bool`，覆盖任意结构体/嵌套结构体的内部填充（`off > prev_end`）、尾部填充（`prev_end < sz`）、`SsaType::Float(FloatKind::F80)`（10B 实写 vs 12B/16B ABI 尺寸）、非满字节宽整型（`!matches!(b, 8 | 16 | 32 | 64 | 128)`，含 `i24`/`i40` 等）、`target.is_none()` 以及展平字段 `0..agg_size` 精确连续字节覆盖核验。在单侧 `cand <-> non-cand` `Memcpy` 与 `cand <-> cand` 退化单侧不动点失活循环均要求 `!l.has_unpreserved_bytes && !l.has_partial_byte_int`（并在重写阶段加 `debug_assert!` 守卫），同时保留双侧均存活的内部 `cand <-> cand` `Memcpy` 拆解。
- **P2（`crates/utiny-ir/src/ssa/passes/sroa.rs`）**：`zero_memsets` 校验 `layout.offset_to_field.is_some()`（与 `agg_supports_memcpy` 对齐），并确认在 P1-1 收口后存活 SROA 的带填充结构体上 `Memset(0)` 拆解为逐字段零写完全安全（填充字节不可观测）。
- **P1-2（`crates/utiny-ir/src/ssa/passes/mem_opt.rs`）**：将 `is_partial_byte_int` 重命名并扩展为 `has_unwritten_padding_bits(types, ty)`，对 `!matches!(bits, 8 | 16 | 32 | 64 | 128)`、`FloatKind::F80` 以及 `Struct`/`Array`/`Void`/`Func`/`None` 返回 `true`（`Store` 反向 DSE 中 `Struct`/`Array` 亦不放行 `vty == Some(kt)`），阻止 `Store x86_fp80` / `i24` / 聚合体覆写错误消除先前的 `Memset`/`Memcpy`/`Store`；前向 `Store F80 → Load F80` 与 `Memset(0) → Load F80`（`0.0`）保持启用。
- **文档 P2**：修正 §8.1 中 `sroa.rs`/`mem_opt.rs`/`inline.rs`/`mod.rs` 的精确 `wc -l` 计数。
- **TDD 红/绿证据（`crates/utiny-ir/tests/ssa_passes.rs`）**：
  - `TEST-V2-W11-11B-FIX-01`（内部/尾部填充结构体、`F80`、嵌套填充、`i24`、退化单侧 `cand <-> cand`、`zero_memsets` 布局失配拒绝；非填充 `cand <-> out` 与双侧存活填充 `cand <-> cand` 正向对照）
  - `TEST-V2-W11-11B-FIX-02`（`Memset`/`Memcpy`/`Store i128` 后接 `Store F80`、`Memset` 后接 `Store i24`/带填充结构体；`Memset`+`Store f64`、`Memset(0)`+`Load F80`、`Store F80`+`Load F80` 正向对照）
  - 红态 `/tmp/utiny-w11b-fix-tdd-red.log`（`EXIT=101`，2/2 实测失败）→ 绿态 `/tmp/utiny-w11b-fix-tdd-green.log`（`EXIT=0`，`ssa_passes` **`30/30 PASS`**）。

| 门禁（11B-fix） | 结果 | 日志路径 |
|---|---|---|
| 格式校验（`cargo fmt` + nightly `fmt` + `gofmt` + `bash -n`） | `EXIT=0` | `/tmp/utiny-w11b-fix-fmt.log` |
| `clippy --locked --workspace --all-targets -- -D warnings` | `EXIT=0` | `/tmp/utiny-w11b-fix-clippy.log` |
| 分片全量测试（4 不相交分片，`116` 根测试） | **`151` suites / `1,152` passed / `0` failed / `0` ignored / `0` filtered / `0` skips / `0` dup / `0` overlap / `0` missed / `0` extra**（`EXIT=0`） | `/tmp/utiny-w11b-fix-tests.log`（及 `-part{1..4}.log`） |
| Nightly 插件测试（`rustc_codegen_utiny`） | **`26/26 PASS`**（`0` warnings、`0` ignored、`0 SKIP`、`EXIT=0`） | `/tmp/utiny-w11b-fix-plugin.log` |
| 仓外 C 语料（release `utiny`，`v2-native-corpus.sh`） | **`11/11 PASS`**（`EXIT=0`） | `/tmp/utiny-w11b-fix-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2 --full`（隔离临时副本，`w=1` & `w=4`） | **`24/24 PASS`**、**`w=1 == w=4` `24/24` 相同**（`w=1 33.743s` / `w=4 13.113s`、`bytes=182,768`、`combined_sha256=bbb976623a425bf3...`；vs `w10e`：`22/24` 相等、`2/24` 变更）（`EXIT=0`） | `/tmp/utiny-w11b-fix-linux.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`EXIT=0`） | `/tmp/utiny-w11b-fix-selfcheck.log` |

- **棘轮实测（11B-fix）**：`crates/*/src = 142/150`；Top-5 `global_init.rs = 2,646`、`lower/mod.rs = 2,639`、`sema/decls.rs = 2,513`、`parallel.rs = 2,389`、`emit/inst.rs = 2,343`（`<= 2,650`）；`plugins/*/src max = 1,672 <= 1,800`；`inst.rs = 33/35`；保护文件相对 `317b0a9` 零 diff；非测试 `use super::*; = 0`；`*_fn.rs = 0`；`rustup default = stable-x86_64-unknown-linux-gnu`。

## 9. Track 11C 实测记录（2026-12-31，分支 `feat/v2-wave11`）

### 9.1 仓外语料扩张（`fetch-corpus.sh` `12 → 14`、`v2-native-corpus.sh` `11 → 13/13`）

- 新增锁定上游 SHA（零入库第三方源码、零修改既有 `/tmp/utiny-corpus/` 仓库；全部构建均在临时目录完成）：
  - `pcre2`（`https://github.com/PCRE2Project/pcre2.git`，`pcre2-10.50`）：`0553d50c83f3862d5100518110f83ff7f7fe3e49`（`dirty=0`）；
  - `quickjs`（`https://github.com/bellard/quickjs.git`，`master`）：`f0fd61a8dcbd85ab6cacd6fb48bef919c0bb6930`（`VERSION = 2026-06-04`，`dirty=0`）。
- `scripts/acceptance/v2-native-corpus.sh` 新增 `pcre2`（`src/pcre2_compile.c`，在 `${stage}/src/` 生成 `config.h`/`pcre2.h`/`pcre2_chartables.c`）与 `quickjs`（`quickjs.c`，读取 `VERSION` 注入 `CONFIG_VERSION`）目标，实测 **`passed=13 failed=0`**（`/tmp/utiny-w11c-corpus.log`）。

### 9.2 Nightly `rustc_codegen_utiny` 自举与重型 Rust 生态语料（`26 → 29/29 PASS`，`0` warnings，`0 SKIP`）

> 注：§3 主计划初拟 `25 → 28/28`；因 Track 11A 已新增 `TEST-V2-W11-11A-BUG-07`（第 `26` 项），Track 11C 新增 3 项后合计 **`29/29 PASS`**（`514.19s`，`/tmp/utiny-w11c-plugin.log`）。

| 测试 ID | 用例（全部 `TempDir` 离线 `[patch.crates-io]`，零 `Cargo.lock` diff） | `debug_allocas` | `release_allocas` | `iso_no_opt → iso_opt`（`delta`） | `stdout_bytes` | 差分结果 |
|---|---|---:|---:|---:|---:|---|
| `TEST-V2-W11-11C-SELFHOST-01` | `utiny-abi` + `utiny-base` + `utiny-ir` 自举（`verify_ssa` + `-O2` `PassManager` + `link_ssa_modules` + JSON + `blake3`/`sha2`） | `298,509` | `90,752` | `297,508 → 90,752`（`206,756`） | `1,484` | **`BYTE_IDENTICAL`** |
| `TEST-V2-W11-11C-RUST-SYN-01` | `syn-3.0.12` + `quote-1.0.47` + `proc-macro2-1.0.113` + `unicode-ident-1.0.27`（解析 + `VisitMut` + `quote!`） | `93,128` | `38,576` | `98,592 → 38,576`（`60,016`） | `244` | **`BYTE_IDENTICAL`** |
| `TEST-V2-W11-11C-RUST-CONC-01` | `parking_lot-0.12.5` + `crossbeam-{deque,queue,epoch,utils}` + `smallvec-1.16.7` + `sha2-0.10.9`（多线程 work-stealing + 哈希） | `39,707` | `9,893` | `30,442 → 9,893`（`20,549`） | `110` | **`BYTE_IDENTICAL`** |

### 9.3 重型 C 语料 4 路差分、ARM64 `Linux v6.6.70` 核心 TU 与五语言原生混编（`tests/v2_w11_track11c_corpus.rs`）

| 测试 ID | 规模与配置 | 实测输出 / 耗时 | 结果 |
|---|---|---|---|
| `TEST-V2-W11-11C-PCRE2-01` | `pcre2` 10.50 **30** 个核心 C TU（`-O2`，`SUPPORT_PCRE2_8=1`、`SUPPORT_UNICODE=1`），x86_64 `utiny` vs `clang-18`、ARM64 `utiny` vs `aarch64-linux-gnu-gcc`（`qemu-aarch64-static`） | `tus=30 bytes=263 wall=111.77s ref_x86=34.55s utiny_x86=111.77s ref_arm64=52.38s utiny_arm64=110.96s` | **4-way `BYTE_IDENTICAL`** |
| `TEST-V2-W11-11C-QUICKJS-01` | `quickjs` 2026-06-04 **5** 个核心 C TU（`quickjs.c`/`dtoa.c`/`libregexp.c`/`libunicode.c`/`cutils.c`，`-O2`），4 路差分（闭包、原型、`try/catch/finally`、`Map`/`Set`、`RegExp`、`BigInt`、`JSON`） | `tus=5 bytes=191 wall=145.86s ref_x86=63.90s utiny_x86=120.55s ref_arm64=88.66s utiny_arm64=145.86s` | **4-way `BYTE_IDENTICAL`** |
| `TEST-V2-W11-11C-ARM64-LINUX-01` | `TempDir` 内生成 `cpucaps.h`/`sysreg-defs.h`/`generic-y` 封装与最小 ARM64 `autoconf.h`，交叉编译 **18** 个真实 `arch/arm64/{lib,mm,kernel}/*.c` TU 为 `ELF64 EM_AARCH64`（`gnu11 -O2`）并核验全局符号 vs `clang-18 -target aarch64-linux-gnu` | `tus=18/18 total_bytes=48176 matched_global_syms=74 wall=162.98s` | **PASS**（`ELF64 EM_AARCH64`） |
| `TEST-V2-W11-11C-POLYGLOT5-01` | 单一 x86_64 原生二进制经 `utiny.abi.v1` 串联 **C11** + **C++20** + **Rust**（`+nightly-2026-12-28 rustc -Zcodegen-backend=<plugin.so> -Cpanic=abort --crate-type=staticlib`）+ **Go**（`c-archive`）+ **Python**（UTiny Python AOT） | `W11C_POLY5 v1=93 v2=333 v3=350 v4=1063` | **`BYTE_IDENTICAL`** |

### 9.4 实测暴露并修复的 5 项真实编译器/插件缺陷

| # | 文件与根因修复 | 回归测试 ID | TDD 红态 | 绿态 |
|---|---|---|---|---|
| 1 | `crates/utiny-frontend-c/src/c_v2/lower/const_eval.rs:591`：`BinaryOp::Div` 浮点常量求值误拒绝 `rf == 0.0`（导致 `quickjs.c:59550` 的 `1.0 / 0.0` 报错），改为 IEEE 754 `Some(ConstVal::Float(lf / rf))`（与 `sema/const_eval.rs:928` 一致；非有限浮点转整型仍报 `E-C-INIT`） | `TEST-V2-W11-11C-FLOAT-DIV-ZERO-01` | 7 条 `E-C-INIT`、`EXIT=101`（`/tmp/utiny-w11c-tdd-red.log`） | PASS、`EXIT=0`（`/tmp/utiny-w11c-tdd-green.log`） |
| 2 | `plugins/rustc_codegen_utiny/src/intrinsics/simd.rs`（`+155` LOC，`1,169` LOC）：补齐 `sha2-0.10.9` 所需的 `llvm.x86.sha256msg1`、`llvm.x86.sha256msg2`、`llvm.x86.sha256rnds2` 纯 SSA 可移植降级（零新增 `Inst` 变体） | `TEST-V2-W11-11C-RUST-CONC-01`、`TEST-V2-W11-11C-SELFHOST-01` | `unsupported LLVM intrinsic llvm.x86.sha256msg1` | PASS（**`BYTE_IDENTICAL`**，`/tmp/utiny-w11c-plugin.log`） |
| 3 | `crates/utiny-frontend-c/src/c_v2/sema/decls.rs:974-998`：`pick_default_enum_type` 在 `min_v >= 0` 时未选择无符号底层类型（导致 x86_64 QuickJS `JSClosureVar.closure_type : 3` 被符号扩展为 `-4` 并触发 `SIGABRT`），对齐 `pick_packed_enum_type` 及 `clang-18`/`gcc`/`aarch64-linux-gnu-gcc` | `TEST-V2-W11-11C-ENUM-BF-01` | `u32=1 s32=1 u64=1 s64=1 v1=-4,1 v2=-1,-1 sw=99`、`EXIT=101`（`/tmp/utiny-w11c-enum-tdd-red.log`） | PASS、`EXIT=0`（`/tmp/utiny-w11c-enum-tdd-green.log`） |
| 4 | `crates/utiny-frontend-c/src/c_v2/lower/stmt/local_init.rs`：修复 4 处聚合体大括号省略未排除同类型整体记录表达式（`(JSValue){ (JSValueUnion){ .ptr = p }, -1 }` 等），以及 `lower_local_init_from_slice` / `lower_local_init_inner` 对 `RecordKind::Union` 未在首成员后 `break` / 将 `cursor` 推至末尾（修复 ARM64 QuickJS `SIGSEGV`） | `TEST-V2-W11-11C-UNION-COMPLIT-01` | `b1=0,0 b2=c000000000000000,0 ...`、`EXIT=101`（`/tmp/utiny-w11c-union-tdd-red.log`） | PASS、`EXIT=0`（`/tmp/utiny-w11c-union-tdd-green.log`） |
| 5 | `crates/utiny-frontend-c/src/c_v2/lower/stmt/{labels,mod}.rs` + `lower/mod.rs`（`+3` 行，`2,642 <= 2,650`）：为每函数 `Stmt::GotoExpr` 建立单一共享分派块 `goto.dispatch`（`ensure_goto_expr_hub` / `finalize_goto_expr_hub`），消除 QuickJS `JS_CallInternal` 中 `217 × 251 = 54,467` 条重复 `switch` CFG 边与 `120,458` 条 PHI 入边（使 LLVM `opt-18 -O2` 由超时 `>7m` 收敛为 QuickJS 4 路总墙钟 `145.86s`） | `TEST-V2-W11-11C-COMPUTED-GOTO-01` | `expected <= 1 shared dispatch switch in vm_step, got 7`、`EXIT=101`（`/tmp/utiny-w11c-goto-tdd-red.log`） | PASS、`EXIT=0`（`/tmp/utiny-w11c-goto-tdd-green.log`） |

> 附记（留待后续轨道评估）：QuickJS ARM64 剖析中另观测到 `%__utiny_abi_* = type <{ [16 x i8] }>` 令 LLVM `SROAPass` 将 `[2 x i64]` 参数按 16 个 `i8` 字节切片（`JS_CallConstructorInternal` `246 → 2,566` 指令；`JS_CallInternal` 经共享 `goto.dispatch` 修复后已正常收敛），可在 Track 11E 性能优化中评估；未加花括号的含复合字面量 union 元素结构体数组初始化（`Box arr[2] = { (UVal){...}, 1, ... }`）在 `sema/decls.rs` 仍发 `E-C-TYPE`。

### 9.5 全量门禁日志与棘轮核验

| 门禁 | 结果 | 日志路径 |
|---|---|---|
| 格式校验（`cargo fmt` + nightly `fmt` + `gofmt` + `bash -n`） | `EXIT=0` | `/tmp/utiny-w11c-fmt.log` |
| `clippy --locked --workspace --all-targets -- -D warnings` | `EXIT=0` | `/tmp/utiny-w11c-clippy.log` |
| 分片全量测试（5 不相交分片，`117` 根测试：`40+40+36+1`、`dup=0`、`diff=0`） | **`152` suites / `1,160` passed / `0` failed / `0` ignored / `0` filtered / `0` skips**（`EXIT=0`） | `/tmp/utiny-w11c-tests.log`（及 `-part{1..5}.log`） |
| Nightly 插件测试（`rustc_codegen_utiny`） | **`29/29 PASS`**（`0` warnings、`0` ignored、`0 SKIP`、`514.19s`、`EXIT=0`） | `/tmp/utiny-w11c-plugin.log` |
| 仓外 C 语料（release `utiny`，`v2-native-corpus.sh`） | **`13/13 PASS`**（`EXIT=0`） | `/tmp/utiny-w11c-corpus.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`EXIT=0`） | `/tmp/utiny-w11c-selfcheck.log` |

- **棘轮实测（11C）**：`crates/*/src = 142/150` `.rs` 文件（`105,773` `.rs` + `1,649` `analyzer.go` = **`107,422`** 总 LOC）；Top-5 `global_init.rs = 2,646`、`lower/mod.rs = 2,642`、`sema/decls.rs = 2,515`、`parallel.rs = 2,389`、`emit/inst.rs = 2,343`（全部 **`<= 2,650`**）；`plugins/*/src = 10` `.rs` 文件（`9,350` LOC；最大 `intrinsics/mod.rs = 1,672 <= 1,800`、`intrinsics/simd.rs = 1,169`）；`inst.rs = 33/35`；`Cargo.toml` / `Cargo.lock`（`88` `[[package]]`）/ `plugins/rustc_codegen_utiny/Cargo.toml` / `inst.rs` 相对 `317b0a9` **零 diff**；非测试 `use super::*; = 0`；`*_fn.rs = 0`；`rustup default = stable-x86_64-unknown-linux-gnu`。

## 10. Track 11D 实测记录（2026-12-31，分支 `feat/v2-wave11`）

### 10.1 干净分片 `cargo llvm-cov` 基线 → 终态（`>= 92.00%` LH/LF）

- 基线（`5d59070`，`7` 不相交分片，`117` 根测试，`17` pkgs，`/tmp/utiny-w11d-cov-baseline.log`、`/tmp/utiny-w11d-baseline-lcov.info`）：**`LH=71,417 / LF=78,410 (91.0815%)`** | **`DA=71,006 / 77,311 (91.8446%)`** | `dup_sf=0 dup_da=0 sf_count=132`（`EXIT=0`）。
- 终态（`7` 不相交分片，`118` 根测试，`17` pkgs，`--fail-under-lines 92`，`/tmp/utiny-w11d-cov.log`、`/tmp/utiny-w11d-lcov.info`）：**`LH=72,280 / LF=78,541 (92.0284%)`** | **`DA=71,860 / 77,439 (92.7956%)`** | **`ΔLH = +863` / `ΔDA = +854`** | `dup_sf=0 dup_da=0 sf_count=132`（`EXIT=0`）。
- 覆盖率导出后立即清理 `target/llvm-cov-target` 与全部 `*.profraw`（零残留；仓内无 `lcov.info`）；注：`utiny-compiler` 根 `lib.rs` 为纯重导出，因此 `SF:` 记录覆盖 `16` 个产生代码行的 crate（`17/17` 包均传入 `report`）。终态 `llvm-cov` 后仅对 `crates/utiny-frontend-c/tests/c_lower_v3.rs` 的 3 处 `.blocks.len() >= 1` 改为 `!.blocks.is_empty()`（满足 `clippy::len_zero`）并执行 `cargo fmt --all`，无任何 `src/` 行为改动。

| Crate | Baseline `LH/LF` | Final `LH/LF` | `ΔLH` | Baseline `DA` → Final `DA`（`ΔDA`） |
|---|---:|---:|---:|---:|
| `utiny-abi` | `490/508 (96.46%)` | `500/508 (98.43%)` | `+10` | `494/508 → 504/508 (+10)` |
| `utiny-backend-llvm` | `6,494/7,192 (90.29%)` | `6,554/7,192 (91.13%)` | `+60` | `6,439/7,068 → 6,496/7,068 (+57)` |
| `utiny-base` | `1,298/1,435 (90.45%)` | `1,346/1,466 (91.81%)` | `+48` | `1,282/1,416 → 1,332/1,447 (+50)` |
| `utiny-bridge-cpp` | `4,060/4,530 (89.62%)` | `4,072/4,530 (89.89%)` | `+12` | `4,105/4,483 → 4,119/4,483 (+14)` |
| `utiny-bridge-go` | `2,916/3,268 (89.23%)` | `2,970/3,293 (90.19%)` | `+54` | `2,918/3,226 → 2,971/3,251 (+53)` |
| `utiny-bridge-kit` | `818/866 (94.46%)` | `819/866 (94.57%)` | `+1` | `801/843 → 802/843 (+1)` |
| `utiny-bridge-python` | `6,220/6,824 (91.15%)` | `6,221/6,824 (91.16%)` | `+1` | `6,140/6,691 → 6,141/6,691 (+1)` |
| `utiny-bridge-rust` | `3,025/3,346 (90.41%)` | `3,037/3,346 (90.77%)` | `+12` | `3,023/3,287 → 3,024/3,287 (+1)` |
| `utiny-cli` | `903/969 (93.19%)` | `904/969 (93.29%)` | `+1` | `879/942 → 880/942 (+1)` |
| `utiny-db` | `399/422 (94.55%)` | `399/422 (94.55%)` | `+0` | `394/416 → 394/416 (+0)` |
| `utiny-driver` | `7,370/8,150 (90.43%)` | `7,425/8,153 (91.07%)` | `+55` | `7,264/7,944 → 7,323/7,947 (+59)` |
| `utiny-frontend-c` | `29,235/32,116 (91.03%)` | `29,783/32,132 (92.69%)` | `+548` | `28,993/31,825 → 29,539/31,840 (+546)` |
| `utiny-frontend-kit` | `329/348 (94.54%)` | `329/348 (94.54%)` | `+0` | `329/345 → 329/345 (+0)` |
| `utiny-frontend-spi` | `260/294 (88.44%)` | `261/294 (88.78%)` | `+1` | `259/293 → 260/293 (+1)` |
| `utiny-frontends` | `74/81 (91.36%)` | `74/81 (91.36%)` | `+0` | `73/80 → 73/80 (+0)` |
| `utiny-ir` | `7,526/8,061 (93.36%)` | `7,586/8,117 (93.46%)` | `+60` | `7,613/7,944 → 7,673/7,998 (+60)` |
| **TOTAL** | **`71,417/78,410 (91.0815%)`** | **`72,280/78,541 (92.0284%)`** | **`+863`** | **`71,006/77,311 (91.8446%) → 71,860/77,439 (92.7956%) (+854)`** |

### 10.2 合入的 6 项审计 P2 精修

1. **11A P2-1**（`crates/utiny-driver/src/parallel.rs:1413`）：`if mode == CacheMode::Default` → `if eff_mode == CacheMode::Default`，避免 fail-closed 时向即将丢弃的局部 `mem_units` 无效克隆/加锁/插入。
2. **11A P2-4**（`crates/utiny-driver/src/cache.rs:600-602`）：在递归调用 `walk_include_surface_dir` 后新增 `if *truncated { return; }`，一旦截断立即终止兄弟目录遍历。
3. **11A P2-3**（`crates/utiny-frontend-c/src/c_v2/lower/stmt/labels.rs:479-501`）：在 `collect_label_tags_in_expr` 中补齐 `PostInc`、`PostDec`、`VaArg`、`Assign` 遍历，与 `expr_has_target_label_depth` 对齐。
4. **11A P2-6**（`crates/utiny-frontend-c/src/c_v2/sema/exprs.rs:1679-1722`）：`__builtin_assume_aligned` 支持 `unsigned __int128` 2 的幂（区分 `ConstVal::Int`/`ConstVal::UInt`/`ConstVal::Float`），并校验可选第 3 参数 `offset` 为整型。
5. **11C P2-2**（`crates/utiny-frontend-c/src/c_v2/lower/stmt/local_init.rs:257-259`）：`RecordKind::Union` 在指定初始化器后将 `cursor = rec.fields.len()`，使 `{ .a = 1, 2 }` 对齐 `clang-18`/`gcc` 语义忽略多余位置元素而非覆写 `u.b`。
6. **11C P2-1**（`tests/v2_w11_track11d_coverage.rs`）：补齐 `1.0 / -0.0`、`-1.0 / -0.0`、`f80` 除零（`1.0L / 0.0L`、`-1.0L / 0.0L`、`1.0L / -0.0L`、`0.0L / 0.0L`）与 `clang-18` 差分，以及 `int g = 1 / 0;` 拒绝断言（`E-C-INIT` / `E-CHECK-DIV-ZERO`）。

### 10.3 新增真实行为覆盖测试（`+25` 项，`1,160 → 1,185`）

- 新增根目录集成测试 `tests/v2_w11_track11d_coverage.rs`（`10` 项，根测试文件 `117 → 118`）：
  - `TEST-V2-W11-11D-P2-POLISH-01` (`test_v2_w11_11d_p2_polishes_c_semantics`)
  - `TEST-V2-W11-11D-COV-C-GLOBAL-01` (`test_v2_w11_11d_cov_c_global_init_slots_and_errors`)
  - `TEST-V2-W11-11D-COV-C-ABI-01` (`test_v2_w11_11d_cov_c_abi_complex_i128_bitint`)
  - `TEST-V2-W11-11D-COV-C-EXPR-LABELS-01` (`test_v2_w11_11d_cov_c_vla_bitcast_and_label_walkers`)
  - `TEST-V2-W11-11D-COV-C-SEMA-01` (`test_v2_w11_11d_cov_c_sema_decls_and_enums`)
  - `TEST-V2-W11-11D-COV-DRIVER-01` (`test_v2_w11_11d_cov_driver_artifact_and_discovery`)
  - `TEST-V2-W11-11D-COV-BRIDGES-01` (`test_v2_w11_11d_cov_bridges_error_and_emit_paths`)
  - `TEST-V2-W11-11D-COV-C-PREPROC-ASM-01` (`test_v2_w11_11d_cov_c_preproc_inline_asm_and_literals`)
  - `TEST-V2-W11-11D-COV-C-FORCED-INC-01` (`test_v2_w11_11d_cov_forced_includes_and_py_errors`)
  - `TEST-V2-W11-11D-COV-BRIDGE-ABI-01` (`test_v2_w11_11d_cov_bridge_abi_and_compile_commands`)
- 新增各 crate 白盒/集成测试（`15` 项）：
  - `crates/utiny-frontend-c/tests/c_lower_v3.rs`：`TEST-V2-W11-11D-COV-C-LOW-ABI-01`、`TEST-V2-W11-11D-COV-C-LOW-LABELS-ASM-01`、`TEST-V2-W11-11D-COV-C-LOW-GLOBAL-01`、`TEST-V2-W11-11D-COV-C-LOW-SEMA-01`、`TEST-V2-W11-11D-COV-C-LOW-ABI-FLAT-F80-01`、`TEST-V2-W11-11D-COV-C-CONST-BUILTIN-01`、`TEST-V2-W11-11D-COV-C-FINAL-01`、`TEST-V2-W11-11D-COV-C-FINAL-02`
  - `crates/utiny-driver/tests/v2_parallel_db_hooks.rs`：`TEST-V2-W11-11D-P2-CACHE-01 / TEST-V2-W11-11D-COV-DRIVER-HOOKS-01`、`TEST-V2-W11-11D-COV-DRIVER-ANALYZE-01`
  - `crates/utiny-backend-llvm/tests/backend_llvm_v3.rs`：`TEST-V2-W11-11D-COV-TOOLCHAIN-01`、`TEST-V2-W11-11D-COV-BACKEND-01`
  - `crates/utiny-base/src/diagnostic.rs`：`TEST-V2-W11-11D-COV-BASE-DIAG-01`
  - `crates/utiny-bridge-go/src/abi.rs`：`TEST-V2-W11-11D-COV-GO-CACHE-01`
  - `crates/utiny-ir/src/ssa/linker.rs`：`TEST-V2-W11-11D-COV-IR-LINK-01`

### 10.4 全量门禁日志与棘轮核验

| 门禁 | 结果 | 日志路径 |
|---|---|---|
| 干净分片 `llvm-cov` 基线（`7` 分片，`117` 根测试，`17` pkgs） | `LH=71,417/78,410 (91.0815%)`、`DA=71,006/77,311 (91.8446%)`、`dup_sf=0`、`dup_da=0`（`EXIT=0`） | `/tmp/utiny-w11d-cov-baseline.log`、`/tmp/utiny-w11d-baseline-lcov.info` |
| 干净分片 `llvm-cov` 终态（`7` 分片，`118` 根测试，`17` pkgs，`--fail-under-lines 92`） | **`LH=72,280/78,541 (92.0284%)`**、**`DA=71,860/77,439 (92.7956%)`**、`dup_sf=0`、`dup_da=0`（`EXIT=0`） | `/tmp/utiny-w11d-cov.log`、`/tmp/utiny-w11d-lcov.info` |
| 格式校验（`cargo fmt` + nightly `rustfmt` + `gofmt` + `bash -n`） | `EXIT=0` | `/tmp/utiny-w11d-fmt.log` |
| `clippy --locked --workspace --all-targets -- -D warnings` | `EXIT=0` | `/tmp/utiny-w11d-clippy.log` |
| 分片全量测试（`5` 不相交分片，`118` 根测试：`58+57+2+1`、`dup=0`、`missed=0`、`extra=0`） | **`153` suites / `1,185` passed / `0` failed / `0` ignored / `0` filtered / `0` skips**（`EXIT=0`） | `/tmp/utiny-w11d-tests.log`（及 `-part{1..5}.log`） |
| Nightly 插件测试（`rustc_codegen_utiny`） | **`29/29 PASS`**（`0` warnings、`0` ignored、`0 SKIP`、`532.41s`、`EXIT=0`） | `/tmp/utiny-w11d-plugin.log` |
| `bash scripts/self-check.sh` | **`4/4 PASS`**（`EXIT=0`） | `/tmp/utiny-w11d-selfcheck.log` |

- **棘轮实测（11D）**：`crates/*/src = 142/150` `.rs` 文件（`105,966` `.rs` + `1,649` `analyzer.go` = **`107,615`** 总 LOC）；Top-5 `global_init.rs = 2,646`、`lower/mod.rs = 2,642`、`sema/decls.rs = 2,515`、`parallel.rs = 2,389`、`emit/inst.rs = 2,343`（全部 **`<= 2,650`**）；`plugins/*/src = 10` `.rs` 文件（`9,350` LOC；最大 `intrinsics/mod.rs = 1,672 <= 1,800`）；`inst.rs = 33/35`；`Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` / `inst.rs` 相对 `317b0a9` **零 diff**；非测试 `use super::*; = 0`；`*_fn.rs = 0`；`target/llvm-cov-target`、`*.profraw`、仓内 `lcov.info` 均已清理；`rustup default = stable-x86_64-unknown-linux-gnu`。

## 11. Track 11E 实测记录与 Wave 11 收口总结（2026-12-31）

### 11.1 剖析门控零行为变更优化与代码变动（相对 `936855d`）

- **`git diff --stat 936855d`**（`+0` 新增 `src/` 文件，`12 files changed, 1278 insertions(+), 489 deletions(-)`；另新增根集成测试 `tests/v2_w11_track11e_perf.rs`，`463` 行）：
  - `crates/utiny-backend-llvm/src/emit/inst.rs`（`2,343 → 2,600` LOC，`+462 / -205`）：将 `blocks_out.insert_str(pos, &allocas)` 改为分段直写消除 `O(func_IR_bytes)` `memmove`；引入 `ValRepr::Static`、将 `cur_const_exprs`（保留 `BTreeMap<ValueId, String>`）、`const_ints`（改用稠密 `Vec<Option<(u32, u128)>>`）与 8 轮 GEP/cast 折叠限定在 `has_inline_asm` 路径下；消除 `BitCast`/`Memcpy`/`Memset`/`emit_call_arg`/`emit_call_site`/`coerce_int_width` 热路径临时 `String` 与 `Vec<String>::join` 分配。
  - `crates/utiny-ir/src/ssa/passes/`：在 `mod.rs` 引入稠密 `ValueMap<T>`、`ValueSet`、`ensure_cfg_cache_len`、`resolve_replacement_dense`（Floyd 判环零堆分配）、`rewrite_uses_dense`、`rewrite_single_use_in_function`；将 `compact_function` 映射改为稠密 `Vec`；为 `SsaPass` 增加 `preserves_cfg()` 与 `run_on_module_with_cfg`，在 `PassManager::run` 主循环与 `post_inline_cleanup` 中按函数缓存/复用 `SsaCfg`（非保 CFG pass 自动失效）；`dce.rs`、`const_prop.rs`、`inst_combine.rs`、`cse.rs`、`mem_opt.rs`、`mem2reg.rs`、`sroa.rs` 标记 `preserves_cfg() = true` 并切换至稠密表与缓存 `SsaCfg`；`simplify_cfg.rs` 与 `licm.rs` 仅在真实改写 CFG / 创建 preheader 时失效对应函数缓存；`inline.rs` 每模块一次预计算 `callee_plans`（仅在 `compact_function` 改写调用方后刷新调用方条目），无合法调用方直接跳过 `SsaCfg` 构建，单块内联复用调用方缓存。
  - 注：无任何 `Inst` 变体改动（`inst.rs = 33/35`），无任何 `Cargo.toml`/`Cargo.lock`/`plugins/rustc_codegen_utiny/Cargo.toml` 改动，零探针残留。

### 11.2 空闲 Release 基准与 SHA256 逐字节等价证明

- **BEFORE**（`936855d`，`/tmp/utiny-w11e-bench-before.log`，`EXIT=0`，`loadavg_before=2.10` / `loadavg_after=1.51`，SHA256 保存于 `/tmp/utiny-w11e-before-linux.sha256` 与 `/tmp/utiny-w11e-before-single.sha256`）。
- **AFTER**（Track 11E 工作树 release 构建，`/tmp/utiny-w11e-bench.log`，`EXIT=0`，`loadavg_before=0.85` / `loadavg_after=1.22`，SHA256 保存于 `/tmp/utiny-w11e-linux.sha256` 与 `/tmp/utiny-w11e-single.sha256`；注：日志中 `git_head` 打印 `936855d` 系提交前构建，其后仅在 `#[cfg(test)]` 增加 `TEST-V2-W11-11E-CFG-CACHE-01`、对 `mem2reg.rs`/`mem_opt.rs` 修复 `clippy` 提示，并对 `emit/inst.rs`/`const_prop.rs`/`inline.rs` 执行了 `rustfmt`/clippy 无行为变更整理）。另存高负载初跑 `/tmp/utiny-w11e-bench-after-run1.log`（`loadavg_before=2.45` / `loadavg_after=1.51`，`EXIT=0`：`w=1 35.855s`、`w=4 9.313s`、`sqlite3 38.980s`、`zstd 2.499s`、`lua 1.379s`，SHA256 亦完全 `IDENTICAL`）。

| 基准项（`-O2 --full`） | BEFORE (`936855d`) | AFTER (11E 空闲) | vs BEFORE | vs Wave 10E | vs Wave 5B | 产物字节 / SHA256 |
|---|---:|---:|---:|---:|---:|---|
| `Linux v6.6.70` 24-TU (`w=1`) | `31.717s` (`sum=31.633s`) | `32.716s` (`sum=32.616s`) | `+0.999s` (`+3.15%`, `0.969x`) | `+1.368s` (`+4.36%`, `0.958x` vs `31.348s`) | `-19.678s` (`-37.56%`, **`1.601x`** vs `52.394s`) | `182,752 B`（`79a0614ae53d49cb...`） |
| `Linux v6.6.70` 24-TU (`w=4`) | `8.701s` (`sum=32.991s`) | `9.326s` (`sum=35.356s`) | `+0.625s` (`+7.18%`, `0.933x`) | `+0.479s` (`+5.41%`, `0.949x` vs `8.847s`) | `-4.229s` (`-31.20%`, **`1.453x`** vs `13.555s`) | `182,752 B`（`w=1==w=4`, `24/24`） |
| `sqlite3.c` | `39.696s` | **`38.537s`** | **`-1.159s` (`-2.92%`, `1.030x`)** | **`-0.817s` (`-2.08%`, `1.021x` vs `39.354s`)** | — | `1,572,160 B`（`56190f9fdc25d592...`） |
| `zstd_compress.c` | `2.569s` | **`2.465s`** | **`-0.104s` (`-4.05%`, `1.042x`)** | **`-0.131s` (`-5.05%`, `1.053x` vs `2.596s`)** | — | `107,512 B`（`6ba93673ee01a15f...`） |
| `lua lvm.c` | `1.430s` | **`1.383s`** | **`-0.047s` (`-3.29%`, `1.034x`)** | **`-9.995s` (`-87.84%`, `8.227x` vs `11.378s`)** | — | `47,952 B`（`1271b1f8842debb6...`） |

- **SHA256 逐字节等价证明**：
  - `LINUX_SHA_EQ w=1==w=4: IDENTICAL (24/24, combined=79a0614ae53d49cb63068187a88c0790c8cfb753548b601a5f225c6dacf5c4de)`
  - `diff -u /tmp/utiny-w11e-before-linux.sha256 /tmp/utiny-w11e-linux.sha256`：**空（`24/24 IDENTICAL`）**
  - `diff -u /tmp/utiny-w11e-before-single.sha256 /tmp/utiny-w11e-single.sha256`：**空（`3/3 IDENTICAL`）**
- **诚实归因**：全部 3 个重型单 TU（`sqlite3.c`/`zstd_compress.c`/`lua lvm.c`）均稳定提速 `2.92%–4.05%`（`lua lvm.c` 相对 Wave 10E `11.378s` 提速 **`8.227x`** 主要归功于 Track 11C `goto.dispatch`）；`Linux v6.6.70` 24-TU（多为 `1.4 KB–31 KB` 且含大量 `static inline` 的小 TU）本轮小幅回升 `w=1 +0.999s`（`+3.15%`）/ `w=4 +0.625s`（`+7.18%`），可能来自稠密 `Vec`/模块级 `callee_plans` 预计算在大量极小函数上的固定初始化开销及调度抖动，保持原样如实报告（相对 Wave 5B 仍保持 `1.601x` / `1.453x`）。

### 11.3 新增确定性与回归测试

- **`TEST-V2-W11-11E-PERF-01`**（`tests/v2_w11_track11e_perf.rs`，`463` LOC，`test_v2_w11_11e_perf_01_determinism_and_o2_scoped_header_reuse`，`0 SKIP`，见 `/tmp/utiny-w11e-tests-part3.log`）：3-TU C 工程（`a.c -> a.h`、`b.c -> b.h`、`c.c -> c.h`，含嵌套宏转发/粘贴/字符串化、`W-UNUSED-PARAM` 与 `W-C11-IMPLICIT-NARROWING` 警告、块内/跨块转发与 DSE 候选），在 **`-O0`** 与 **`-O2`** 分别比对 5 模式（`--full --jobs 1` 两次、增量 `--jobs 1`、`--full --jobs 4`、增量 `--jobs 4`）的 `.o` 逐字节相等及排序后完整 JSON stderr 诊断相等（零丢警告、宏溯源完好），断言 `bytes_o0 != bytes_o2`；复用 `Session` 验证 `-O2` 单 TU 作用域头文件精度（冷 `hits=0/misses=3` → 热 `hits=3/misses=0` → 修改 `b.h` 后 **`hits=2/misses=1`**，仅 `b.c` 重编，`a.c`/`c.c` 命中，退出码 `rc1=2`/`rc2=2`/`rc3=0`）。
- **`TEST-V2-W11-11E-CFG-CACHE-01`**（`crates/utiny-ir/src/ssa/passes/mod.rs:774-776`，`test_v2_w11_11e_cfg_cache_and_standalone_passes`，见 `/tmp/utiny-w11e-tests-part1.log` 与 `/tmp/utiny-w11e-cov.log`）：覆盖全部 pass 的 `preserves_cfg()` 声明、独立 `run_on_module()` 包装入口、`ValueMap`/`ValueSet` 动态扩容/删除以及非保 CFG pass 对 `cfg_cache` 的失效路径。

### 11.4 `AC-W11-01..10` 达成状态

| 准则 | 状态 | 证据锚点 |
|---|---|---|
| `AC-W11-01` | ✅ PASS | Track 11A（`9475069`）：`crates/*/src = 142/150`、max `<= 2,650`、`use super::*; = 0`、`*_fn.rs = 0` |
| `AC-W11-02` | ✅ PASS | Track 11A（`9475069`）：8 项缺陷红转绿回归通过 |
| `AC-W11-03` | ✅ PASS | Track 11B（`6980791`/`ce8fca7`）：`SroaPass` 升级，`inst.rs = 33/35` |
| `AC-W11-04` | ✅ PASS | Track 11B（`6980791`/`ce8fca7`）：`MemOptPass` + `InlinePass` 升级与审计 P1 修复 |
| `AC-W11-05` | ✅ PASS | Track 11C（`5d59070`）及 11E 复跑：`29/29` nightly 插件（含 `utiny-abi+base+ir` 自举、`syn`、`parking_lot` 等）`BYTE_IDENTICAL` |
| `AC-W11-06` | ✅ PASS | Track 11C（`5d59070`）及 11E 复跑：`13/13` 仓外 C 语料（含 `pcre2`/`quickjs` 4 路）通过 |
| `AC-W11-07` | ✅ PASS | Track 11C（`5d59070`）：ARM64 `Linux v6.6.70` 核心 TU + 5 语言原生混编通过 |
| `AC-W11-08` | ✅ PASS | Track 11D（`936855d`）及 11E 复跑：`llvm-cov` **`92.0278%` LH/LF**（`72,898/79,213`） |
| `AC-W11-09` | ✅ PASS | Track 11E：单 TU 提速 `2.92%–4.05%`、Linux 24-TU 实测如实记录（`+3.15%`/`+7.18%`）、BEFORE==AFTER SHA256 全量相等、`TEST-V2-W11-11E-PERF-01` 通过 |
| `AC-W11-10` | ✅ PASS（已合入 `main`） | 全分支独立只读终审 `PASS WITH NOTES (0 P0 / 0 P1 / 4 P2)`，4 项文档/卫生 P2 已收口（已清理 `crates/utiny-cli/*.profraw` 16 个），经用户对话框签核并 fast-forward 合入、推送 `origin/main`（保留 `origin/feat/v2-wave11`） |

### 11.5 全量终门禁、覆盖率与棘轮核验

| 门禁 | 结果 | 日志路径 |
|---|---|---|
| 格式校验（`cargo fmt` + nightly `rustfmt` + `gofmt -l` + `bash -n`） | `EXIT=0` | `/tmp/utiny-w11e-fmt.log` |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `EXIT=0`（`20.47s`） | `/tmp/utiny-w11e-clippy.log` |
| 分片全量测试（`5` 不相交分片，`119` 根测试：`part1=462`、`part2=379`、`part3=333`、`part4=5`、`part5=8`） | **`154` suites / `119/119` root / `dup=0` / `missed=0` / `extra=0` / `1,187` passed / `0` failed / `0` ignored / `0` filtered / `0` skips**（`EXIT=0`） | `/tmp/utiny-w11e-tests.log`（及 `-part{1..5}.log`） |
| Nightly 插件测试（`rustc_codegen_utiny`，`2` 不相交分片） | **`29/29 PASS`**（`part1=28` `310.08s` + `part2=1` `275.06s`；`0` warnings、`0` ignored、`0 SKIP`；`EXIT=0`） | `/tmp/utiny-w11e-plugin-part{1,2}.log`（另 `/tmp/utiny-w11e-plugin.log` 印 `29 passed in 675.97s`，未写尾部 `EXIT=` 行） |
| 仓外 C 语料（`13` 目标全显式传入 `v2-native-corpus.sh`） | **`passed=13 failed=0`**（`EXIT=0`） | `/tmp/utiny-w11e-corpus.log` |
| 干净分片 `llvm-cov`（`7` 不相交分片，`119` 根测试，`17` pkgs，`--fail-under-lines 92`） | **`LH=72,898/79,213 (92.0278%)`**、**`DA=72,469/78,099 (92.7912%)`**、`dup_sf=0`、`dup_da=0`、`sf_count=132`（`EXIT=0`，已清理 `target/llvm-cov-target` 与 `*.profraw`） | `/tmp/utiny-w11e-cov.log`、`/tmp/utiny-w11e-lcov.info` |
| `bash scripts/self-check.sh`（于编辑 `INSTANCE.md` 后复跑） | **`4/4 PASS`**（`EXIT=0`） | `/tmp/utiny-w11e-selfcheck.log` |

- **11E 分 crate `llvm-cov` 摘要（`/tmp/utiny-w11e-lcov.info`，`16` 个含代码行 crate；`utiny-compiler` 为纯重导出）**：`utiny-abi 500/508 (98.43%)`、`utiny-backend-llvm 6,772/7,448 (90.92%)`、`utiny-base 1,346/1,466 (91.81%)`、`utiny-bridge-cpp 4,072/4,530 (89.89%)`、`utiny-bridge-go 2,978/3,301 (90.22%)`、`utiny-bridge-kit 819/866 (94.57%)`、`utiny-bridge-python 6,221/6,824 (91.16%)`、`utiny-bridge-rust 3,037/3,346 (90.77%)`、`utiny-cli 904/969 (93.29%)`、`utiny-db 399/422 (94.55%)`、`utiny-driver 7,425/8,153 (91.07%)`、`utiny-frontend-c 29,783/32,132 (92.69%)`、`utiny-frontend-kit 329/348 (94.54%)`、`utiny-frontend-spi 261/294 (88.78%)`、`utiny-frontends 74/81 (91.36%)`、`utiny-ir 7,978/8,525 (93.58%)`；**总计 `72,898/79,213 (92.0278%)` / DA `72,469/78,099 (92.7912%)`**。
- **终态棘轮实测（11E）**：`crates/*/src = 142/150` `.rs` 文件（`106,755` `.rs` + `1,649` `analyzer.go` = **`108,404`** 总 LOC）；Top-5 `global_init.rs = 2,646`、`lower/mod.rs = 2,642`、`emit/inst.rs = 2,600`、`sema/decls.rs = 2,515`、`parallel.rs = 2,389`（全部 **`<= 2,650`**）；`plugins/*/src = 10` `.rs` 文件（`9,350` LOC；最大 `intrinsics/mod.rs = 1,672 <= 1,800`）；`inst.rs = 33/35`；`Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` / `inst.rs` 相对 `317b0a9` **零 diff**；`crates/*/src` 与 `plugins/*/src` 中 `use super::*; = 0`、`*_fn.rs = 0`、探针（`UTINY_PROF`/`UTINY_TRACE`/`Instant::now()`）= `0`；`target/llvm-cov-target`、`*.profraw`、仓内 `lcov.info` 均不存在；`rustup default = stable-x86_64-unknown-linux-gnu`。
