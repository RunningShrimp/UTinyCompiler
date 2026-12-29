# SPEC-V2-WAVE6 · UTinyCompiler Wave 6 主计划规格（`6C → 6A → 6B → 6D`）

- **状态**：已批准（用户于 2026-12-29 签核生效；开发分支 `feat/v2-wave6`）
- **基线提交**：`main` @ `b4fcc0666ba6012a9664099a68c513854eb75088`（短 SHA：`b4fcc06`）
- **上游规格**：[SPEC-V2-WAVE5](./SPEC-V2-WAVE5.md)、[SPEC-V2-WAVE4](./SPEC-V2-WAVE4.md)、[SPEC-V2-REBUILD](./SPEC-V2-REBUILD.md)、[SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md)、[constitution.md](./constitution.md)
- **执行原则**：宪法 **C11「每一行代码都是负担」**（subtraction-first）、严格 TDD（R2，红态先于实现）、零虚假标准库/零入库第三方源码、零未经批准的第三方依赖变更（R5）。

## 1. 背景与定量基线（`main @ b4fcc06`，2026-12-29）

Wave 5（`5A / 5D / 5E / 5B / 5C`）已合入 `main @ b4fcc06`，现行实测基线如下：

- **文件与代码规模**：`SRC_FILES = 120 <= 150`；`crates/*/src = 93,968 LOC`；最大单文件 `crates/utiny-backend-llvm/src/emit.rs = 3,947 <= 4,000` LOC。
- **测试与覆盖率**：`132` suites / `1,006` passed / `0` failed / `0` ignored；`rustc_codegen_utiny` nightly 插件 `17/17` passed；`llvm-cov = 86.18%` LH/LF（`59,604/69,161`）、`86.89%` DA（`59,236/68,176`）。
- **IR 与依赖卫生**：`crates/utiny-ir/src/ssa/inst.rs = 33/35`；`Cargo.lock = 71/71` 外部 crates；`use super::*; = 0`；`*_fn.rs = 0`。
- **Wave 5 性能与跨架构参考基准**：
  - `Linux v6.6.70` 24-TU（`--emit obj -O2`）：`52.394s`（`w=1`）/ `13.555s`（`w=4`）。
  - `aarch64-unknown-linux-gnu`：交叉 `.o` + 外部 `aarch64-linux-gnu-gcc` 链接已通过 `qemu-aarch64-static` 双向差分；直接 `utiny build --emit exe --linker aarch64-linux-gnu-gcc --sysroot /usr/aarch64-linux-gnu` 仍受 Debian 链接脚本 `libm.so` 双重 `--sysroot` 前缀阻断。

## 2. R5 硬约束（2026-12-29）

| 约束项 | 范围 | 第三方 `Cargo.lock` 影响 | 状态 |
|---|---|---|---|
| 第三方 `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` | 维持 `71/71` 外部 crates，零新增/变更 | `0` | **硬约束** |
| `inst.rs` 变体上限 | `crates/utiny-ir/src/ssa/inst.rs` 维持 `33/35`，Wave 6 零新增 `Inst` 变体 | `0` | **硬约束** |
| 第三方源码入库 | 零 vendored 3P 源码（外部语料仅存仓外） | `0` | **硬约束** |
| 源文件总数上限 | `SRC_FILES <= 150` | `0` | **硬约束** |

严禁在 git 仓库内遗留 `lcov.info` 或 `.profraw`（统一输出至 `/tmp/utiny-w6*-lcov.info`）。

## 3. 波次路线图与任务分解（`6C → 6A → 6B → 6D`）

### Track 6C：`emit.rs` 领域拆分与 C 预处理/解析二轮提速

- **领域边界拆分**：将 `crates/utiny-backend-llvm/src/emit.rs`（`3,947` LOC）按领域拆分为 `emit/{mod,abi,inst,fmt}.rs`，收紧全工作区最大单文件至 `<= 3,200` LOC，`use super::*; = 0`，`*_fn.rs = 0`。
- **C 预处理/解析二轮算法提速**（`crates/utiny-frontend-c/src/preproc/lexer.rs` 等）：
  - `PpToken.text: Arc<str>` 搭配仅查找用途的 `PpStrInterner`（零迭代顺序依赖，输出严格确定）；
  - 写时复制（CoW）`hide_set: Option<Arc<Vec<Arc<str>>>>`，消除宏展开无冲突 token 的空集合与克隆开销；
  - 基准目标：相对 Wave 5 基线（`Linux v6.6.70` 24-TU `--emit obj -O2`：`52.394s` `w=1` / `13.555s` `w=4`）再获 **`>= 1.4x–2x`** 加速，且产物字节与语义完全等价。

