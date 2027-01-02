# SPEC-V2-WAVE12 · UTinyCompiler Wave 12 主计划规格（12A → 12B → 12C → 12D → 12E）

- **状态**：已批准并 fast-forward 合入 `main`（2027-01-02；全分支独立只读终审 `0 P0 / 0 P1 / 3 P2`，文档 P2 已收口；经用户对话框签核合入）
- **基线提交**：`main @ 2f3d8ad95dfa42591a4b70bc57ccb2f39f1a6722`（短 SHA：`2f3d8ad`）
- **上游规格**：[SPEC-V2-WAVE11](./SPEC-V2-WAVE11.md)、[SPEC-V2-WAVE10](./SPEC-V2-WAVE10.md)、[SPEC-V2-WAVE9](./SPEC-V2-WAVE9.md)、[SPEC-V2-WAVE8](./SPEC-V2-WAVE8.md)、[SPEC-V2-WAVE7](./SPEC-V2-WAVE7.md)、[SPEC-V2-WAVE6](./SPEC-V2-WAVE6.md)、[SPEC-V2-WAVE5](./SPEC-V2-WAVE5.md)、[SPEC-V2-WAVE4](./SPEC-V2-WAVE4.md)、[SPEC-V2-REBUILD](./SPEC-V2-REBUILD.md)、[SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md)、[constitution.md](./constitution.md)（C11、R2 TDD、R5 零 `Cargo.lock` 变更）
- **执行原则**：宪法 **C11「每一行代码都是负担」**、严格 TDD（R2，红态先于实现）、零虚假标准库/零入库第三方源码、零未经批准依赖变更（R5，零 `Cargo.lock` diff）、严禁修改 `/tmp/utiny-corpus/` 下既有仓库。

## 1. 背景与定量基线（`main @ 2f3d8ad`，2027-01-01）

Wave 11（`11A → 11B → 11C → 11D → 11E` 及全分支终审文档/卫生 P2 收口）已 fast-forward 合入 `main @ 2f3d8ad`，现行实测基线如下：

- **文件与代码规模**：
  - `crates/*/src = 142/150` `.rs` 文件（`106,755` `.rs` + `1,649` `crates/utiny-bridge-go/src/analyzer.go` = **`108,404`** 总 LOC）。
  - `crates/*/src` Top-5 单文件：`crates/utiny-frontend-c/src/c_v2/lower/global_init.rs = 2,646`、`crates/utiny-frontend-c/src/c_v2/lower/mod.rs = 2,642`、`crates/utiny-backend-llvm/src/emit/inst.rs = 2,600`、`crates/utiny-frontend-c/src/c_v2/sema/decls.rs = 2,515`、`crates/utiny-driver/src/parallel.rs = 2,389`。
  - `plugins/*/src = 10` `.rs` 文件（**`9,350`** LOC；最大单文件 `plugins/rustc_codegen_utiny/src/intrinsics/mod.rs = 1,672 <= 1,800`）。
- **测试与语料基线**：`154` suites / **`1,187` passed** / `0` failed / `0` ignored；nightly 插件 **`29/29 PASS`**（`0 SKIP`、`0` warnings）；仓外 C 语料 **`13/13 PASS`**（含锁定版 `sqlite3 3.49.2`、`zstd v1.5.7`、`lua v5.4.7`、`pcre2 10.50`、`quickjs 2026-06-04`）。
- **干净覆盖率基线**（分片 `/tmp/utiny-w11e-lcov.info`）：**`92.0278%` LH/LF（`72,898 / 79,213`）** / **`92.7912%` DA（`72,469 / 78,099`）**。
- **空闲性能基线**（release `utiny`，`-O2 --full`）：`sqlite3.c` **`38.537s`**（`1,572,160 B`）、`zstd_compress.c` **`2.465s`**（`107,512 B`）、`lua lvm.c` **`1.383s`**（`47,952 B`，较 Wave 10E **`8.227x`**）、`Linux v6.6.70` 24-TU `-O2` **`w=1 32.716s`**（较 Wave 5B **`1.601x`**；较 `936855d` `+3.15%`）/ **`w=4 9.326s`**（较 Wave 5B **`1.453x`**；较 `936855d` `+7.18%`）。
- **IR、依赖与卫生**：`crates/utiny-ir/src/ssa/inst.rs = 33/35` 变体、`Cargo.lock = 71/71` 外部 crates（共 `88` 个 `[[package]]` 条目）、`use super::*; = 0`、`*_fn.rs = 0`、`rustup default = stable-x86_64-unknown-linux-gnu`。

## 2. R5 与宪法硬约束（2027-01-01）

| 约束项 | 范围与阈值 | 第三方 `Cargo.lock` 影响 | 状态 |
|---|---|---|---|
| 第三方依赖清单冻结 | `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml`：`0` diff（`71/71` 外部 crates，`88` `[[package]]`） | `0` | **硬约束（R5）** |
| `inst.rs` 变体上限 | `crates/utiny-ir/src/ssa/inst.rs`：`33/35`（`0` 新增 `Inst` 变体） | `0` | **硬约束** |
| 零入库第三方源码 | 所有外部语料严格隔离存于 `/tmp/utiny-corpus/`（锁定上游 SHA，严禁修改既有 `/tmp/utiny-corpus/` 仓库） | `0` | **硬约束** |
| 源文件数与单文件棘轮 | `crates/*/src` 目标 **`142/150`**（常规阈值 `<= 145`；宪法硬顶 `<= 150`）；max `crates/*/src <= 2,400` LOC（12A 由 `2,650` 收紧）；max `plugins/*/src <= 1,800` LOC | `0` | **硬约束** |
| 代码与仓库卫生 | `use super::*; = 0`、`*_fn.rs = 0`、零探针残留（`UTINY_PROF`/`UTINY_TRACE`/`Instant::now()`）、仓内零遗留 `*.profraw`/`lcov.info`/`target/llvm-cov-target`（输出至 `/tmp/utiny-w12*-lcov.info` 并立即删 `target/llvm-cov-target`）、`rustup default = stable-x86_64-unknown-linux-gnu` | `0` | **硬约束** |

## 3. 五轨路线图与任务分解（`12A → 12B → 12C → 12D → 12E`，2027-01-01 用户签核决策 A1/A2/A3/A4）

### Track 12A：零净增文件 Top-4 拆分（`142 → 142/150`，max `<= 2,400`）与 7 项真实缺陷修复

- **零净增文件 C11 重构（净 `+0` `.rs` 文件，`142 → 142/150`）**：
  - 内联 4 个小体量/单职责文件（`-4`）：
    - `crates/utiny-ir/src/ssa/arena.rs`（`88` LOC，`-1`）
    - `crates/utiny-abi/src/header.rs`（`104` LOC，`-1`）
    - `crates/utiny-frontend-kit/src/layout.rs`（`121` LOC，`-1`）
    - `crates/utiny-frontend-spi/src/graph.rs`（`146` LOC，`-1`）
  - 拆分当前 Top-4 超 `2,400` LOC 单文件（`+4`）：
    - `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs`（`2,646` LOC）→ 抽离 `global_addr.rs`
    - `crates/utiny-frontend-c/src/c_v2/lower/mod.rs`（`2,642` LOC）→ 抽离 `abi_layout.rs`
    - `crates/utiny-backend-llvm/src/emit/inst.rs`（`2,600` LOC）→ 抽离 `call_va.rs`
    - `crates/utiny-frontend-c/src/c_v2/sema/decls.rs`（`2,515` LOC）→ 抽离 `init_check.rs`
  - 净变化：`-4 + 4 = 0`，`crates/*/src` 保持 **`142/150`**；将 `crates/*/src` 单文件棘轮由 `<= 2,650` 收紧至 **`<= 2,400`** LOC（`parallel.rs = 2,389 <= 2,400`）；零 `use super::*;`，零 `*_fn.rs`，符号与契约 100% 守恒。
- **7 项真实问题修复（严格 R2 TDD，先红后绿）**：
  1. **ARM64 `%__utiny_abi_*` 字分块布局**：消除 `<{ [16 x i8] }>` 字节数组导致 LLVM `SROAPass` 按 16 个 `i8` 逐字节切片（Wave 11C QuickJS ARM64 剖析暴露）的问题，改为按字宽（word-chunked）聚合布局发射；
  2. **未加花括号结构体数组含复合字面量 union 元素初始化**：修复 `Box arr[2] = { (UVal){...}, 1, ... }` 在 `sema/decls.rs`（拆分后含 `init_check.rs`）误发 `E-C-TYPE`；
  3. **零 `#include` TU 的 `included_closure_known` 作用域缓存**：补齐零头文件包含 TU 的闭包已知标记，确保其纳入单 TU 作用域缓存且不发生误失效或保守回退；
  4. **`crates/utiny-ir/src/ssa/linker.rs` Pass 3 alias / weak TLS 跨模块冲突检查**：补齐别名（alias）与弱符号（weak）TLS / 非 TLS 交叉校验并按契约发射 `E-SSA-GLOBAL`；
  5. **`@llvm.used` 与 `@llvm.compiler.used` `linker_used_symbols` 旁表**：引入 `linker_used_symbols` 旁表严格区分链接期保留符号（`@llvm.used`）与编译器内部保留符号（`@llvm.compiler.used`），零新增 `Inst` 变体（`33/35`），为 Track 12C `utiny-db` + `salsa-0.28.2` + `inventory` 自举奠基；
  6. **`crates/utiny-frontend-c/src/c_v2/lower/global_init.rs:1163-1172` 冗余回退与 `unwrap_or(0)` 清理**（`5ad3984` 基线行号）：消除冗余分支与静默 `unwrap_or(0)` 回退，确保异常路径显式诊断或安全收敛；
  7. **`crates/utiny-frontend-c/tests/c_lower_v3.rs:5503-5511, 5560-5572` 宽松断言收紧**（`5ad3984` 原 `5503,5555`）：替换 `|| _m_lbl.is_some()` 与 `m_ok.is_some() || d_ok.has_errors()` 等过宽断言为精确行为与诊断校验。

### Track 12B：中端优化升级（`inst.rs = 33/35`，`142/150`，max `<= 2,400`）

- **内部函数级 GlobalDCE**（`crates/utiny-ir/src/ssa/passes/`）：基于根集合可达性分析（含外部导出、取地址、`@llvm.used`/`@llvm.compiler.used` 等根）删除不可达内部函数，执行确定性 `FuncId` 重映射；
- **Jump Threading**（`crates/utiny-ir/src/ssa/passes/simplify_cfg.rs`）：沿可静态求值的条件跳转前驱边穿线至目标后继块（严守 CFG/PHI 合法性与 `cfg_cache` 失效契约）；
- **边敏感分支值传播（Edge-Sensitive Branch Value Propagation）**（`crates/utiny-ir/src/ssa/passes/const_prop.rs`）：沿真/假唯一支配边将已知等式/常数条件事实传播至被支配子块；
- **增强型 `InstCombinePass`**：补齐掩码（mask）/移位（shift）/`zext`-`trunc` 折叠、`select` 化简及交换律规范化（commutative canonicalization）；
- **`InlinePass` 上提 `Alloca` 字节上限与可提升性/逃逸守卫**：为上提至调用方入口块的静态 `Alloca` 增加 **`128 B`** 字节上限以及可提升性/逃逸守卫（防止调用方/Rust 插件栈膨胀）。

### Track 12C：Stage-2 全量核心自举与工业级语料扩张（插件 `29 → 31/31`，C 语料 `13 → 15/15`，零入库第三方源码）

- **Stage-2 全量自举 7 个 UTiny C 编译器核心 crate**（`utiny-abi` / `utiny-base` / `utiny-ir` / `utiny-frontend-kit` / `utiny-frontend-spi` / `utiny-frontend-c` / `utiny-backend-llvm`，合计约 **`70.2k` LOC**）：经 `rustc_codegen_utiny` 产出 LLVM IR + ELF `.o` + 编译后的 C 可执行程序，对比 stock `rustc` 达到 **`BYTE_IDENTICAL`**；
- **自举 `utiny-db` + `salsa-0.28.2`**：依赖 Track 12A 的 `@llvm.used` 与 `inventory` 注册表支持，对比 stock `rustc` 达到 **`BYTE_IDENTICAL`**（合计插件测试 `29 → 31/31 PASS`、`0 SKIP`、`0` warnings）；
- **新增锁定版仓外 C 语料（`v2-native-corpus.sh` `13 → 15/15`，隔离存于 `/tmp/utiny-corpus/`，严禁修改既有仓库）**：
  - **`tinycc`**：4 路（`clang-18` / `utiny` x86_64 / `aarch64-linux-gnu-gcc` / `utiny` ARM64 `qemu-aarch64-static`）编译器自举编译器（compiler-compiles-compiler）**`BYTE_IDENTICAL`** 差分验证；
  - **`libpng`**：链接锁定版 **`zlib v1.3.1`** 完成 4 路 **`BYTE_IDENTICAL`** 差分验证；