### Track 6A：`utiny-ir` 工业级 SSA 中端（`SROA` + `Mem2Reg` + 批量 `SimplifyCfg`）

- **字段级 `SroaPass`**：对非逃逸的小型扁平标量结构体（`1..=16` 字段）执行标量替换，并支持整结构体零值 `Memset` 与整结构体 `Store` 经 `ExtractValue` 拆解为字段级标量操作。
- **Cytron et al. `Mem2RegPass`**：基于迭代支配边界（Iterated Dominance Frontier），将 entry block 内非逃逸标量 `Alloca` 提升为纯 SSA 寄存器与最小 `Phi` 节点集合。
- **`SimplifyCfgPass` 线性链批量合并**：将线性基本块链合并优化至 `O(N)` 批量处理。
- **`PassManager` 接线**（`crates/utiny-ir/src/ssa/passes/mod.rs`）：接入 `PassManager::for_opt_level(>= 1)`，执行序列为 **`[SimplifyCfg, Sroa, Mem2Reg, ConstProp, Dce]`**；强制执行 `verify_ssa()` 复验；全程维持 `inst.rs` **`33/35`** 零新增 `Inst` 变体。

### Track 6B：`aarch64` 全工具链闭环与仓外 C 语料 ARM64 实跑

- **修复 Debian `libm.so` 双重 `--sysroot` 冲突**（`crates/utiny-backend-llvm/src/toolchain.rs`）：针对 GNU cross-GCC 链接路径修复 `--sysroot` 传递冲突，使直接执行
  `utiny build --target-triple aarch64-unknown-linux-gnu --linker aarch64-linux-gnu-gcc --sysroot /usr/aarch64-linux-gnu --emit exe`
  在 `qemu-aarch64-static` 下端到端通过。
- **仓外 ARM64 语料编译与运行差分**：编译并在 `qemu-aarch64-static` 下运行仓外 **`cJSON`**、**`lz4`**、**`xxHash`** ARM64 二进制，输出与 `aarch64-linux-gnu-gcc` **`BYTE_IDENTICAL`**。

### Track 6D：多语言重型基准（Rust `serde` + `anyhow` 全模式与 Go 多包混合验证）

- **`plugins/rustc_codegen_utiny`**：编译并运行仓外 **`serde 1.0.230`（含 `serde_derive` proc-macro）+ `anyhow 1.0.105`**，同时覆盖 **`debug`** 与 **`--release`**（实测 `-O2` + `SROA`/`Mem2Reg` 路径），运行输出与 stock `rustc +nightly-2026-12-28` **`BYTE_IDENTICAL`**。
- **`utiny-bridge-go`**：完成真实多包 `go/parser` + `go/types` 工具及与 C11 混合链接/执行的端到端验证。

## 4. EARS 验收准则（`AC-W6-01..07`）

| ID | 归属 | EARS 准则 | 对应测试 ID / 证据 |
|---|---|---|---|
| `AC-W6-01` | 6C | WHEN 将 `crates/utiny-backend-llvm/src/emit.rs` 拆分为 `emit/{mod,abi,inst,fmt}.rs`, THEN 全工作区最大单文件 SHALL `<= 3,200` LOC，`use super::*; = 0`，`*_fn.rs = 0`，且 `SRC_FILES <= 150`。 | `TEST-V2-W6-6C-*` + `wc -l` / 布局检查 |
| `AC-W6-02` | 6C | WHEN 启用 `PpToken.text: Arc<str>` + lookup-only `PpStrInterner` + CoW `hide_set: Option<Arc<Vec<Arc<str>>>>`, THEN `Linux v6.6.70` 24-TU SHALL 相对 `52.394s`/`13.555s` 再提速 `>= 1.4x–2x` 且产物等价。 | `TEST-V2-W6-6C-*` + 基准报告 |
| `AC-W6-03` | 6A | WHEN 对非逃逸扁平标量结构体（`1..=16` 字段，含全结构体零 `Memset` 与整结构体 `Store`/`ExtractValue`）运行 `SroaPass`, THEN SHALL 拆解为标量槽位且经 `verify_ssa()` 复验通过、语义等价。 | `TEST-V2-W6-SROA-*` |
| `AC-W6-04` | 6A | WHEN 在 `PassManager::for_opt_level(>= 1)` 按 `[SimplifyCfg, Sroa, Mem2Reg, ConstProp, Dce]` 运行 Cytron et al. IDF `Mem2RegPass` 与 `O(N)` 批量线性链合并 `SimplifyCfgPass`, THEN entry block 非逃逸标量 alloca SHALL 提升为 SSA 寄存器 + 最小 `Phi`，强制通过 `verify_ssa()` 且 `inst.rs` 维持 `33/35`。 | `TEST-V2-W6-MEM2REG-*`、`TEST-V2-W6-CFG-*` |
| `AC-W6-05` | 6B | WHEN 修复 `toolchain.rs` Debian `libm.so` 双重 `--sysroot` 冲突并运行 `utiny build --target-triple aarch64-unknown-linux-gnu --linker aarch64-linux-gnu-gcc --sysroot /usr/aarch64-linux-gnu --emit exe`, THEN 命令 SHALL 成功生成可执行文件，且仓外 `cJSON`/`lz4`/`xxHash` 在 `qemu-aarch64-static` 下与 `aarch64-linux-gnu-gcc` `BYTE_IDENTICAL`。 | `TEST-V2-W6-ARM64-*` |
| `AC-W6-06` | 6D | WHEN 使用 `plugins/rustc_codegen_utiny` 在 `debug` 与 `--release`（`-O2` + `SROA`/`Mem2Reg`）模式下编译运行仓外 `serde 1.0.230`（含 `serde_derive` proc-macro）+ `anyhow 1.0.105`, THEN 输出 SHALL 与 stock `rustc +nightly-2026-12-28` `BYTE_IDENTICAL`。 | `TEST-V2-W6-RUSTCG-*` |
| `AC-W6-07` | 6D | WHEN 使用 `utiny-bridge-go` 编译并运行真实多包 `go/parser` + `go/types` 工具并与 C11 混编验证, THEN 端到端构建与运行 SHALL 全部通过且第三方 `Cargo.lock` 维持 `71/71` 零变更。 | `TEST-V2-W6-GO-*` |

## 5. 稳定测试 ID 登记（`TEST-V2-W6-*`）

- `TEST-V2-W6-6C-*`：`emit/{mod,abi,inst,fmt}.rs` 拆分回归与 `PpToken`/`PpStrInterner`/CoW `hide_set` 等价性及性能回归测试
- `TEST-V2-W6-SROA-*`：`SroaPass` 字段级标量替换、零值 `Memset` 拆解与整结构体 `Store`/`ExtractValue` 拆解测试
- `TEST-V2-W6-MEM2REG-*`：Cytron et al. 迭代支配边界 `Mem2RegPass`、`Phi` 最小化与逃逸排除测试
- `TEST-V2-W6-CFG-*`：`SimplifyCfgPass` `O(N)` 批量线性链合并与 `PassManager::for_opt_level(>= 1)` 序列测试
- `TEST-V2-W6-ARM64-*`：GNU cross-GCC `--sysroot` 直出 `--emit exe` 及仓外 `cJSON`/`lz4`/`xxHash` `qemu-aarch64-static` 差分测试
- `TEST-V2-W6-RUSTCG-*`：`plugins/rustc_codegen_utiny` `serde 1.0.230`（`serde_derive`）+ `anyhow 1.0.105` `debug`/`--release` 差分测试
- `TEST-V2-W6-GO-*`：`utiny-bridge-go` 真实多包 `go/parser` + `go/types` 工具与 C11 混编验证测试

## 6. 各 Track 出口门禁（Exit Gates）

每一 Track（`6C / 6A / 6B / 6D`）收口前均须逐项通过并留存真实命令输出：