- **ARM64 `Linux v6.6.70` 核心 TU 扩张**：在 `TempDir` 隔离副本下将交叉编译通过的真实 `arch/arm64/**/*.c` TU 由 **`18 → 40+`**（`ELF64 EM_AARCH64`）；
- **可选启用 LLVM-18 C↔Rust Cross-LTO**：在 `utiny-bridge-rust` 新增 opt-in 环境变量 **`UTINY_RUST_CODEGEN_BACKEND`**，支持经 `utiny build` 串联 LLVM-18 C↔Rust Cross-LTO 原生构建与验证。

### Track 12D：真实边界行为覆盖率冲刺 `92.0278%` → `>= 92.5%` LH/LF

- 围绕真实边界与错误路径补强行为测试（目标 **`>= 92.5%` LH/LF**；严禁空壳测试、严禁伪造 OS mock、严禁为凑覆盖率改动 `crates/*/src`）；
- 顺带收口 Track 12A–12C 独立只读审计中确认安全的 `P2` 项；
- 统一导出至 `/tmp/utiny-w12*-lcov.info`，运行结束后立即删除 `target/llvm-cov-target` 与全部 `*.profraw`。

### Track 12E：惰性热路径优化、基准核验、终门禁与 Wave 12 收口

- **惰性优化（零行为变更、零 `Cargo.lock` 改动、`BEFORE == AFTER` SHA256 精确相等）**：
  - `crates/utiny-ir/src/ssa/passes/inline.rs`：将 `callee_plans` 改为惰性（lazy）按需计算，消除大量小函数 TU 上的固定预计算开销；
  - `crates/utiny-ir/src/ssa/passes/`：将热点 `ValueMap` / `ValueSet` 缓冲区改为惰性分配与跨函数/跨轮次复用，消除 `Linux v6.6.70` 24-TU `+3.15%` 回升并进一步加速单 TU 语料。
- **确定性与复用回归（`TEST-V2-W12-12E-PERF-01`）**：
  - 5 模式（`--full --jobs 1` 两次、增量 `--jobs 1`、`--full --jobs 4`、增量 `--jobs 4`）`-O0` / `-O2` 逐字节产物与诊断（零丢警告）等价校验；
  - 复用 `Session` 验证 `-O2` 零 `#include` TU 与单 TU 作用域 `#include` 的 **`Reuse`** 命中。
- **空闲 Release 基准与终门禁**：
  - 复跑 `Linux v6.6.70` 24-TU `-O2`（`w=1`/`w=4`）、`sqlite3.c`、`zstd_compress.c`、`lua lvm.c`（`BEFORE == AFTER` 精确 SHA256）以及 `quickjs.c` x86_64/ARM64 `%__utiny_abi_*` 布局优化前后对比；
  - 跑通全量终门禁（`15/15` C 语料、`31/31` nightly 插件 `0 SKIP`/`0` warnings、`cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w12e-lcov.info --fail-under-lines 92.5`、`bash scripts/self-check.sh` `4/4 PASS`）；
  - 更新本规格实测章节与 [INSTANCE.md](../project/INSTANCE.md)（`<= 80` 行），通过全分支独立只读终审（`0 P0 / 0 P1`）并获得**用户合入签核**后方可合入 `main`。

## 4. EARS 验收准则总表（`AC-W12-01..10`）

| ID | 归属 | EARS 准则 | 对应测试 ID / 证据 |
|---|---|---|---|
| `AC-W12-01` | 12A | WHEN 执行零净增文件 Top-4 拆分（内联 `arena.rs`/`header.rs`/`layout.rs`/`graph.rs` `-4`，拆分 `global_init.rs`→`global_addr.rs`、`lower/mod.rs`→`abi_layout.rs`、`emit/inst.rs`→`call_va.rs`、`sema/decls.rs`→`init_check.rs` `+4`）, THEN `crates/*/src` SHALL 保持 **`142/150`**（`<= 145`）、max `crates/*/src <= 2,400` LOC、`use super::*; = 0`、`*_fn.rs = 0`，符号与契约 100% 守恒。 | `TEST-V2-W12-12A-SLOTS-*` + 布局/行数校验 |
| `AC-W12-02` | 12A | WHEN 触发 7 项 12A 问题场景（ARM64 `%__utiny_abi_*` 字分块、未加花括号含复合字面量 union 结构体数组初始化、零 include `included_closure_known` 缓存、Pass 3 alias/weak TLS 冲突、`@llvm.used` vs `@llvm.compiler.used` `linker_used_symbols` 旁表、`global_init.rs:1163-1172` 冗余回退/`unwrap_or(0)`、`c_lower_v3.rs:5503-5511, 5560-5572` 宽松断言）, THEN 7 项 SHALL 全部按 R2 TDD 红转绿闭环（TLS 冲突发 `E-SSA-GLOBAL`）。 | `TEST-V2-W12-12A-BUG-*` |
| `AC-W12-03` | 12B | WHEN 在 `SsaModule<Verified>` 上运行升级后的中端 Pass, THEN SHALL 实现内部函数级 GlobalDCE（含 `FuncId` 重映射与根可达性）、`simplify_cfg.rs` Jump Threading 与 `const_prop.rs` 边敏感分支值传播，`inst.rs = 33/35`、`crates/*/src = 142/150`。 | `TEST-V2-W12-12B-GDCE-*` / `TEST-V2-W12-12B-CFG-*` |
| `AC-W12-04` | 12B | WHEN 运行增强型 `InstCombinePass` 与 `InlinePass`, THEN `InstCombinePass` SHALL 支持掩码/移位/`zext`-`trunc`/`select`/交换律规范化；`InlinePass` SHALL 执行入口上提 `Alloca` `128 B` 字节上限与可提升性/逃逸守卫。 | `TEST-V2-W12-12B-IC-*` / `TEST-V2-W12-12B-INLINE-*` |
| `AC-W12-05` | 12C | WHEN 使用 `rustc_codegen_utiny` Stage-2 自举全部 7 个 UTiny C 编译器核心 crate（`70.2k` LOC）及 `utiny-db`+`salsa-0.28.2`（`@llvm.used` + `inventory`）, THEN LLVM IR + ELF `.o` + 编译后 C 可执行输出对比 stock `rustc` SHALL 达到 **`BYTE_IDENTICAL`**（`32/32 PASS`、`0 SKIP`、`0` warnings）。 | `TEST-V2-W12-12C-SELFHOST-*` / `TEST-V2-W12-12C-SALSA-*` |
| `AC-W12-06` | 12C | WHEN 通过 `v2-native-corpus.sh` 验证锁定版 `tinycc`（compiler-compiles-compiler）与 `libpng`（链接 `zlib v1.3.1`）, THEN **`15/15`** 仓外 C 语料及 4 路（x86_64/ARM64 `qemu-aarch64-static`）差分 SHALL 全部达到 **`BYTE_IDENTICAL`**（零入库第三方源码、零修改既有 `/tmp/utiny-corpus/` 仓库）。 | `TEST-V2-W12-12C-TINYCC-*` / `TEST-V2-W12-12C-LIBPNG-*` |
| `AC-W12-07` | 12C | WHEN 交叉编译 ARM64 `Linux v6.6.70` 核心 TU 并将 `UTINY_RUST_CODEGEN_BACKEND` 用于 `utiny build` LLVM-18 C↔Rust Cross-LTO, THEN ARM64 有效 `ELF64 EM_AARCH64` 核心 TU SHALL 达 **`40+`** 且 opt-in Cross-LTO 端到端实跑通过（`0 SKIP`）。 | `TEST-V2-W12-12C-ARM64-LINUX-*` / `TEST-V2-W12-12C-CROSSLTO-*` |
| `AC-W12-08` | 12D | WHEN 补强真实行为与错误路径边界测试并合入安全的 12A–12C 审计 P2 项, THEN 干净分片 `llvm-cov` LH/LF SHALL **`>= 92.5%`**（零空壳测试/零假 OS mock，输出至 `/tmp/utiny-w12*-lcov.info` 并删 `target/llvm-cov-target`）。 | `TEST-V2-W12-12D-COV-*` + `llvm-cov` 报告 |
| `AC-W12-09` | 12E | WHEN 实施惰性 `callee_plans`（`inline.rs`）与惰性/复用 `ValueMap`/`ValueSet`（`passes/`）并运行 `TEST-V2-W12-12E-PERF-01`, THEN 空闲 release 基准（含 `Linux` 24-TU、`sqlite3.c`、`zstd_compress.c`、`lua lvm.c`）`BEFORE == AFTER` SHA256 SHALL 精确相等且 `quickjs.c` x86_64/ARM64 `%__utiny_abi_*` 增量如实记录，5 模式 `-O0`/`-O2` 等价与复用 `Session` 下 `-O2` 零 include/作用域 include `Reuse` 命中 SHALL 全部通过。 | `TEST-V2-W12-12E-PERF-01` + 基准日志 |
| `AC-W12-10` | 12E / 全局 | WHEN Wave 12 收口申请合入 `main`, THEN `Cargo.toml`/`Cargo.lock`（`71/71`）/`plugins/rustc_codegen_utiny/Cargo.toml` 零 diff、`inst.rs = 33/35`、`crates/*/src = 142/150`（`<= 145`）、max `<= 2,400` / `<= 1,800`、`15/15` C 语料、`32/32` 插件、`llvm-cov --fail-under-lines 92.5`、`self-check.sh` `4/4 PASS`、`INSTANCE.md <= 80` 行、每轨与全分支独立只读终审 `0 P0 / 0 P1` 以及用户合入签核 SHALL 全部达成。 | 出口门禁与终审证据 |

## 5. 稳定测试 ID 登记（`TEST-V2-W12-*`）

| 测试 ID | 归属 | 覆盖目标 |
|---|---|---|
| `TEST-V2-W12-12A-SLOTS-*` | 12A | 零净增文件 Top-4 拆分（`142 → 142/150`）、`<= 2,400` 棘轮、零 `use super::*;` / `*_fn.rs` 与符号契约守恒 |
| `TEST-V2-W12-12A-BUG-*` | 12A | 7 项 TDD 修复回归（ARM64 `%__utiny_abi_*` 字分块、未加花括号复合字面量 union 数组初始化、零 include `included_closure_known` 缓存、Pass 3 alias/weak TLS `E-SSA-GLOBAL`、`@llvm.used`/`@llvm.compiler.used` `linker_used_symbols`、`global_init.rs:1163-1172` 清理、`c_lower_v3.rs:5503-5511, 5560-5572` 断言收紧） |
| `TEST-V2-W12-12B-GDCE-*` | 12B | 内部函数级 GlobalDCE（根集合可达性、`@llvm.used`/`@llvm.compiler.used` 保活与 `FuncId` 重映射） |
| `TEST-V2-W12-12B-CFG-*` | 12B | `simplify_cfg.rs` Jump Threading 与 `const_prop.rs` 边敏感分支值传播（含 `cfg_cache` 正确失效） |
| `TEST-V2-W12-12B-IC-*` | 12B | 增强型 `InstCombinePass`（mask/shift/`zext`-`trunc`/`select`/交换律规范化） |
| `TEST-V2-W12-12B-INLINE-*` | 12B | `InlinePass` 上提静态 `Alloca` `128 B` 字节上限与可提升性/逃逸守卫 |
| `TEST-V2-W12-12C-SELFHOST-*` | 12C | Stage-2 自举全部 7 个 UTiny C 编译器核心 crate（`70.2k` LOC；LLVM IR + ELF `.o` + C exec vs stock `rustc` `BYTE_IDENTICAL`） |
| `TEST-V2-W12-12C-SALSA-*` | 12C | 自举 `utiny-db` + `salsa-0.28.2`（`@llvm.used` + `inventory`，vs stock `rustc` `BYTE_IDENTICAL`） |
| `TEST-V2-W12-12C-TINYCC-*` | 12C | 锁定版 `tinycc` 4 路 compiler-compiles-compiler `BYTE_IDENTICAL` 差分测试 |
| `TEST-V2-W12-12C-LIBPNG-*` | 12C | 锁定版 `libpng`（链接 `zlib v1.3.1`）4 路 `BYTE_IDENTICAL` 差分测试 |
| `TEST-V2-W12-12C-ARM64-LINUX-*` | 12C | ARM64 `Linux v6.6.70` 核心 TU 交叉编译（`18 → 40+` `ELF64 EM_AARCH64`） |
| `TEST-V2-W12-12C-CROSSLTO-*` | 12C | `utiny-bridge-rust` opt-in `UTINY_RUST_CODEGEN_BACKEND` LLVM-18 C↔Rust Cross-LTO（`utiny build`） |
| `TEST-V2-W12-12D-COV-*` | 12D | 真实边界与错误路径覆盖率冲刺测试（目标 `>= 92.5%` LH/LF） |
| `TEST-V2-W12-12E-PERF-01` | 12E | 5 模式 `-O0`/`-O2` 确定性、零丢警告与复用 `Session` 下 `-O2` 零 include 及作用域 include `Reuse` 命中回归测试 |

## 6. 执行顺序与审计门禁（Execution Order & Audit Gates）

1. **执行顺序**：严格按 **`12A → 12B → 12C → 12D → 12E`** 串行推进；每项行为变更与缺陷修复严格执行 **R2 TDD**（保留红态与绿态日志证据）。
2. **保护文件与仓外语料**：零修改 `Cargo.toml` / `Cargo.lock`（`71/71`）/ `plugins/rustc_codegen_utiny/Cargo.toml` / `crates/utiny-ir/src/ssa/inst.rs`（`33/35`）；零入库第三方源码；严禁修改既有 `/tmp/utiny-corpus/` 仓库。
3. **每轨全量验证**：
   - `cargo fmt --all -- --check`（含插件 `rustfmt`、`gofmt`、`bash -n`）
   - `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`
   - `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`
   - `plugins/rustc_codegen_utiny` nightly 测试全量通过（12C 起 `32/32`，`0 SKIP`、`0` warnings）
   - 仓外 C 语料全量通过（12C 起 `15/15`）
   - `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w12*-lcov.info --fail-under-lines 92`（12D/12E 收紧至 `--fail-under-lines 92.5`；结束后立即删除 `target/llvm-cov-target` 与 `*.profraw`）
   - `bash scripts/self-check.sh`（`4/4 PASS`）
4. **逐轨独立只读审计**：每一轨（`12A / 12B / 12C / 12D / 12E`）完成后必须通过独立只读审计达成 **`0 P0 / 0 P1`** 方可进入下一轨。
5. **终审与合入守卫**：Wave 12 全轨完成后须完成全分支独立只读终审（`0 P0 / 0 P1`）、活体文档同步（本规格实测章节与 `INSTANCE.md <= 80` 行）并经 **`ask_question` 获得用户签核**，此前严禁合入 `main`。

## 7. Track 12A 实测记录（2027-01-02，分支 `feat/v2-wave12`）

### 7.1 零净增文件重构与单文件棘轮（`142 → 142/150`，max `<= 2,400`）

- **内联 4 个小体量文件（`-4`，保留 100% `pub mod` 与 `pub use` 路径）**：
  - 删除 `crates/utiny-ir/src/ssa/arena.rs`（`88` LOC）→ 内联至 `crates/utiny-ir/src/ssa/mod.rs`（`pub mod arena`）
  - 删除 `crates/utiny-abi/src/header.rs`（`104` LOC）→ 内联至 `crates/utiny-abi/src/lib.rs`（`pub mod header`）
  - 删除 `crates/utiny-frontend-kit/src/layout.rs`（`121` LOC）→ 内联至 `crates/utiny-frontend-kit/src/lib.rs`（`pub mod layout`）
  - 删除 `crates/utiny-frontend-spi/src/graph.rs`（`146` LOC）→ 内联至 `crates/utiny-frontend-spi/src/lib.rs`（`pub mod graph`）
- **拆分 Top-4 超 `2,400` LOC 单文件（`+4`，显式导入，零 `use super::*;`）**：

| 原文件 | 原 LOC | 拆分后主文件（LOC） | 新抽离文件（LOC） |
|---|---:|---|---|
| `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs` | `2,646` | `global_init.rs`（`1,783`） | `global_addr.rs`（`883`） |
| `crates/utiny-frontend-c/src/c_v2/lower/mod.rs` | `2,642` | `lower/mod.rs`（`2,048`） | `abi_layout.rs`（`634`） |
| `crates/utiny-backend-llvm/src/emit/inst.rs` | `2,600` | `emit/inst.rs`（`1,718`） | `call_va.rs`（`868`） |
| `crates/utiny-frontend-c/src/c_v2/sema/decls.rs` | `2,515` | `sema/decls.rs`（`2,103`） | `init_check.rs`（`558`） |

- **当前棘轮实测**：
  - `crates/*/src = 142/150` `.rs` 文件（总计 `107,292` LOC；净文件变化 **`+0`**）
  - `crates/*/src` Top-5：`parallel.rs = 2,389`、`bridge-cpp/abi.rs = 2,316`、`bridge-python/func_emit.rs = 2,289`、`bridge-cpp/compiler.rs = 2,209`、`sema/decls.rs = 2,103` — **全部 `<= 2,400`**
  - `plugins/*/src = 10` `.rs` 文件（总计 `9,354` LOC；最大 `intrinsics/mod.rs = 1,672 <= 1,800`）
  - `crates/utiny-ir/src/ssa/inst.rs = 33/35`；`Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` / `inst.rs` 相对 `2f3d8ad` **零 diff**
  - 非测试 `use super::*; = 0`、`*_fn.rs = 0`、`src/` 零探针残留、仓内零 `*.profraw`/`lcov.info`、`rustup default = stable-x86_64-unknown-linux-gnu`

### 7.2 7 项真实缺陷修复与 R2 TDD 红/绿证据

- **红态证据**：`/tmp/utiny-w12a-tdd-red.log`（`EXIT=1`）：
  - `TEST-V2-W12-12A-ABI-01`（`c_lower_v3` & `v2_parallel_db_hooks`）：红态暴露 `<{ [16 x i8] }>`（`TypeId(2), 16`）而非 `<{ [2 x i64] }>`（`TypeId(5), 2`）；
  - `TEST-V2-W12-12A-INIT-01`（`c_lower_v3` & `v2_parallel_db_hooks`）：红态暴露 `E-C-INIT: non-constant scalar value in global initializer`；
  - `TEST-V2-W12-12A-ZERO-INC-01`（`v2_parallel_db_hooks`）：红态修改 `b.h` 后 `hits=0`（预期 `2`）；
  - `TEST-V2-W12-12A-LINKER-TLS-01`（`utiny-ir::ssa::linker::tests`）：红态允许 TLS weak 全局与非 TLS 强别名链接通过且 `thread_local_globals` 泄漏 `GlobalId(0)`；
  - `TEST-V2-W12-12A-LLVM-USED-01`（`plugins/rustc_codegen_utiny`）：红态将 `@KEEP_LINKER_SYM` 误发进 `@llvm.compiler.used`；
  - `TEST-V2-W12-12A-GLOBAL-PTR-01`：确认修复前存在冗余 `eval_const_expr` 二次求值与 `write_scalar_const_bytes` `unwrap_or(0)` 静默清零路径（顶层/聚合测试均核验单条 `E-C-INIT`）；
  - Fix 7（`c_lower_v3.rs:5503-5511, 5560-5572`；`5ad3984` 原 `5503,5555`）：收紧为精确错误码校验（`E-C-INIT`/`E-C-TYPE`）与全部 6 个全局符号无错降级校验（注：`c_lower_v3.rs` 中 `S20` 按 C ABI 8 字节对齐实际为 `24 B` → `<{ [3 x i64] }>`；`utiny-ir/src/ssa/text.rs` 当前仅含打印器无解析器，反序列化由 `serde_json` 覆盖）。
- **绿态证据**：`/tmp/utiny-w12a-tdd-green.log`（`EXIT=0`，`12/12` 通过）：
  - `utiny-frontend-c` (`c_lower_v3`): `5/5 ok`（含 `ABI-01`、`INIT-01` 正负例、`GLOBAL-PTR-01`、Fix 7 收紧用例）
  - `utiny-driver` (`v2_parallel_db_hooks`): `3/3 ok`（含 `ZERO-INC-01` `0/3 → 3/0 → 2/1`、`ABI-01` x86_64 vs `clang-18` 与 ARM64 `qemu-aarch64-static` vs `aarch64-linux-gnu-gcc` `BYTE_IDENTICAL`、`INIT-01` vs `clang-18` `BYTE_IDENTICAL`）
  - `utiny-ir`: `linker::tests` `1/1 ok`（Cases A–E）、`ssa_ir_v3` `1/1 ok`（`linker_used_symbols` serde 往返与旧版缺省）
  - `utiny-backend-llvm` (`backend_llvm_v3`): `1/1 ok`（`linker_used_symbols` 文本打印、`E-SSA-GLOBAL` 校验、内部重命名合并、`@llvm.used`/`@llvm.compiler.used` 分离及 `opt-18 -passes=verify`）
  - `rustc_codegen_utiny` (`codegen_e2e`): `1/1 ok`（`#[used(linker)]` → `@llvm.used`、`#[used(compiler)]` → `@llvm.compiler.used`、`-Wl,--gc-sections` 后 `nm` 保活）

### 7.3 全量验证门禁日志汇总

| 门禁 | 结果 | 日志 |
|---|---|---|
| 格式（`cargo fmt` + nightly `rustfmt` + `gofmt -l` + `bash -n`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12a-fmt.log` |
| Lint（`clippy --locked --workspace --all-targets -- -D warnings`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12a-clippy.log` |
| Workspace 分片全量测试（5 parts，`119/119` root tests） | `154` suites / **`1,196` passed** / `0` failed / `0` ignored / `0` filtered / `0` skips（`dup=0`, `missed=0`, `extra=0`, `EXIT=0`） | `/tmp/utiny-w12a-tests.log` (`-part1..5.log`) |
| Nightly 插件测试（2 disjoint parts） | **`30/30` passed** / `0` failed / `0` ignored / `0` skips / `0` warnings（`EXIT=0`） | `/tmp/utiny-w12a-plugin.log` (`-part1..2.log`) |
| 仓外 C 语料（release `utiny`） | **`13/13` passed** / `0` failed（`EXIT=0`） | `/tmp/utiny-w12a-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2 --full` | **`24/24` PASS**（`w=1 30.457s`、`w=4 8.344s`、`bytes=182,752`、`w=1==w=4` `24/24` 相同、相对 `/tmp/utiny-w11e-linux.sha256` `eq=24/24 changed=0/24`、`EXIT=0`） | `/tmp/utiny-w12a-linux.log` |
| 自检（`bash scripts/self-check.sh`） | **`4/4` PASS**（`EXIT=0`） | `/tmp/utiny-w12a-selfcheck.log` |

### 7.5 Track 12A-fix 审计 P1/P2 修复记录（2027-01-02；注：7.4 为独立只读审计阶段编号，未单设正文小节）

- **P1-1（零长度数组无括号初始化死循环 + 零字节元素数组超大槽位分配）**：
  - `crates/utiny-frontend-c/src/c_v2/sema/init_check.rs`：在 `check_initializer_inner` 的全部 3 处 `check_initializer_from_slice` 调用前记录 `let start_i = i;` 并保证前进（`if i == start_i { i += 1; }`）；在 `check_initializer_from_slice`（委托至 `check_initializer_from_slice_inner`）补充 `enter_depth`/`leave_depth` 深度守卫、`Array` 循环零推进即 `break`（防止 `int hm[100000000][0]` 空转）、以及 `Record` 循环在零推进时保留 `first_rhs` 且仅在 `!field_ok` 时提前 `break`。
  - `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs`：`lower_global_init`（数组分支）与 `lower_global_init_from_slice`（数组分支）在 `self.c_sizeof(elem) == 0` 时直接短路返回 `(ssa_ty, GlobalInit::ZeroInit)`，修复 `gdb` 实测暴露的 `int hm[100000000][0] = { 42 };` 触发 `vec![GlobalInit::ZeroInit; 100_000_000]` 超时/OOM。
  - 回归测试：`TEST-V2-W12-12A-FIX-01`（`crates/utiny-frontend-c/tests/c_lower_v3.rs::test_v2_w12_12a_fix_zero_len_array_init_terminates`）覆盖 `struct ZOnly { int a[0]; } arr[1] = { 42 };`、`int m[2][0] = { 42 };`、`struct ZWrap { struct ZOnly z; } arr[1] = { 42 };`、`int hm[100000000][0] = { 42 };`、本地括号结构体数组初始化、`struct ZLead { int a[0]; int b; }` 以及 140 层嵌套触发 `E-C-DEPTH-01`。
- **P2-1（`linker_used_symbols` 中 `Linkage::Internal` 别名重命名映射）**：
  - `crates/utiny-ir/src/ssa/linker.rs`：Pass 3 记录 `internal_alias_maps[mod_idx]`，在 `merged_linker_used` 合并时复用 Pass 3 的精确重命名结果（而非二次调用 `fresh_internal_name` 或静默保留原名）。
  - 回归测试：`TEST-V2-W12-12A-FIX-02`（`crates/utiny-ir/src/ssa/linker.rs::tests::test_v2_w12_12a_fix_linker_used_internal_alias_rename`）验证跨 3 模块（含 `__utiny_int_0_a_int` 冲突保留与同名外部别名）精确映射至 `{"__utiny_int_0_1_a_int", "__utiny_int_1_a_int", "a_int"}` 并通过 `verify_ssa`。