1. **严格 TDD**：新增行为具备先红后绿的 `TEST-V2-W6-*` 记录。
2. **格式**：`cargo fmt --all -- --check`
3. **Lint**：`CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`
4. **全量测试**：`CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`
5. **覆盖率**：`cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w6*-lcov.info --fail-under-lines 80`（产物写 `/tmp`，仓内零残留）。
6. **自检**：`bash scripts/self-check.sh`
7. **独立只读终审**：达成 `0 P0 / 0 P1` 后方可进入下一 Track 或合入 `main`。

## 7. Track 6C 实测记录（2026-12-29）

### 7.1 `emit.rs` 领域拆分（`AC-W6-01` 达成）

`crates/utiny-backend-llvm/src/emit.rs`（`3,947` LOC）已拆分为 `crates/utiny-backend-llvm/src/emit/` 目录模块（显式导入，`use super::*; = 0`，`*_fn.rs = 0`）：

| 文件 | LOC（`cargo fmt` 后） |
|---|---:|
| `crates/utiny-backend-llvm/src/emit/mod.rs` | `641` |
| `crates/utiny-backend-llvm/src/emit/abi.rs` | `1,079` |
| `crates/utiny-backend-llvm/src/emit/inst.rs` | `1,999` |
| `crates/utiny-backend-llvm/src/emit/fmt.rs` | `300` |
| 合计（`emit/`） | `4,019` |

- 全工作区 `SRC_FILES`：`120 → 123`（`<= 150`）。
- 全工作区最大单文件：`crates/utiny-frontend-c/src/c_v2/parser.rs` = `3,167` LOC（`<= 3,200`）；`crates/*/src` 合计 `94,717` LOC。

### 7.2 预处理/解析与目录缓存提速 BEFORE vs AFTER（`AC-W6-02` 如实评估）

实现内容（零新增 `Cargo.lock` 依赖、零 `HashSet`/`HashMap` 迭代顺序依赖）：
- `PpToken.text: Arc<str>` + 仅查找 `PpStrInterner`（预置 ASCII 单字节直查表 + 常见关键字/标点）+ 切片零分配词法扫描；
- CoW `PpToken.hide_set: Option<Arc<Vec<Arc<str>>>>`；
- `macro_expand.rs`：确定性 `MacroBuildHasher`、预计算 `single_hide`（`MacroDef` 公开结构不变）、`expand_tokens_into`、空宏体与单 token 对象宏快路径、`call_loc_arc`/`cached_def_origin` 溯源缓存；
- `c_v2/mod.rs` & `c_v2/parser.rs`：`CToken.raw: Arc<str>`、惰性 `CToken::span()`、`build_line_map` 阶段使用 `&str` 键；
- `utiny-driver/src/workspace/capture.rs`：`dir_cache: &mut BTreeMap<String, bool>` 缓存父目录 `canonicalize` 归属检查（保留叶子 `symlink_metadata` 拒绝符号链接）。

回归测试：`crates/utiny-frontend-c/tests/preproc_v3.rs::test_v2_w6_6c_01_interner_and_cow_hide_set`（`TEST-V2-W6-6C-01`，TDD 先红后绿）。

| 基准项 | Wave 5B 空闲基线（`/tmp/utiny-w5b-bench.log`） | `ddac282`（`/tmp/utiny-w6c-bench.log`） | Track 6C AFTER（空闲，`2026-12-29T13:45:29Z`） | 空闲对比加速比 |
|---|---:|---:|---:|---|
| `Linux v6.6.70` 24-TU `--emit obj -O2` `w=1`（`183,248 B`，`24/24`） | `52.394s`（`sum=51.495s`） | `59.895s`\* | `41.946s`（`sum=41.830s`） | **`1.25x`**（`-10.448s` / `-19.9%`） |
| `Linux v6.6.70` 24-TU `--emit obj -O2` `w=4`（`183,248 B`，`24/24`） | `13.555s`（`sum=51.668s`） | `16.157s`\* | `11.078s`（`sum=42.647s`） | **`1.22x`**（`-2.477s` / `-18.3%`） |
| `musl v1.2.5` per-TU `N=250` `--emit obj -O0` `w=4`（`483,752 B`，`250/250`） | `5.495s`（`sum=21.651s`） | `5.984s`（`sum=23.629s`） | `5.790s`（`sum=22.892s`） | `1.03x` vs `ddac282`（`+5.37%` vs w5b，受进程启动主导） |
| `musl v1.2.5` clean-merge 单清单 `N=250` `-O0` `j=1`（`367,400 B`，`rc=0`） | N/A（清单不同） | `3.724s`（`tu_s=67.13`） | `3.238s`（`tu_s=77.21`） | **`1.15x`** vs `ddac282` |
| `musl v1.2.5` clean-merge 单清单 `N=250` `-O0` `j=4`（`367,400 B`，`rc=0`） | N/A（清单不同） | `1.697s`（`tu_s=147.29`） | `1.548s`（`tu_s=161.47`） | **`1.10x`** vs `ddac282` |