- **P2-2（`init_check.rs` 丢弃返回值 / 缺深度守卫、`local_init.rs` 括号剥离）**：
  - `init_check.rs`：`check_initializer_inner` 原 `let _ = self.check_initializer_from_slice(...)` 改为 `all_ok &= ok;`；`check_initializer_from_slice` 已加 `enter_depth`/`leave_depth` 守卫。
  - `crates/utiny-frontend-c/src/c_v2/lower/stmt/local_init.rs`：`is_whole_agg_expr_init` 对表达式先调用 `unwrap_paren(e)`，与 `global_init.rs:86` 对齐。
- **P2-4（规格行号校正与临时目录清理）**：
  - 校正本文 `§3`/`AC-W12-02`/`§5`/`§7.2` 中 `global_init.rs:1163-1172`（`5ad3984` 基线行号）与 `c_lower_v3.rs:5503-5511, 5560-5572` 行号引用。
  - 清理 `/tmp/utiny-w12a-{abi-diff,init-diff,zero-inc}-*` 临时 TDD 红态目录。
- **R2 TDD 红/绿证据与全量验证门禁**：
  - 红态：`/tmp/utiny-w12a-fix-tdd-red.log`（`FIX01_EXIT=124` `timeout 10s`、`FIX02_EXIT=101` `left: {"a_int"}` vs `right: {"__utiny_int_0_1_a_int", "__utiny_int_1_a_int", "a_int"}`、`EXIT=1`）。
  - 绿态：`/tmp/utiny-w12a-fix-tdd-green.log`（`FIX01_EXIT=0` `0.02s`、`FIX02_EXIT=0` `0.00s`、`EXIT=0`）。
  - 格式（`cargo fmt` + nightly `rustfmt` + `gofmt -l` + `bash -n`）：`PASS`（`EXIT=0`，`/tmp/utiny-w12a-fix-fmt.log`）。
  - Lint（`clippy --locked --workspace --all-targets -- -D warnings`）：`PASS`（`EXIT=0`，`/tmp/utiny-w12a-fix-clippy.log`）。
  - Workspace 分片全量测试（5 parts，`119/119` root tests）：`154` suites / **`1,198` passed** / `0` failed / `0` ignored / `0` filtered / `0` skips（`dup=0`, `missed=0`, `extra=0`, `EXIT=0`，`/tmp/utiny-w12a-fix-tests.log` + `-part1..5.log`）。
  - 仓外 C 语料（release `utiny`）：**`13/13` PASS**（`EXIT=0`，`/tmp/utiny-w12a-fix-corpus.log`）。
  - 自检（`bash scripts/self-check.sh`）：**`4/4` PASS**（`EXIT=0`，`/tmp/utiny-w12a-fix-selfcheck.log`）。
  - Nightly 插件回归（`test_v2_w12_12a_used_linker_emits_llvm_used_and_survives_gc`）：**`1/1` ok**（`0.29s`，`EXIT=0`，`/tmp/utiny-w12a-fix-plugin.log`；`plugins/` 本次零改动）。
  - 棘轮与保护文件：`crates/*/src = 142/150`（`107,427` LOC，max `parallel.rs = 2,389 <= 2,400`）、`plugins/*/src = 10`（`9,354` LOC，max `intrinsics/mod.rs = 1,672 <= 1,800`）、`inst.rs = 33/35`、相对 `2f3d8ad` 零保护文件 diff、非测试 `use super::*; = 0`、`*_fn.rs = 0`、零探针残留、`rustup default = stable-x86_64-unknown-linux-gnu`。

## 8. Track 12B 实测记录（2027-01-02，分支 `feat/v2-wave12`）

### 8.1 中端优化升级摘要（`+0` 新文件，`142/150`，`inst.rs = 33/35`）

1. **内部函数级 `GlobalDcePass`（`crates/utiny-ir/src/ssa/passes/dce.rs`、`passes/mod.rs`、`ssa/mod.rs`）**：基于根集合（非 `Linkage::Internal`、`is_declaration`、`used_symbols`、`linker_used_symbols`、`module_asm` 标识符引用、`aliases` 目标、`GlobalInit` 递归 `Aggregate`/`SymbolAddr`/`SymbolOffset`）执行 DFS (`worklist.pop()`) 可达性分析；清理不可达 `Internal` 函数（含死循环互调链与内联后孤立函数），借助 `Arena::into_vec` 零拷贝压缩并重映射全部 `FuncId`（函数体 `Call`/`ConstAddr`、`globals`、`aliases`、`used_symbols`、`symbol_visibilities`），且 `preserves_cfg() = false` 并在发生删减时清空并裁剪 `cfg_cache`；接入 `PassManager::for_opt_level(opt_level >= 1)` 的 `pre_passes`（首轮前）与 `post_passes`（固定点与 `post_inline_cleanup` 后）。
2. **Jump Threading（`crates/utiny-ir/src/ssa/passes/simplify_cfg.rs`）**：对仅含 `Phi` 且终结于 `CondBr`/`Switch`（经 `mask_u128` 掩码匹配）的非入口 `mid` 块，沿前驱常量边穿线 `pred -> mid -> succ` 并向 `succ` `Phi` 转发值（兼容 `Switch` 重复边去重与 `mid` 保留其他动态前驱；严守非 `Phi` 指令、`CallBr` 前驱、已有冲突直边与逃逸 `mid` `Phi` 拒绝守卫）；变更后立即失效 `cfg_cache` 并复跑 `prune_unreachable_blocks`。
3. **边敏感分支值传播（`crates/utiny-ir/src/ssa/passes/const_prop.rs`）**：迭代式支配树 DFS 沿唯一前驱支配边（`preds(child) == [parent]` 且 `then_bb != else_bb`）传播 `cond = 1/0` 与 `ICmp::Eq/Ne(x, C)` 常量事实（`undo_log` 严格作用域隔离，遇多前驱汇合块或循环头立即保存清空），保持 `preserves_cfg() = true`。
4. **增强型 `InstCombinePass`（`crates/utiny-ir/src/ssa/passes/inst_combine.rs`）**：补齐嵌套 `(x & M1) & M2` 与 `(x | M1) | M2` 折叠（复用外层掩码 `ValueId`，全 0/全 1 直接化简，`mask_u128` 严防 `I128` 溢出）、`and(zext(x), mask) -> zext(x)`（仅当 `(mask & src_mask) == src_mask`）、`Select(cond: I1, 1, 0) -> ZExt(cond)`（目标 `I1` 时化简为 `cond`）、以及整型 `Add`/`Mul`/`And`/`Or`/`Xor` 与 `ICmp::Eq`/`Ne` 交换律良基规范化（助力 `CsePass` 命中，单遍达固定点）。
5. **`InlinePass` 上提 `Alloca` 字节上限与可提升性/逃逸守卫（`crates/utiny-ir/src/ssa/passes/inline.rs`）**：向 `compute_callee_plan` 传入 `&SsaTypeTable` 与 `Option<&TargetSpec>`；除非 `InlineHint::AlwaysInline`，强制执行单调用点上提静态 `Alloca` 总字节 `<= 128 B`（未知大小即拒）、以及严格 `mem2reg` 可提升标量检查（逃逸/非标量 `Alloca` 上限 `<= 1` 个且 `<= 32 B`）。

### 8.2 BEFORE vs AFTER `-O2` IR 与 Rust `iso_opt_allocas` 对比

- **日志证据**：BEFORE `/tmp/utiny-w12b-before-ir.log`（`EXIT=0`）→ AFTER `/tmp/utiny-w12b-after-ir.log`（`EXIT=0`）& `/tmp/utiny-w12b-plugin-part1.log`（`EXIT=0`）。

| 语料 / 指标 | `funcs` (B→A) | `insts` (B→A) | `allocas` (B→A) | `loads` (B→A) | `stores` (B→A) | `ir_bytes` (B→A) | `obj_bytes` (B→A) |
|---|---:|---:|---:|---:|---:|---:|---:|
| `sqlite3.c` | `2,487 → 2,335` (`-6.1%`) | `192,544 → 191,242` (`-0.7%`) | `964 → 964` (`0`) | `24,443 → 24,220` (`-223`) | `9,512 → 9,373` (`-139`) | `7,591,251 → 7,539,336` (`-51,915`) | `1,572,112 → 1,572,288` (`+176`) |
| `zstd_compress.c` | `360 → 264` (`-26.7%`) | `14,093 → 13,186` (`-6.4%`) | `263 → 258` (`-5`) | `1,512 → 1,416` (`-96`) | `1,059 → 994` (`-65`) | `607,913 → 572,567` (`-35,346`) | `107,512 → 107,512` (`0`) |
| `lua lvm.c` | `32 → 32` (`0`) | `7,888 → 7,888` (`0`) | `32 → 32` (`0`) | `994 → 994` (`0`) | `290 → 290` (`0`) | `395,213 → 395,213` (`0`) | `47,952 → 47,952` (`0`) |
| `Linux v6.6.70` 24-TU | `1,002 → 582` (`-41.9%`) | `15,710 → 12,732` (`-19.0%`) | `366 → 264` (`-27.9%`) | `1,535 → 1,306` (`-14.9%`) | `954 → 735` (`-23.0%`) | `4,474,787 → 4,350,791` (`-123,996`) | `182,752 → 182,760` (`+8`) |

| Rust 插件基准 | `iso_no_opt_allocas` | `iso_opt_allocas` (B→A) | `delta` (B→A) |
|---|---:|---:|---:|
| `object+memchr+hashbrown+indexmap` (`TEST-V2-W10-10C-RUST-OBJ-01`) | `60,763` | `17,868 → 16,886` (`-982`, **`-5.50%`**) | `42,895 → 43,877` |
| `rayon+clap` (`TEST-V2-W10-10C-RUST-RAYON-CLAP-01`) | `116,133` | `41,658 → 38,974` (`-2,684`, **`-6.44%`**) | `74,475 → 77,159` |

### 8.3 R2 TDD 红/绿证据与全量验证门禁

- **红态证据**：`/tmp/utiny-w12b-tdd-red.log`（`EXIT=101`，`0 passed; 5 failed`，全部 5 个 `test_v2_w12_12b_*` 均通过 `verify_ssa` 并因缺失优化行为断言失败）。
- **绿态证据**：`/tmp/utiny-w12b-tdd-green.log`（`EXIT=0`，`5 passed; 0 failed`：`GDCE-01` 含 `GlobalDcePass` `cfg_cache` 校验、`CFG-01` 含 `Switch` 重复边与负例、`CFG-02`、`IC-01` 含 `trunc(zext/sext)` 与 `select->I1` 及固定点、`INLINE-01`）。

| 门禁 | 结果 | 日志 |
|---|---|---|
| 格式（`cargo fmt` + nightly `rustfmt` + `gofmt -l` + `bash -n`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12b-fmt.log` |
| Lint（`clippy --locked --workspace --all-targets -- -D warnings`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12b-clippy.log` |
| Workspace 分片全量测试（5 parts，`119/119` root tests） | `154` suites / **`1,203` passed** / `0` failed / `0` ignored / `0` filtered / `0` skips（`dup=0`, `missed=0`, `extra=0`, `EXIT=0`） | `/tmp/utiny-w12b-tests.log` (`-part1..5.log`) |
| Nightly 插件测试（2 disjoint parts） | **`30/30` passed** / `0` failed / `0` ignored / `0` skips / `0` warnings（`EXIT=0`） | `/tmp/utiny-w12b-plugin.log` (`-part1..2.log`) |
| 仓外 C 语料（release `utiny`） | **`13/13` passed** / `0` failed（`EXIT=0`） | `/tmp/utiny-w12b-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2 --full` | **`24/24` PASS**（`w=1 29.905s` vs 12A `30.457s` `-1.81%`、`w=4 7.965s` vs 12A `8.344s` `-4.54%`、`bytes=182,760`、`w=1==w=4` `24/24` 相同、`combined_sha256=353edadf354bb74809dd022da5803176de001c4c45c17d27d90be4985aa7a27d`、相对 12A `eq=18/24 changed=6/24`、`EXIT=0`） | `/tmp/utiny-w12b-linux.log` |
| 自检（`bash scripts/self-check.sh`） | **`4/4` PASS**（`EXIT=0`） | `/tmp/utiny-w12b-selfcheck.log` |

- **棘轮与卫生核验**：`crates/*/src = 142/150`（`108,668` LOC，max `parallel.rs = 2,389 <= 2,400`）、`plugins/*/src = 10`（`9,354` LOC，max `intrinsics/mod.rs = 1,672 <= 1,800`）、`inst.rs = 33/35`、相对 `2f3d8ad` 零保护文件 diff、非测试 `use super::*; = 0`、`*_fn.rs = 0`、零探针残留、仓内零 `*.profraw`/`lcov.info`、`rustup default = stable-x86_64-unknown-linux-gnu`、`/tmp/utiny-corpus/` 未修改。

### 8.5 Track 12B-fix 审计 P0/P1/P2 修复记录（2027-01-02，分支 `feat/v2-wave12`）

1. **P0-1（`crates/utiny-ir/src/ssa/passes/simplify_cfg.rs:357-369`）**：`thread_jumps` 此前仅检查 `mid_phis.values()`（来自 `pred` 的入边），若 `mid` 中任意 `Phi` 在其他前驱（如回边 `latch`）引用了 `mid` 定义的 `Phi`（自引用或互引用），穿线 `pred -> succ` 会破坏 `mid` 对 `latch` 的支配关系并触发 `E-SSA-DOMINANCE`。现改为遍历 `mid_blk.insts` 所有 `Inst::Phi` 的全部 `incoming`（`in_val`），一旦 `mid_phis.contains_key(&in_val)` 即拒绝穿线。回归测试 `TEST-V2-W12-12B-FIX-01`（覆盖自引用环携带 `Phi`、双 `Phi` 互引用、`PassManager::for_opt_level(2)` 验证通过及非自引用对照仍可正常穿线 `pred -> st`）。
2. **P1-1（`crates/utiny-ir/src/ssa/passes/dce.rs:104-197`）**：`GlobalDcePass` 现一次性构建 `HashMap<&str, Vec<FuncId>>`（仅 `Internal` 非声明定义），并在 DFS 工作表循环内扫描可达函数的 `Inst::InlineAsm` 与 `Term::CallBr` `template`（按 `O(asm_bytes)` 分词匹配），确保汇编间接/传递引用（如 `root_fn -> InlineAsm(helper_a) -> CallBr(helper_b)`）存活且不可达宿主不保活。
3. **P1-2（`crates/utiny-ir/src/ssa/passes/dce.rs:104-112`）**：移除 `is_ident_byte` 中的 `b'$'`，统一复用 `for_each_asm_token`（与 `crates/utiny-backend-llvm/src/emit/mod.rs:43` `collect_asm_tokens` 严格一致：`c.is_ascii_alphanumeric() || c == '_' || c == '.'`）同时服务 `module_asm`、`Inst::InlineAsm` 与 `Term::CallBr`，保活 AT&T `$sym` 立即数符号引用且拒绝前缀误配（`my_static_fn_suffix` 不误保活 `my_static_fn`）。回归测试 `TEST-V2-W12-12B-FIX-02`。
4. **安全 P2**：
   - `crates/utiny-ir/src/ssa/passes/const_prop.rs:541-544, 633-637`：在 `Inst::ConstInt` 写入 `consts` 与 `Inst::Select` 条件判非零时补齐 `mask_u128(bits)` 纵深防御（与 `simplify_cfg.rs` 对齐）。
   - `docs/specs/SPEC-V2-WAVE12.md:226`：修正 `BFS` 表述为 `DFS (worklist.pop())`。

- **R2 TDD 红/绿证据**：
  - 红态：`/tmp/utiny-w12b-fix-tdd-red.log`（`EXIT=101`，`0 passed; 2 failed`：`FIX-01` 复现 `loop_self_phi` `v3` 与 `loop_mutual_phi` `v5`/`v6` 的 `E-SSA-DOMINANCE`；`FIX-02` 复现 `kept={"my_static_fn_suffix", "root_fn"}`，丢失 `helper_a`/`helper_b`/`inline_att_fn`/`mod_att_fn`）。
  - 绿态：`/tmp/utiny-w12b-fix-tdd-green.log`（`EXIT=0`，`2 passed; 0 failed`）。

| 门禁 | 结果 | 日志 |
|---|---|---|
| 格式（`cargo fmt` + nightly `rustfmt` + `gofmt -l crates plugins scripts` + `bash -n`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12b-fix-fmt.log` |
| Lint（`CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12b-fix-clippy.log` |
| Workspace 分片全量测试（5 parts，`119/119` root tests） | `154` suites / **`1,205` passed** / `0` failed / `0` ignored / `0` filtered / `0` skips（`dup=0`, `missed=0`, `extra=0`, `EXIT=0`） | `/tmp/utiny-w12b-fix-tests.log` (`-part1..5.log`) |
| Nightly 插件测试（2 disjoint parts） | **`30/30` passed** / `0` failed / `0` ignored / `0` skips / `0` warnings（`EXIT=0`） | `/tmp/utiny-w12b-fix-plugin.log` (`-part1..2.log`) |
| 仓外 C 语料（release `utiny`） | **`13/13` passed** / `0` failed（`EXIT=0`） | `/tmp/utiny-w12b-fix-corpus.log` |
| `Linux v6.6.70` 24-TU `-O2 --full` | **`24/24` PASS**（`w=1 31.359s`、`w=4 8.321s`、`bytes=182,760`、`w=1==w=4` `24/24` 相同、`combined_sha256=353edadf354bb74809dd022da5803176de001c4c45c17d27d90be4985aa7a27d`、相对 12B `eq=24/24 changed=0/24`、`EXIT=0`） | `/tmp/utiny-w12b-fix-linux.log` |
| 自检（`bash scripts/self-check.sh`） | **`4/4` PASS**（`EXIT=0`） | `/tmp/utiny-w12b-fix-selfcheck.log` |

- **棘轮与卫生核验**：`crates/*/src = 142/150`（`108,700` LOC，max `parallel.rs = 2,389 <= 2,400`）、`plugins/*/src = 10`（`9,354` LOC，max `intrinsics/mod.rs = 1,672 <= 1,800`）、`inst.rs = 33/35`、相对 `2f3d8ad` 零保护文件 diff、非测试 `use super::*; = 0`、`*_fn.rs = 0`、零新增探针、仓内零 `*.profraw`/`lcov.info`、`rustup default = stable-x86_64-unknown-linux-gnu`、`/tmp/utiny-corpus/` 未修改。

## 9. Track 12C 实测记录（2027-01-02，分支 `feat/v2-wave12`）

### 9.1 仓外 C 语料扩张（`14 → 16`，主动目标 `13 → 15/15`）

- `scripts/corpus/fetch-corpus.sh` 新增两个经 `git ls-remote` 核验的 40-hex 固定提交：
  - `tinycc`（`release_0_9_27`）：`https://repo.or.cz/tinycc.git` @ `d348a9a51d32cece842b7885d27a411436d7887b`（`dirty=0`）。
  - `libpng`（`v1.6.59^{}`）：`https://github.com/pnggroup/libpng.git` @ `cd952f49f95bb27154ae77dbb103032d95f6e580`（`dirty=0`）。
- `scripts/acceptance/v2-native-corpus.sh` 新增 `tinycc`（生成 `config.h` 含 `TCC_VERSION "0.9.27"`，`ONE_SOURCE=1`，编译 `tcc.c`）与 `libpng`（拷贝 `scripts/pnglibconf.h.prebuilt` → `pnglibconf.h` 及 `zlib/{zlib.h,zconf.h}`，编译 `png.c`），release `utiny` 实测 **`passed=15 failed=0`**（`/tmp/utiny-w12c-corpus.log`，`EXIT=0`）。

### 9.2 Nightly `rustc_codegen_utiny` Stage-2 自举与 `utiny-db`/`salsa`（`30 → 32/32 PASS`，`0` 警告，`0 SKIP`）

| 测试 ID / 用例 | 规模 | `debug_allocas` | `release_allocas` | `iso_no_opt_allocas` | `iso_opt_allocas` | `delta` | `stdout_bytes` | 耗时 |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| `TEST-V2-W12-12C-SELFHOST-STAGE2-01`（`codegen_e2e.rs:6708,7181`） | 7 个核心 crate（`utiny-abi` 803 + `utiny-base` 2,416 + `utiny-ir` 14,938 + `utiny-frontend-kit` 590 + `utiny-frontend-spi` 647 + `utiny-frontend-c` 42,873 + `utiny-backend-llvm` 9,925 = **`72,192` LOC**）+ 离线 registry 依赖 | `728,237` | `241,024` | `792,014` | `241,024` | `550,990` | `295` | `522.86s` |
| `TEST-V2-W12-12C-SELFHOST-SALSA-01`（`codegen_e2e.rs:7203,7495`） | `utiny-base` + `utiny-db`（`719` LOC）+ `salsa-0.28.2`（默认 features，含 `inventory`/`rayon`/`accumulator`） | `299,973` | `79,722` | `283,629` | `79,722` | `203,907` | `274` | `261.64s` |

- `TEST-V2-W12-12C-SELFHOST-STAGE2-01` 在 `TempDir` 中构建完整 Stage-2 C 编译器流水线（`preprocess` → `parse_translation_unit_with_pragmas` + `attach_macro_origins_from_tokens` → `check_parsed` → `lower_checked_unit` + `verify_ssa` → `PassManager::for_opt_level(2).run` → `emit_ssa_module` → `HostToolchain::compile_ir_to_object` → `clang-18` 链接执行），输入涵盖 struct/union/bitfield/指针/computed goto `&&label`/浮点/递归/宏，断言 `stock_debug`/`utiny_debug`/`stock_release`/`utiny_release` 的 LLVM IR、ELF `.o` SHA256 与执行输出均 `BYTE_IDENTICAL`。
- `TEST-V2-W12-12C-SELFHOST-SALSA-01` 实证 `nightly-2026-12-28` 下 `inventory-0.3.29` 默认 `#[used]` `.init_array` 构造器设置 `USED_LINKER`、直接进入 `@llvm.used` 并穿过 `-Wl,--gc-sections` 在 `main` 前执行，`plugins/rustc_codegen_utiny/src/constant.rs` 无需改动；完整通过冷构建、热复用、单头文件失效与兄弟复用、早截断及编译选项失效断言（`BYTE_IDENTICAL`）。
- 既有 30 项回归保持全绿：`TEST-V2-W11-11C-SELFHOST-01`（`part2`: `debug=302,336 release=87,378 iso_no_opt=307,797 iso_opt=87,378 delta=220,419 stdout_bytes=1344`, `433.25s`）、`part1` 29/29（`299.77s`）。

### 9.3 重量级 C 语料、ARM64 Linux `54` TUs 与 Rust Cross-LTO（`tests/v2_w12_track12c_corpus.rs`）

| 测试 ID / 用例 | 关键实测指标 | 结果 |
|---|---|---|
| `TEST-V2-W12-12C-TINYCC-01`（`v2_w12_track12c_corpus.rs:436`） | 4-way 自举编译 `tinycc`（x86_64 原生 + ARM64 `qemu-aarch64-static`）并由产出的 `tcc` 编译运行 C 程序；`wall=26.41s`（`ref_x86=12.55s utiny_x86=25.78s ref_arm64=13.37s utiny_arm64=21.75s`）；`stdout=tcc=TCC_SELFHOST acc=731 fb=89 va=589 fp=23100 bits=277:-14 raw=86` | 4-way `BYTE_IDENTICAL` |
| `TEST-V2-W12-12C-LIBPNG-01`（`v2_w12_track12c_corpus.rs:801`） | 15 核心 `libpng` `.c` + 15 `zlib` `.c`（`-DHAVE_UNISTD_H=1 -DPNG_ARM_NEON_OPT=0 -O2 -lm`）4-way PNG 编解码往返；`wall=48.64s`（`ref_x86=12.52s utiny_x86=48.46s ref_arm64=18.05s utiny_arm64=48.49s`）；`png_sha256=701ec18faad99881504da51e1711b130deea2732872d1bb70857fb38aaefc469`；`stdout=png=32x24 b=8 c=6 len=306 png_fnv=c924e847 px_fnv=c270f4c5 match=1` | 4-way `BYTE_IDENTICAL`（stdout + PNG SHA256） |
| `TEST-V2-W12-12C-ARM64-LINUX-01`（`v2_w12_track12c_corpus.rs:1026`） | `Linux v6.6.70` 扩展至 **`54/54` TUs**（`arch/arm64/{lib,mm,kernel}` + `lib/` + `mm/` + `kernel/`），`total_bytes=239,992`，`matched_global_syms=385`，`wall=356.60s` | `ELF64 EM_AARCH64` + 精确全局符号集与 `clang-18` 一致 |
| `TEST-V2-W12-12C-RUST-LTO-01`（`v2_w12_track12c_corpus.rs:1249`） | `UTINY_RUST_CODEGEN_BACKEND` 启用 `utiny build --lto` 真实 LLVM-18 Cross-LTO（C11 + Rust）及缺省拒绝/缓存隔离校验；`stdout=cross_lto_v1=107` | `BYTE_IDENTICAL`（vs stock 非 LTO） |

### 9.4 根因修复清单与 R2 TDD 证据