\* 注：`ddac282` 的 `BEFORE` Linux 运行（`13:26:26Z`）与 `cargo test -p utiny-backend-llvm` 发生 CPU 并发重叠（导致 `kernel/sysctl.c` 尖峰至 `8.81s`，而空闲 Wave 5B 为 `4.66s`），故上表统一采用 Wave 5B 空闲基线计算真实加速比；`musl` 两组 `BEFORE` 未受重叠影响。

关键单 TU 对比（`Linux v6.6.70` `--emit obj -O2` `w=1`，空闲 Wave 5B vs AFTER）：
- `kernel/sysctl.c`：`4.66s → 4.18s`（`31,512 B`）
- `init/calibrate.c`：`1.03s → 0.82s`（`6,512 B`）
- `init/initramfs.c`：`2.67s → 2.14s`（`23,960 B`）
- `init/do_mounts_initrd.c`：`2.93s → 2.26s`（`4,768 B`）

`kernel/sysctl.c` 临时分阶段探针（最终代码已全部移除）及 `strace -c`：
- 总耗时（探针空闲单测）：`4.712s → 3.889s`（Pass 2；Pass 3 另加 `single_hide` 与单 token 对象宏快路径后见上表最终无探针基准）；
- `pp`：`1,675.6ms → 1,347.3ms`（`expand` `1,431.4ms → 920.9ms`，`-35.6%`；`lex` `5.4ms → 3.6ms`）；
- `parse_total`：`988.6ms → 749.6ms`（`convert` `380.9ms → 229.1ms`，`-39.9%`；`rd_parse` `490.5ms → 454.5ms`）；
- `sema`：`326.3ms → 319.3ms`；`lower`：`138.2ms → 135.8ms`；
- `strace -c`：`38,814` calls / `16,711` errors / `1.041s` → `31,909` calls / `10,434` errors / `0.738s`（`-29.1%` 系统调用时间）。

仓外原生语料验收（`/tmp/utiny-w6c-corpus.log`）：
- `UTINY_BIN="$(pwd)/target/release/utiny" bash scripts/acceptance/v2-native-corpus.sh cjson lz4 xxhash expat` → **`passed=4 failed=0`**。

**`AC-W6-02` 如实判定**：Linux 24-TU 空闲到空闲实测提速 **`1.25x`（`w=1`）/ `1.22x`（`w=4`）**，产物 24/24 `ELF64 REL x86-64` 且字节数严格一致（`183,248 B`），但**未达到 `>= 1.4x–2x` 预期目标**。原因是预处理/转换已大幅压缩后，剩余 `41.946s` 主要消耗在非预处理阶段（`sema`、`lower`、`drop`、`verify`/`opt`/`emit` 与下游 `clang -O2`）。

## 8. Track 6A 实测记录（2026-12-29）

### 8.1 实现与规模指标（`AC-W6-03`、`AC-W6-04`）

新增/更新 `crates/utiny-ir/src/ssa/passes/`（零新增 `Inst` 变体，维持 `inst.rs` **`33/35`**；`use super::*; = 0`；`*_fn.rs = 0`）：