1. **`crates/utiny-frontend-c/src/c_v2/lower/global_init.rs:470, 1266`**：在独立整型全局初始化与字节缓冲标量初始化分支中补充 `self.try_eval_const_addr_int(e)` 回退，修复 `tinycc` `#define offsetof(type, field) ((size_t) &((type *)0)->field)` 触发的 `E-C-INIT`。回归测试 `TEST-V2-W12-12C-OFFSETOF-GLOBAL-01`（`crates/utiny-frontend-c/tests/c_lower_v3.rs:6172`）：红 `/tmp/utiny-w12c-tdd-red.log`（`EXIT=101`，3× `E-C-INIT`）→ 绿 `/tmp/utiny-w12c-tdd-green.log`（`EXIT=0`，`1 passed`）。
2. **`plugins/rustc_codegen_utiny/src/lower/term.rs:1071-1096, 1145-1183`**：支持被丢弃的 `InlineAsmOperand::Out { place: None }`（按 `xmm_reg`/`reg_byte`/指针位宽选取 `I128`/`I8`/`I32`/`I64`），并补齐 x86_64 寄存器 `r8`–`r15` 与字节寄存器 `al`/`ah`/`bl`/`bh`/`cl`/`ch`/`dl`/`dh`/`sil`/`dil`/`r8b`–`r15b`（修复 `portable-atomic` `x86::fence` 与 `cmpxchg16b`）。
3. **`plugins/rustc_codegen_utiny/src/lower/rvalue.rs:852`**：在 `lower_binop` 支持 `BackendRepr::ScalarPair` 比较运算（`Eq`/`Ne`/`Lt`/`Le`/`Gt`/`Ge`，经 `load_fat_ptr` + `PtrToInt` 比较），修复 Stage-2 自举中 `utiny-frontend-c` 的 `Arc<str>` `ArcEqIdent::eq`。
4. **`crates/utiny-bridge-rust/src/compiler.rs:165, 472-492, 577, 636, 970, 1048, 1229-1269`、`crates/utiny-driver/src/cache.rs:707`、`crates/utiny-driver/src/parallel.rs:1609`**：新增 opt-in `UTINY_RUST_CODEGEN_BACKEND`（及可选 `UTINY_RUST_TOOLCHAIN`）支持，未设置时 100% 保留 stock `rustc` LLVM-18 偏斜 fail-closed 行为；设置时经 `rustc -Zcodegen-backend=... -C panic=abort`（及 Cargo 的 `CARGO_TARGET_<TRIPLE>_RUSTFLAGS`/`CARGO_ENCODED_RUSTFLAGS`；Track 12D P2-4 统一为 `CARGO_ENCODED_RUSTFLAGS`）产出 LLVM-18 IR（含 `out_path` 不存在时按排序收集 `.rcgu.ll` 回退）并纳入 `rust_bridge_tool_fp` 缓存指纹；`parallel.rs` 仅 `+5/-3`（净增 2 行，`2,391 <= 2,400`）。

### 9.5 全量验证门禁与棘轮核验

| 门禁 | 结果 | 日志 |
|---|---|---|
| 格式（`cargo fmt` + nightly `rustfmt` + `gofmt -l crates plugins scripts` + `bash -n`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12c-fmt.log` |
| Lint（`CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12c-clippy.log` |
| Workspace 分片全量测试（`part1`/`part2`/`part3a`/`part3b`/`part4`/`part5`/`part6a`/`part6b`，`120/120` root tests） | `155` unique suites（`156` runs）/ **`1,210` passed** / `0` failed / `0` ignored / `0` skips（`dup_tests=0`, `missed=0`, `extra=0`, `v2_w12_track12c_corpus` 精确不相交切分 `part6a=3 + part6b=1`, `EXIT=0`） | `/tmp/utiny-w12c-tests.log` |
| Nightly 插件测试（4 disjoint shards） | **`32/32` passed** / `0` failed / `0` ignored / `0` skips / `0` warnings（`EXIT=0`） | `/tmp/utiny-w12c-plugin.log` (`-part1..4.log`) |
| 仓外 C 语料（release `utiny`） | **`15/15` passed** / `0` failed（`EXIT=0`） | `/tmp/utiny-w12c-corpus.log` |
| 自检（`bash scripts/self-check.sh`） | **`4/4` PASS**（`EXIT=0`） | `/tmp/utiny-w12c-selfcheck.log` |

- **棘轮与卫生核验**：`crates/*/src = 142/150`（`108,963` LOC，max `parallel.rs = 2,391 <= 2,400`）、`plugins/*/src = 10`（`9,526` LOC，max `intrinsics/mod.rs = 1,672 <= 1,800`）、`inst.rs = 33/35`、相对 `2f3d8ad` 零保护文件 diff（`Cargo.toml`/`Cargo.lock`/`plugins/rustc_codegen_utiny/Cargo.toml`/`inst.rs`）、非测试 `use super::*; = 0`、`*_fn.rs = 0`、零新增探针、仓内零 `*.profraw`/`lcov.info`、无残留 `/tmp/utiny-cg-test-*`、`rustup default = stable-x86_64-unknown-linux-gnu`、`/tmp/utiny-corpus/{tinycc,libpng,zlib}` 均 `dirty=0`。

---

## 10. Track 12D 实测记录（真实行为覆盖率冲刺至 `>= 92.5%` LH/LF + 审计 P2 打磨）

- **基线提交**：`e97ae5c8d4bf562026ad23189b760a9f39d6a325`（`feat/v2-wave12`）
- **核心结论**：在 17/17 workspace packages、121/121 root 集成测试、严格不相交分片（`dup_sf=0`, `dup_da=0`）口径下，干净 `cargo llvm-cov` 覆盖率由基线 `LH=74,537 / LF=80,993`（**`92.0289%`**）、`DA=74,076 / 79,822`（**`92.8015%`**）提升至最终 `LH=74,983 / LF=80,993`（**`92.5796%`**，**`+446` / `+0.5507pp`**）、`DA=74,490 / 79,822`（**`93.3201%`**，**`+414` / `+0.5187pp`**），通过 `cargo llvm-cov report --fail-under-lines 92.5`（`REPORT_RC=0`）。

### 10.1 安全审计 P2 打磨（6 项全部落地）

1. **12A-fix P2-1**（`crates/utiny-frontend-c/src/c_v2/sema/init_check.rs:380-390`）：`check_initializer_from_slice_inner` 命中零长数组（`n == 0`）且 `prechecked_rhs.is_none()` 时仍调用 `self.check_expr_decayed(e)`（保持 O(1) 终止与零 OOM，并上报 `E-C-UNDEF`）。扩展 `crates/utiny-frontend-c/tests/c_lower_v3.rs::test_v2_w12_12a_fix_zero_len_array_init_terminates` 覆盖 `int m[2][0] = { undef_var };`、`int hm[100000000][0] = { undef_var };` 与 `int a[2][2][0] = { undef_var };`（`/tmp/utiny-w12d-tdd-green.log` `EXIT=0`, `1 passed`；`/tmp/utiny-w12d-tdd-red.log` `EXIT=101` 直接检查 `checked.diagnostics` 并报 `z_mat_undef must emit exactly one E-C-UNDEF, got []`，`left: 0` vs `right: 1`）。
2. **12C P2-2**（`plugins/rustc_codegen_utiny/src/lower/term.rs:1166-1190`）：将丢弃的显式 x86 字节寄存器 `Out { place: None }`（`al`/`ah`/`bl`/`bh`/`cl`/`ch`/`dl`/`dh`/`sil`/`dil`/`r8b`–`r15b`）与 `reg_byte` 统一映射为 `SsaTypeTable::I8`。在 `plugins/rustc_codegen_utiny/tests/codegen_e2e.rs:4303-4333` 追加 check 6（`out("al") _`，断言 `call i8 asm` 与 `=&{al}`，保持插件总测试数 `32/32`）。
3. **12C P2-3**（`plugins/rustc_codegen_utiny/src/lower/rvalue.rs:852-880`）：将 `BackendRepr::ScalarPair` 比较守卫收紧为双方均为 `Primitive::Pointer(_) | Primitive::Int(_, Signedness::Unsigned)`，否则 `dcx().fatal(...)` fail-closed；Stage-2 自举 `TEST-V2-W12-12C-SELFHOST-STAGE2-01`（`516.06s`）回归通过。
4. **12C P2-4**（`crates/utiny-bridge-rust/src/compiler.rs:621-627`）：Cargo 传递 backend 参数统一使用 `\x1f` 分隔的 `CARGO_ENCODED_RUSTFLAGS`（替代空格分隔的 `CARGO_TARGET_<TRIPLE>_RUSTFLAGS`），实测不破坏目标构建亦不泄漏至 host `build.rs`，并在 `TEST-V2-W12-12D-COV-BRIDGES-CPP-GO-RUST-01` 以含空格路径端到端验证通过。
5. **12C P2-5**（`tests/v2_w12_track12c_corpus.rs:1424-1429`）：收紧 `RUST-LTO-01` step 4（`skew_build`）断言 `skew_stderr.contains("E-NATIVE-TOOLCHAIN-FAILED")`。
6. **12C P2-6**（`docs/specs/SPEC-V2-WAVE12.md`）：补充 `### 7.5` 说明注记，修正第 324 行源码行号引用为 `1229-1269`。

### 10.2 Clean Sharded `llvm-cov` 对比与分 Crate 增量

- **基线**：`/tmp/utiny-w12d-cov-baseline.log`（`EXIT=0`）、`/tmp/utiny-w12d-baseline-lcov.info` — `LH=74,537 / LF=80,993`（`92.0289%`）、`DA=74,076 / 79,822`（`92.8015%`）、`sf=135`、`dup_sf=0`、`dup_da=0`、`pkgs=17/17`。
- **终态**：`/tmp/utiny-w12d-cov.log`（`REPORT_RC=0`；脚本内联 `best_len` 匹配逻辑因根包 `src/lib.rs` 为纯重导出导致误报 `missing_pkgs=['utiny-compiler']` 而记 `EXIT=1`，随后由独立核验日志 `/tmp/utiny-w12d-cov-verify.log` 复核 **`pkgs=17/17 missing=[]`、`EXIT=0`**）、`/tmp/utiny-w12d-lcov.info` — `LH=74,983 / LF=80,993`（**`92.5796%`**）、`DA=74,490 / 79,822`（**`93.3201%`**）、`sf=135`、`dup_sf=0`、`dup_da=0`、`pkgs=17/17`。
- 注：清理阶段已确认 `target/llvm-cov-target` 不存在且仓内 `*.profraw` / `lcov.info` 数量为 `0`。

| Crate | Baseline `DA_H/DA_T` | Final `DA_H/DA_T` | Delta |
|---|---:|---:|---:|
| `utiny-frontend-c` | 29,763/32,070 (92.81%) | 29,991/32,070 (93.52%) | +228 (+0.71pp) |
| `utiny-bridge-python` | 6,141/6,691 (91.78%) | 6,213/6,691 (92.86%) | +72 (+1.08pp) |
| `utiny-backend-llvm` | 6,717/7,335 (91.57%) | 6,760/7,335 (92.16%) | +43 (+0.59pp) |
| `utiny-base` | 1,332/1,447 (92.05%) | 1,362/1,447 (94.13%) | +30 (+2.07pp) |
| `utiny-bridge-cpp` | 4,119/4,483 (91.88%) | 4,139/4,483 (92.33%) | +20 (+0.45pp) |
| `utiny-bridge-rust` | 3,124/3,434 (90.97%) | 3,134/3,434 (91.26%) | +10 (+0.29pp) |
| `utiny-bridge-go` | 2,979/3,259 (91.41%) | 2,984/3,259 (91.56%) | +5 (+0.15pp) |
| `utiny-ir` | 9,303/9,694 (95.97%) | 9,307/9,694 (96.01%) | +4 (+0.04pp) |
| `utiny-driver` | 7,356/7,982 (92.16%) | 7,358/7,982 (92.18%) | +2 (+0.03pp) |

- **Top 文件增量（`DA_H`）**：`f80.rs` (`+48`)、`func_emit.rs` (`+48`)、`global_init.rs` (`+31`)、`init_check.rs` (`+29`)、`numerics.rs` (`+28`)、`emit/mod.rs` (`+21`)、`ssa_lower/mod.rs` (`+20`)、`bridge-cpp/abi.rs` (`+20`)、`preproc/mod.rs` (`+18`)、`sema/const_eval.rs` (`+18`)、`stmts/dataflow.rs` (`+15`)、`global_addr.rs` (`+15`)、`sema/decls.rs` (`+12`)、`macro_expand.rs` (`+8`)、`bridge-rust/abi.rs` (`+8`)、`stmts/mod.rs` (`+7`)、`sema/exprs.rs` (`+6`)、`lower/const_eval.rs` (`+6`)、`toolchain/resolve.rs` (`+6`)、`emit/inst.rs` (`+6`)、`emit/call_va.rs` (`+6`)、`bridge-go/abi.rs` (`+5`)、`stmt/labels.rs` (`+4`)、`dwarf.rs` (`+4`)、`dce.rs` (`+3`)。

### 10.3 新增真实行为覆盖测试（`tests/v2_w12_track12d_coverage.rs`，34 项）

- 全部 34 项（零空壳/getter-only 测试、零伪造 OS 错误 mock）：`TEST-V2-W12-12D-COV-C-GLOBAL-INIT-01`、`TEST-V2-W12-12D-COV-C-GLOBAL-ADDR-01`、`TEST-V2-W12-12D-COV-C-EXPR-ASM-INIT-01`、`TEST-V2-W12-12D-COV-BASE-NUMERICS-01`、`TEST-V2-W12-12D-COV-LLVM-ARCHIVE-EMIT-01`、`TEST-V2-W12-12D-COV-IR-PASSES-01`、`TEST-V2-W12-12D-COV-PY-CHECKER-01`、`TEST-V2-W12-12D-COV-BRIDGES-CPP-GO-RUST-01`、`TEST-V2-W12-12D-COV-C-SEMA-PP-BITCAST-01`、`TEST-V2-W12-12D-COV-LLVM-ABI-SYSV-01`、`TEST-V2-W12-12D-COV-PY-LOWER-01`、`TEST-V2-W12-12D-COV-BRIDGES-DISCOVERY-01`、`TEST-V2-W12-12D-COV-C-F80-01`、`TEST-V2-W12-12D-COV-IR-MEMOPT-EMIT-01`、`TEST-V2-W12-12D-COV-PY-MULTI-AND-PP-01`、`TEST-V2-W12-12D-COV-TOOLCHAIN-CACHE-01`、`TEST-V2-W12-12D-COV-SYSV-SCALAR-EXHAUST-01`、`TEST-V2-W12-12D-COV-PY-AOT-PATHS-01`、`TEST-V2-W12-12D-COV-C-CONST-F80-01`、`TEST-V2-W12-12D-COV-C23-F80-CONST-01`、`TEST-V2-W12-12D-COV-PY-AOT-DEEP-01`、`TEST-V2-W12-12D-COV-C-F80-ARITH-01`、`TEST-V2-W12-12D-COV-C-CONST-BUILTINS-01`、`TEST-V2-W12-12D-COV-C-ASM-DATAFLOW-01`、`TEST-V2-W12-12D-COV-PY-AOT-VALID-01`、`TEST-V2-W12-12D-COV-LLVM-EMIT-ABI-01`、`TEST-V2-W12-12D-COV-GO-ABI-LEX-01`、`TEST-V2-W12-12D-COV-C-EXPR-GLOBAL-EXT-01`、`TEST-V2-W12-12D-COV-PY-AOT-ERRORS-02`、`TEST-V2-W12-12D-COV-C-BACKEND-EDGE-01`、`TEST-V2-W12-12D-COV-CPP-RUST-ABI-DEEP-01`、`TEST-V2-W12-12D-COV-IR-SROA-EDGES-01`、`TEST-V2-W12-12D-COV-LLVM-ARCHIVE-ERR-01`、`TEST-V2-W12-12D-COV-C-SEMA-DECL-EXPR-01`。
- **新发现的既有 C 前端 Bug（未在 12D 范围修改，留待后续专题修复）**：对于指定索引后接未加花括号标量序列的嵌套结构体数组初始化（如 `struct Pair ps[2] = { [0] = 1, 2, 3, 4 };`、`struct Outer os[2] = { [0] = (struct Inner){ 5 }, 6 };`），`clang-18` 输出 `1,4,5,6` 且 `init_check.rs:222-259` 放行，但 `local_init.rs` 会静默误编为 `1,3,5,0`，`global_init.rs` 则报错 `E-C-INIT: non-constant scalar value in global initializer`（已在 `TEST-V2-W12-12D-COV-C-EXPR-GLOBAL-EXT-01` 锁定当前 `global_init` 诊断行为）。

### 10.4 全量验证门禁与棘轮核验

| 门禁 | 结果 | 日志 |
|---|---|---|
| 格式（`cargo fmt` + nightly `rustfmt` + `gofmt -l crates plugins scripts` + `bash -n`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12d-fmt.log` |
| Lint（`CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12d-clippy.log` |
| Clean sharded `llvm-cov`（17 pkgs, `121/121` root tests） | **`LH=74,983/80,993 (92.5796%)`**, **`DA=74,490/79,822 (93.3201%)`**, `dup_sf=0`, `dup_da=0`, `pkgs=17/17`, `REPORT_RC=0` | `/tmp/utiny-w12d-cov.log`, `/tmp/utiny-w12d-cov-verify.log` |
| Workspace 分片全量测试（`part1`/`part2`/`part3a`/`part3b`/`part3c`/`part4`/`part5`/`part6a`/`part6b`，`121/121` root tests） | `156` unique suites（`157` runs）/ **`1,244` passed** / `0` failed / `0` ignored / `0` skips（`part6a=3 + part6b=1` 精确不相交，`EXIT=0`） | `/tmp/utiny-w12d-tests.log` (`-part*.log`) |
| Nightly 插件测试（4 disjoint shards） | **`32/32` passed** / `0` failed / `0` ignored / `0` skips / `0` warnings（`part1=29, part2=1 (297.50s), part3=1 (224.04s), part4=1 (516.06s)`, `EXIT=0`） | `/tmp/utiny-w12d-plugin.log` (`-part1..4.log`) |
| 自检（`bash scripts/self-check.sh`） | **`4/4` PASS**（`EXIT=0`） | `/tmp/utiny-w12d-selfcheck.log` |

- **棘轮与卫生核验**：`crates/*/src = 142/150`（`108,964` LOC，max `crates/utiny-driver/src/parallel.rs = 2,391 <= 2,400`）、`plugins/*/src = 10`（`9,563` LOC，max `plugins/rustc_codegen_utiny/src/intrinsics/mod.rs = 1,672 <= 1,800`）、`inst.rs = 33/35`、相对 `2f3d8ad` 零保护文件 diff（`Cargo.toml`/`Cargo.lock`/`plugins/rustc_codegen_utiny/Cargo.toml`/`crates/utiny-ir/src/ssa/inst.rs`）、非测试 `use super::*; = 0`、`*_fn.rs = 0`、仓内零 `*.profraw`/`lcov.info`、`target/llvm-cov-target` 已删除、`rustup default = stable-x86_64-unknown-linux-gnu`。注：`cargo test` 期间发现此前 `llvm-cov` 遗留的带插桩 `target/debug/utiny`，已通过 `cargo clean -p utiny-cli` + 重建干净二进制清除全部 `__llvm_profile*` 符号及 `.profraw`（后续 `PROFRAW_COUNT=0`）。

---

## 11. Track 12E 实测记录与 Wave 12 收口总结（2027-01-02）

- **状态声明**：Wave 12 全部五轨（`12A/12A-fix → 12B/12B-fix → 12C → 12D → 12E`）与全量门禁已执行完毕；当前仍位于分支 `feat/v2-wave12`（**未合入 `main`**），待全分支独立只读终审（`0 P0 / 0 P1`）与用户签核后方可合入 `main`。
- **代码变更统计（相对 `8ae7fa7`）**：`7` 个中端 Pass 文件（`crates/utiny-ir/src/ssa/passes/{const_prop,cse,dce,inline,inst_combine,mem_opt,mod}.rs`，`+471 / -244` 行，`+0` 新 `src/` 文件）+ 新增集成测试 `tests/v2_w12_track12e_perf.rs`。

### 11.1 零行为变更编译期优化

1. **`crates/utiny-ir/src/ssa/passes/inline.rs`（惰性 `callee_plans`）**：将原模块级全量预计算 `compute_callee_plan` 循环替换为 `enum PlanSlot { Uncomputed, Ineligible, Eligible(CalleePlan) }`，经 `get_or_compute_callee_plan` 仅对可达调用方实际 `Inst::Call` 引用到的非自身 callee 按需计算；某调用方被内联改写（`compact_function`）后仅置回 `PlanSlot::Uncomputed` 惰性失效，避免无后继调用方时的重复计算。
2. **`crates/utiny-ir/src/ssa/passes/{mod,const_prop,inst_combine,cse,dce,mem_opt}.rs`（惰性分配与复用 Scratch 缓冲区）**：
   - `mod.rs`：`ValueMap<T>` 新增 `new()`（零堆分配）、`Default`、`clear()`（`count != 0` 时仅置 `len = 0` 保留容量，零 memset）、`clear_for_len(len)`（按需 `reserve` 无预清零）；`with_capacity(len)` 改为 `Vec::with_capacity(len)` 惰性容量分配；`ValueSet` 新增 `new()`、`Default`、`clear()`、`copy_from(&other)`（空集零拷贝/零分配），并补单元断言。
   - 各 Pass 在 `run_on_module_with_cfg` / `run_on_module` 栈局部复用 scratch 结构体（零 `Mutex`、零跨运行状态）：`ConstPropScratch`、`InstCombineScratch`（`pending_inserts.drain(..).rev()` 保容量）、`CseScratch`、`DceScratch`（`def_site.clear_for_len` + 复用逐块 `live` 行）、`MemOptScratch`（消除 9 个稠密向量 `consts`/`allocas`/`derived_from`/`root_memo`/`root_map`/`escaping`/`non_escaping`/`ptr_memo`/`subst` 及逐块 `killed`/`dead_allocas_at_exit` 的重复分配与清零）。

### 11.2 隔离 Release `-O2 --full` 基准对比与 SHA256 逐字节等价证明

- **日志证据**：
  - BEFORE（`8ae7fa7`）：`/tmp/utiny-w12e-bench-before.log`（`EXIT=0`，`loadavg_before=2.14 1.36 2.37`，`loadavg_after=1.18 1.29 2.19`）
  - AFTER Run 1：`/tmp/utiny-w12e-bench-after-run1.log`（`EXIT=0`，`loadavg_before=3.06 1.70 2.06` 紧随 release 构建，`loadavg_after=1.27 1.50 1.93`）
  - AFTER Run 2（正式记录）：`/tmp/utiny-w12e-bench.log`（`EXIT=0`，`loadavg_before=1.20 1.48 1.92`，`loadavg_after=1.10 1.36 1.81`；注：`w=1` 期间 `fs/proc/cpuinfo.c` 与 `fs/proc_namespace.c` 分别出现 `1.35s→2.09s` 与 `1.40s→2.17s` 的宿主机抖动峰，故下表同时诚实列示 Run 1 与 Run 2）

| 基准目标 | BEFORE (`8ae7fa7`) | AFTER Run 1 | AFTER Run 2 | Run 2 vs BEFORE | vs Wave 11E | vs Wave 5B | 产物体积与 SHA256 |
|---|---:|---:|---:|---:|---:|---:|---|
| `Linux v6.6.70` 24-TU (`w=1`) | `33.749s` (`sum=33.654s`) | **`32.280s`** (`-4.35%`) | `33.903s` (`sum=33.725s`) | `+0.154s` (`+0.46%`, `0.995x`) | `+1.187s` (`+3.63%`, vs `32.716s`；Run 1 **`-1.33%`**) | **`1.545x`** (Run 1 **`1.623x`** vs `52.394s`) | `182,760 B` (`353edadf354bb748...`) |
| `Linux v6.6.70` 24-TU (`w=4`) | `8.915s` (`sum=33.790s`) | `9.025s` (`+1.23%`) | **`8.433s`** (`sum=32.140s`) | **`-0.482s` (`-5.41%`, `1.057x`)** | **`-0.893s` (`-9.58%`, `1.106x` vs `9.326s`)** | **`1.607x`** (vs `13.555s`) | `182,760 B` (`w=1==w=4`, `24/24`) |
| `sqlite3.c` | `37.670s` | `41.122s` (`+9.16%`) | `38.596s` | `+0.926s` (`+2.46%`, `0.976x`) | `+0.059s` (`+0.15%`, vs `38.537s`) | — | `1,572,288 B` (`9257e9e31e6b9d79...`) |
| `zstd_compress.c` | `2.561s` | `2.771s` (`+8.20%`) | **`2.483s`** | **`-0.078s` (`-3.05%`, `1.031x`)** | `+0.018s` (`+0.73%`, vs `2.465s`) | — | `107,512 B` (`27cd391e3f13c32f...`) |
| `lua lvm.c` | `1.518s` | `1.441s` (`-5.07%`) | **`1.433s`** | **`-0.085s` (`-5.60%`, `1.059x`)** | `+0.050s` (`+3.62%`, vs `1.383s`) | — | `47,952 B` (`ccbf9d11542789a7...`) |
| `quickjs.c` (x86_64) | `29.170s` | `29.123s` (`-0.16%`) | **`27.242s`** | **`-1.928s` (`-6.61%`, `1.071x`)** | — | — | `1,391,752 B` (`dca758e900b94def...`) |
| `quickjs.c` (ARM64) | `28.517s` | `27.469s` (`-3.68%`) | **`27.197s`** | **`-1.320s` (`-4.63%`, `1.049x`)** | — | — | `1,242,168 B` (`e0d1354f4d211f7d...`) |

- **逐字节等价证明**：
  - `Linux v6.6.70` 24-TU：`w=1 == w=4` `24/24` 完全一致（`combined_sha256=353edadf354bb74809dd022da5803176de001c4c45c17d27d90be4985aa7a27d`）；`diff -u /tmp/utiny-w12e-before-linux.sha256 /tmp/utiny-w12e-linux.sha256` 无差异（`LINUX_24_SHA_DIFF=NONE`）。
  - 单 TU 5 项（含 Track 12A Fix 1 `%__utiny_abi_*` 字分块布局覆盖下的 `quickjs-x86_64.o` 与 `quickjs-arm64.o`）：`diff -u /tmp/utiny-w12e-before-single.sha256 /tmp/utiny-w12e-single.sha256` 无差异（`SINGLE_5_SHA_DIFF=NONE`）：
    - `9257e9e31e6b9d790eb343bf9446e65f4d0ff3e5d0c904a0cad2d9fd93532520  sqlite3.o`
    - `27cd391e3f13c32f85bfa47401c8a3cb37c6be5bd25115e3421ca57034454351  zstd_compress.o`
    - `ccbf9d11542789a7159af048fbb95ef86af6903accd073d563e4f3e870ec9ed4  lvm.o`
    - `dca758e900b94def134debd40711c1c67b0f354d20d4f4327e7ee466e933f1f9  quickjs-x86_64.o`
    - `e0d1354f4d211f7d2834b83f4fc50f54e0b66083371813b33381cefca02b18db  quickjs-arm64.o`

### 11.3 `TEST-V2-W12-12E-PERF-01` 确定性与零 `#include` 复用测试