| 文件 | LOC | `llvm-cov` LH/LF | `llvm-cov` DA |
|---|---:|---:|---:|
| `crates/utiny-ir/src/ssa/passes/sroa.rs` | `475` | `305/330`（`92.42%`） | `300/325`（`92.31%`） |
| `crates/utiny-ir/src/ssa/passes/mem2reg.rs` | `389` | `243/268`（`90.67%`） | `240/265`（`90.57%`） |
| `crates/utiny-ir/src/ssa/passes/simplify_cfg.rs` | `236` | `160/167`（`95.81%`） | `158/165`（`95.76%`） |
| `crates/utiny-ir/src/ssa/passes/mod.rs` | `301` | `178/183`（`97.27%`） | `176/181`（`97.24%`） |

- `PassManager::for_opt_level(>= 1)` 固定顺序：**`[SimplifyCfgPass, SroaPass, Mem2RegPass, ConstPropPass, DcePass]`**（`max_rounds = 4`，`opt_level == 0` 为空管线）。
- 全工作区 `SRC_FILES`：`123 → 125`（`<= 150`）；`crates/*/src` 合计 **`95,730` LOC**；最大单文件 `crates/utiny-frontend-c/src/c_v2/parser.rs` = **`3,167` LOC**（`<= 3,200`）。
- 实测说明：`SroaPass` 按规格严格匹配 `base_ty == struct_ty` 的 `[Field(i)]` / `[Elem(0), Field(i)]` GEP、整结构体 `Store`（`ExtractValue` 拆解）与整结构体零值 `Memset`；C11 前端对 `pt.x` / `pt.y` 发射直接首字段指针与 `getelementptr i8, ptr %v, i64 offset`，因此在 `TEST-V2-W6-OPT-E2E-01` 的 `compute_promoted` 中 5/6 局部标量 alloca 由 `Mem2RegPass` 直接提升（保留 `%Point`），`-O2` 消除 `dead_marker` 调用且产物与 `-O0` 字节一致。

### 8.2 严格 TDD、门禁与实测语料验收（2026-12-29）

- **TDD 红态**：`ssa_passes`（`EXIT_IR=101`：`test_v2_w6_mem2reg_01`、`test_v2_w6_sroa_01` 失败，安全拒绝与 200 块线性链通过）；`v2_w6_track6a`（`EXIT_E2E=101`：`dead_marker` 未消除）。
- **TDD 绿态**：`utiny-ir --test ssa_passes` **`9/9 PASS`**（`0.01s`）；`--test v2_w6_track6a` **`1/1 PASS`**（`2.39s`，含 `--sanitize=undefined -O2`、指针双关与 `volatile` 安全验证）。
- **格式与 Lint**：`cargo fmt --all -- --check` 通过；`CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` 通过（`/tmp/utiny-w6a-clippy.log`）。
- **全量测试**：`133` suites / **`1,014` passed** / `0` failed / `0` ignored（`/tmp/utiny-w6a-tests.log`）。
- **Nightly 插件**：`plugins/rustc_codegen_utiny`（`+nightly-2026-12-28`）**`17/17 PASS`**（`8.55s`，`/tmp/utiny-w6a-plugin.log`）。
- **Linux v6.6.70 24-TU（release `utiny`，`--emit obj -O2`，`w=4`）**：**`24/24 PASS`**（`wall=12.171s`，`sum=46.190s`，`183,224 B`，全部 `ELF64 REL x86-64`，`/tmp/utiny-w6a-linux.log`；相对 6C 的 `183,248 B` 变化证明优化管线在内核 TU 上生效）。
- **仓外 C 语料**：`scripts/acceptance/v2-native-corpus.sh cjson lz4 xxhash expat` → **`passed=4 failed=0`**（`/tmp/utiny-w6a-corpus.log`）。
- **覆盖率**：`/tmp/utiny-w6a-lcov.info`（`target/llvm-cov-target` 已清理，仓内零残留）→ **`LH/LF = 60,790/70,429 (86.31%)`**、**`DA = 60,413/69,435 (87.01%)`**（相对 6C `86.18%` / `86.89%` 上升）。
- **自检**：`bash scripts/self-check.sh` → **`4/4 PASS`**（`/tmp/utiny-w6a-selfcheck.log`）。
- **硬约束棘轮**：`Cargo.toml`/`Cargo.lock`/`crates/utiny-ir/src/ssa/inst.rs`/`plugins/rustc_codegen_utiny/Cargo.toml` 相对 `main` 零修改；`rustup default` 维持 `stable 1.100.0`。