- 文件：`tests/v2_w12_track12e_perf.rs`（`part3b` 中 `2.38s` `ok`，`0 SKIP`，`/tmp/utiny-w12e-tests-part3b.log:234-236`）。
- 覆盖 3-TU C 工程（`a.c -> a.h` 含未调用静态函数 `unused_internal_helper` 与嵌套宏拼接/字符串化，`b.c -> b.h` 含跨块转发与死存储，`main.c` 断言含 **0 条 `#include`**）：
  - 在 `-O0` 与 `-O2` 各自验证全部 5 种构建模式（`--full --jobs 1` 两次、增量 `--jobs 1`、`--full --jobs 4`、增量 `--jobs 4`）`.o` 逐字节相等、排序后完整 JSON stderr 诊断相等（零丢失 `W-UNUSED-PARAM`/`W-C11-IMPLICIT-NARROWING` 及 `in expansion of macro` 溯源），且 `assert_ne!(bytes_o0, bytes_o2)`。
  - 在复用 `Session` 的 `-O2` 可执行构建下验证：冷构建 `hits=0/misses=3`（`stdout="w12e=510\n"`, `rc=126`）→ 热构建 `hits=3/misses=0` → 仅修改 `b.h`（`B_ADDEND 1→2`）→ **`hits=2/misses=1`**（`a.c` 与零 `#include` 的 `main.c` 均为 `session_hit`，仅 `b.c` 为 `new_key`，`stdout="w12e=508\n"`, `rc=124`）。

### 11.4 `AC-W12-01..10` 达成核对

| ID | 状态 | 证据锚点 |
|---|---|---|
| `AC-W12-01` | ✅ PASS | Track 12A（`947f839`）：`crates/*/src = 142/150`（`-4 + 4`），max `parallel.rs = 2,391 <= 2,400`，`use super::*; = 0`，`*_fn.rs = 0` |
| `AC-W12-02` | ✅ PASS | Track 12A/12A-fix（`947f839`/`e81a814`）：7 项 TDD 修复 + 零长数组防死循环与 `linker_used_symbols` 重命名闭环 |
| `AC-W12-03` | ✅ PASS | Track 12B/12B-fix（`f96959f`/`09d6125`）：`GlobalDcePass`、Jump Threading、边敏感 `ConstProp` 及 P0 支配/P1 asm token 修复，`inst.rs = 33/35` |
| `AC-W12-04` | ✅ PASS | Track 12B（`f96959f`）：增强型 `InstCombinePass` 与 `InlinePass` `128 B` 上限/逃逸守卫 |
| `AC-W12-05` | ✅ PASS | Track 12C（`e97ae5c`）及 12E 复跑：Stage-2 自举 7 核心 crate（`72,192` LOC）+ `utiny-db`/`salsa-0.28.2` 全绿 `BYTE_IDENTICAL`（`/tmp/utiny-w12e-plugin.log` **`32/32 PASS`**） |
| `AC-W12-06` | ✅ PASS | Track 12C（`e97ae5c`）及 12E 复跑：`tinycc`/`libpng` 4 路 `BYTE_IDENTICAL` + `/tmp/utiny-w12e-corpus.log` **`15/15 PASS`** |
| `AC-W12-07` | ✅ PASS | Track 12C（`e97ae5c`）及 12E 复跑：ARM64 `Linux v6.6.70` `54/54` TUs（`part6b`）与 `UTINY_RUST_CODEGEN_BACKEND` LLVM-18 Cross-LTO（`part6a`）全绿 |
| `AC-W12-08` | ✅ PASS | Track 12D（`8ae7fa7`）及 12E 复跑：6 项 P2 打磨 + 34 项覆盖测试，12E clean `llvm-cov` **`LH=75,124/81,132 (92.5948%)`**、`REPORT_RC=0` |
| `AC-W12-09` | ✅ PASS | Track 12E：惰性 `callee_plans` + 惰性/复用 `ValueMap`/`ValueSet`、`BEFORE==AFTER` 全量 SHA256 一致、`TEST-V2-W12-12E-PERF-01` 通过 |
| `AC-W12-10` | ✅ PASS（已合入 `main`） | 保护文件零 diff、全量终门禁与 `self-check.sh` 均已绿；全分支独立只读终审 `PASS WITH NOTES (0 P0 / 0 P1 / 3 P2)`、文档 P2 已收口、经用户对话框签核并 fast-forward 合入及推送 `origin/main`（保留 `origin/feat/v2-wave12`） |

### 11.5 全量终门禁与干净分片 `llvm-cov` 汇总

| 门禁 | 结果 | 证据日志 |
|---|---|---|
| 格式（`cargo fmt` + nightly `rustfmt` + `gofmt -l crates plugins scripts` + `bash -n`） | `PASS`（`GOFMT_UNFORMATTED=none`, `EXIT=0`） | `/tmp/utiny-w12e-fmt.log` |
| Lint（`CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`） | `PASS`（`EXIT=0`） | `/tmp/utiny-w12e-clippy.log` |
| Workspace 分片全量测试（9 shards：`part1`/`part2`/`part3a`/`part3b`/`part3c`/`part4`/`part5`/`part6a`/`part6b`，`122/122` root tests） | `157` unique suites（`158` runs）/ **`1,245` passed** / `0` failed / `0` ignored / `4` shard-split filtered / `0` skips（`part6a=3 + part6b=1` 精确不相交，`MISSED=[]`, `EXTRA=[]`, `EXIT=0`） | `/tmp/utiny-w12e-tests.log` (`-part*.log`) |
| Nightly 插件测试（4 disjoint shards） | **`32/32` passed** / `0` failed / `0` ignored / `0` warnings / `0` skips（`part1=29`, `part2=1 (367.19s)`, `part3=1 (310.95s)`, `part4=1 (500.11s)`, `EXIT=0`） | `/tmp/utiny-w12e-plugin.log` (`-part1..4.log`) |
| 仓外 C 语料（release `utiny`，15 目标显式传入） | **`15/15` passed** / `0` failed（`EXIT=0`） | `/tmp/utiny-w12e-corpus.log` |
| Clean 9-shard `llvm-cov`（`cargo llvm-cov report --lcov --output-path /tmp/utiny-w12e-lcov.info --fail-under-lines 92.5 -p utiny-compiler -p utiny-base -p utiny-abi -p utiny-db -p utiny-ir -p utiny-frontend-kit -p utiny-frontend-spi -p utiny-frontend-c -p utiny-bridge-cpp -p utiny-bridge-go -p utiny-bridge-kit -p utiny-bridge-python -p utiny-bridge-rust -p utiny-frontends -p utiny-driver -p utiny-cli -p utiny-backend-llvm`） | **`LH=75,124/81,132 (92.5948%)`**、**`DA=74,631/79,961 (93.3343%)`**、`dup_sf=0`、`dup_da=0`、`sf_count=135`、`pkgs_with_sf=16/17`（`utiny-compiler` 纯重导出 0 可执行行）、`REPORT_RC=0`、`EXIT=0` | `/tmp/utiny-w12e-cov.log`, `/tmp/utiny-w12e-lcov.info` |
| 自检（`bash scripts/self-check.sh`） | **`4/4` PASS**（`EXIT=0`，`INSTANCE.md` 编辑后复跑） | `/tmp/utiny-w12e-selfcheck.log` |

- **12E Nightly 自举指标**：`TEST-V2-W11-11C-SELFHOST-01`（`debug=302,959 release=87,396 iso_no_opt=307,976 iso_opt=87,396 delta=220,580 stdout_bytes=1,344`）、`TEST-V2-W12-12C-SELFHOST-SALSA-01`（`debug=299,973 release=79,722 iso_no_opt=283,629 iso_opt=79,722 delta=203,907 stdout_bytes=274`）、`TEST-V2-W12-12C-SELFHOST-STAGE2-01`（`debug=728,826 release=241,042 iso_no_opt=792,205 iso_opt=241,042 delta=551,163 stdout_bytes=295`）。

| Crate（`SF:` 实测 16 个实现包；`utiny-compiler` 为纯 `pub use` 重导出） | `DA_H / DA_T` (`DA%`) | `LH / LF` (`LH%`) |
|---|---:|---:|
| `utiny-abi` | `504 / 508` (`99.21%`) | `500 / 508` (`98.43%`) |
| `utiny-ir` | `9,448 / 9,833` (`96.08%`) | `9,388 / 10,003` (`93.85%`) |
| `utiny-frontend-kit` | `329 / 345` (`95.36%`) | `329 / 348` (`94.54%`) |
| `utiny-bridge-kit` | `802 / 843` (`95.14%`) | `819 / 866` (`94.57%`) |
| `utiny-db` | `394 / 416` (`94.71%`) | `399 / 422` (`94.55%`) |
| `utiny-base` | `1,362 / 1,447` (`94.13%`) | `1,375 / 1,466` (`93.79%`) |
| `utiny-frontend-c` | `29,991 / 32,070` (`93.52%`) | `30,241 / 32,365` (`93.44%`) |
| `utiny-cli` | `880 / 942` (`93.42%`) | `904 / 969` (`93.29%`) |
| `utiny-bridge-python` | `6,213 / 6,691` (`92.86%`) | `6,297 / 6,824` (`92.28%`) |
| `utiny-bridge-cpp` | `4,139 / 4,483` (`92.33%`) | `4,122 / 4,530` (`90.99%`) |
| `utiny-driver` | `7,358 / 7,982` (`92.18%`) | `7,463 / 8,191` (`91.11%`) |
| `utiny-backend-llvm` | `6,760 / 7,335` (`92.16%`) | `6,822 / 7,464` (`91.40%`) |
| `utiny-bridge-go` | `2,984 / 3,259` (`91.56%`) | `2,983 / 3,301` (`90.37%`) |
| `utiny-bridge-rust` | `3,134 / 3,434` (`91.26%`) | `3,147 / 3,500` (`89.91%`) |
| `utiny-frontends` | `73 / 80` (`91.25%`) | `74 / 81` (`91.36%`) |
| `utiny-frontend-spi` | `260 / 293` (`88.74%`) | `261 / 294` (`88.78%`) |

### 11.6 最终棘轮与仓卫生核验

- **保护文件相对 `2f3d8ad` 零 diff**：`Cargo.toml`、`Cargo.lock`（`71/71` 外部 crates，`88` `[[package]]`）、`plugins/rustc_codegen_utiny/Cargo.toml`、`crates/utiny-ir/src/ssa/inst.rs`（`33/35` 变体）。
- **文件数与单文件 LOC 上限**：
  - `crates/*/src = 142/150` `.rs` 文件（`109,191` LOC；Top-5：`parallel.rs = 2,391`、`bridge-cpp/abi.rs = 2,316`、`func_emit.rs = 2,289`、`bridge-cpp/compiler.rs = 2,209`、`sema/decls.rs = 2,103`，均 `<= 2,400`）。
  - `plugins/*/src = 10` `.rs` 文件（`9,563` LOC；Top-3：`intrinsics/mod.rs = 1,672`、`lower/rvalue.rs = 1,459`、`lower/term.rs = 1,363`，均 `<= 1,800`）。
- **卫生与非插桩核验**：非测试 `use super::*; = 0`、`*_fn.rs = 0`、`src/` 探针（`UTINY_PROF`/`UTINY_TRACE`/`Instant::now()`）`= 0`、`target/debug/utiny` 与 `target/release/utiny` 均 `0` 个 `__llvm_profile*` 符号、`target/llvm-cov-target` 已删除、仓内 `*.profraw`/`lcov.info` `= 0`、`rustup default = stable-x86_64-unknown-linux-gnu`、`/tmp/utiny-corpus/{tinycc,libpng,zlib,quickjs}` 均 `dirty=0`。


