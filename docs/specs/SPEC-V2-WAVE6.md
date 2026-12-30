# SPEC-V2-WAVE6 · UTinyCompiler Wave 6 主计划规格（`6C → 6A → 6B → 6D`）

- **状态**：已批准并合入 `main`（2026-12-29；Wave 6 四轨 `6C/6A/6B/6D` 与 P2 收口通过 `0 P0 / 0 P1` 独立终审，紧随本提交 fast-forward 合入 `main`）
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
- **覆盖率**：`/tmp/utiny-w6a-lcov.info`（`target/llvm-cov-target` 已清理，仓内零残留）→ **`LH/LF = 60,790/70,429 (86.31%)`**、**`DA = 60,413/69,435 (87.01%)`**（相对 Wave 5 基线 `86.18%` / `86.89%`、Track 6C-fix `86.24%` / `86.94%` 上升）。
- **自检**：`bash scripts/self-check.sh` → **`4/4 PASS`**（`/tmp/utiny-w6a-selfcheck.log`）。
- **硬约束棘轮**：`Cargo.toml`/`Cargo.lock`/`crates/utiny-ir/src/ssa/inst.rs`/`plugins/rustc_codegen_utiny/Cargo.toml` 相对 `main` 零修改；`rustup default` 维持 `stable 1.100.0`。

## 9. Track 6B 实测记录（2026-12-29）

### 9.1 修复内容（`AC-W6-05` 达成）

1. **Debian/Ubuntu GNU cross-GCC 双重 `--sysroot` 链接脚本冲突**（`crates/utiny-backend-llvm/src/toolchain.rs`）：
   - 新增私有辅助函数 `sysroot_has_self_prefixed_ld_script(sysroot: &Path) -> bool`（辅以 `strip_ld_block_comments` 与 `contains_prefixed_token`）：要求 `sysroot.is_absolute()` 且非根（`sysroot.parent().is_some()` 且 `canonicalize` 后 `canon.parent().is_some()`），构建 1–2 个规范化前缀，仅检查 `lib/libm.so`、`lib/libc.so`、`usr/lib/libm.so`、`usr/lib/libc.so` 中 `0 < len <= 4096` 的非 ELF UTF-8 链接脚本；先剥离 GNU `ld` `/* ... */` 块注释，再扫描 `GROUP`/`INPUT` 且要求匹配前缀位于词法边界（文本起点、ASCII 空白、`(`、`,`、`;` 或 `"`）。
   - `HostToolchain::push_target_and_sysroot(&self, args: &mut Vec<OsString>, is_clang: bool, for_link: bool)`：`compile_ir_to_object` 传 `for_link = false`（保持 `--sysroot=...`），`link_shared_inputs` / `link_executable_inputs` 传 `for_link = true`，仅在 `for_link && !is_clang && sysroot_has_self_prefixed_ld_script(sysroot)` 时省略 `--sysroot=...`。
2. **仓外 ARM64 C 语料实跑暴露的 3 个 C11/ARM64 前端真缺陷（含 6B-fix P1-1 闭环修复，零 `inst.rs` / 依赖变更）**：
   - `crates/utiny-frontend-c/src/preproc/predefined.rs`：移除尚未实现的 `#define __ARM_NEON 1`，避免 `xxhash.h:3429` 在 `-DXXH_VECTOR=0` 下仍强制包含 `arm_neon.h`（触发 `__builtin_neon_*` / `float16x4_t` 解析失败）。
   - `crates/utiny-frontend-c/src/c_v2/types.rs`、`parser.rs`、`sema/mod.rs`、`sema/decls.rs`、`sema/exprs.rs`、`lower/mod.rs`：在 `target.arch == "aarch64"` 下预置 glibc 2.39+ `bits/math-vector.h` 在 `__GNUC__ >= 10` 分支直接引用的 5 个内置类型（`__Float32x4_t`、`__Float64x2_t`、`__SVFloat32_t`、`__SVFloat64_t`、`__SVBool_t`），**使用独立不完整类型变体 `CTypeKind::OpaqueBuiltin(String)`**（不再别名 `CTypeArena::INT128`）：`sizeof`/`alignof` 返回 `None`，`is_complete`/`is_int`/`is_signed_int`/`is_float`/`is_arithmetic`/`is_ptr`/`is_scalar` 返回 `false`（`int_rank` / `int_bit_width` 返回 `0`）；仅允许 `typedef` 与未使用/未引用的外部函数原型声明（`lower/mod.rs` 跳过未引用的 `pf.def.is_none()` 原型）；对 `sizeof`/`_Alignof`、局部变量/全局变量（非 `extern`）、结构体/联合体字段、数组元素、函数定义、值调用、强制转换、比较、算术、自增减与复合赋值一律发出 `E-C-TYPE` / `E-TYPE-STRUCT-FIELD` 拒绝，`lower_type` 遇残留引用直接报 `E-C-TYPE` fail-closed（绝不发射 `i128` 或 panic）。
   - `crates/utiny-frontend-c/src/adapters.rs`：新增 `tokens_from_file` 与 `is_sibling_fully_inlined`，仅当包含方复现被包含 `.c` 的完整预处理 token 流与 `included_files`（或被包含 `.c` 独立预处理报错）时才将其跳过，修复 `lz4hc.c`（`#define LZ4_COMMONDEFS_ONLY; #include "lz4.c"`）导致 `lib/lz4.c` 被误跳过、`LZ4_compressBound` 缺失的链接错误。

| 文件 | `llvm-cov` LH/LF | `llvm-cov` DA |
|---|---:|---:|
| `crates/utiny-backend-llvm/src/toolchain.rs` | `2,038/2,359`（`86.39%`） | `2,025/2,314`（`87.51%`） |
| `crates/utiny-frontend-c/src/adapters.rs` | `1,193/1,268`（`94.09%`） | `1,177/1,249`（`94.24%`） |
| `crates/utiny-frontend-c/src/preproc/predefined.rs` | `450/453`（`99.34%`） | `450/453`（`99.34%`） |
| `crates/utiny-frontend-c/src/c_v2/parser.rs` | `2,127/2,355`（`90.32%`） | `2,113/2,339`（`90.34%`） |
| `crates/utiny-frontend-c/src/c_v2/types.rs` | `736/790`（`93.16%`） | `729/782`（`93.22%`） |
| `crates/utiny-frontend-c/src/c_v2/sema/mod.rs` | `417/448`（`93.08%`） | `416/446`（`93.27%`） |
| `crates/utiny-frontend-c/src/c_v2/sema/decls.rs` | `1,841/2,147`（`85.75%`） | `1,832/2,133`（`85.89%`） |
| `crates/utiny-frontend-c/src/c_v2/sema/exprs.rs` | `990/1,143`（`86.61%`） | `977/1,130`（`86.46%`） |
| `crates/utiny-frontend-c/src/c_v2/lower/mod.rs` | `1,653/1,910`（`86.54%`） | `1,637/1,892`（`86.52%`） |

### 9.2 严格 TDD 红绿态证据

- **红态（修复前）**：
  - `utiny-backend-llvm::toolchain::tests::test_v2_w6_arm64_01_gnu_cross_sysroot_ld_script_guard`：6B 初次 `UNIT_RC=101`（Debian 前缀仍发出 `--sysroot=...`）；6B-fix P2-1 加固 `TC_RED_RC=101`（`/* <dir>/ */` 与 `/other<dir>/lib/libm.so.6` 误省略 `--sysroot`）。
  - `tests/v2_w5_track5c_aarch64.rs`（升级为硬断言后）：`W5C_RC=101`（`ld: cannot find /usr/aarch64-linux-gnu/lib/libm.so.6 inside /usr/aarch64-linux-gnu`）。
  - `tests/v2_w6_track6b_arm64.rs`：`W6B_RC=101`（直接 `--emit exe` 与 `cJSON` 均在 `bits/math-vector.h` 报 `E-C-PARSE-01`）；独立探针复现 `lz4` 报 `undefined reference to 'LZ4_compressBound'`、`xxHash` 报 `arm_neon.h` `E-C-PARSE-01`。
  - 前端专项回归测试：`preproc_v3`（`PREPROC_RED_RC=101`：`["HAS_NEON"] != ["NO_NEON"]`）、`c_parser_v3` 6B（`PARSE_RED_RC=101`：7 条 `E-C-PARSE-01`）、6B-fix P1-1（`C_RED_RC=101`：`t_f32x4` 别名 `TypeId(13)` `INT128` 且未使用 `_ZGV*` 原型被降级为 `i128`）、`v03_m6_real_idioms`（`INLINED_RED_RC=101`：`undefined reference to 'base_public_api'`）。
- **绿态（修复后，零 `SKIP`）**：
  - `utiny-backend-llvm --lib test_v2_w6_arm64_01_gnu_cross_sysroot_ld_script_guard`：**`1/1 PASS`**（`TC_GREEN_RC=0`，覆盖 Debian 前缀、clang、`real-chroot`、ELF、`/`、注释与非边界前缀、相对路径、指向 `/` 的符号链接）。
  - `preproc_v3::test_v2_w6_arm64_02_no_false_arm_neon_predefined_macro`：**`1/1 PASS`**。
  - `c_parser_v3::test_v2_w6_arm64_02_aarch64_math_vector_builtin_typedefs` 与 `test_v2_w6_arm64_03_opaque_builtins_fail_closed`：**`2/2 PASS`**（`C_GREEN_RC=0`，验证 5 个类型各自独立、不完整、`sizeof`/`alignof == None`、全部值/布局/定义/调用/强转/运算/引用用例 fail-closed）。
  - `v03_m6_real_idioms`：**`8/8 PASS`**（含 `test_v2_w6_arm64_02_partial_c_include_keeps_target_compiled` 与既有全量 `#include` 回归）。
  - `v2_w5_track5c_aarch64`：**`1/1 PASS`**（硬断言直出 `--emit exe --linker aarch64-linux-gnu-gcc --sysroot /usr/aarch64-linux-gnu`）。

### 9.3 直接交叉构建与仓外 C 语料 ARM64 `qemu-aarch64-static` 差分（`tests/v2_w6_track6b_arm64.rs`）

全部使用 `utiny build --target native --target-triple aarch64-unknown-linux-gnu --linker aarch64-linux-gnu-gcc --sysroot /usr/aarch64-linux-gnu --opt-level 2` 直出 `ELF64 EM_AARCH64`（对照 `aarch64-linux-gnu-gcc -std=gnu11 -O2 ... -lm`），并在 `qemu-aarch64-static -L /usr/aarch64-linux-gnu` 下实跑（debug `utiny` 计时，零 `SKIP`；6B-fix 实测 `--nocapture` 存 `/tmp/utiny-w6b-fix-arm64.log`）：

| 用例 | 模式 | 产物与结果 | 输出字节 / 内容 | `utiny` 耗时 | `gcc` 耗时 |
|---|---|---|---|---:|---:|
| `TEST-V2-W6-ARM64-01` (`<stdio.h>`/`<math.h>`/`HFA`/`varargs`) | `--emit exe` | **`BYTE_IDENTICAL`**（`rc=0`） | `hfa=5.00,-7.75 math=5.0000000000 va=67.50\n` | `2.319s` | `0.159s` |
| `TEST-V2-W6-ARM64-01` (`libw6b.so` + GCC caller) | `--emit cdylib` | **`PASS`**（`rc=0`） | `cdylib=5.000000,1.357008\n` | `0.446s` | — |
| `cJSON`（原版 `cJSON.c` + `cJSON.h` + `test.c`） | `--emit exe` | **`BYTE_IDENTICAL`**（`rc=0`） | `873 B`（含 `1.0 / zero`） | `4.450s` | `1.146s` |
| `lz4`（`lib/lz4.c` + `lib/lz4hc.c` + 确定性驱动） | `--emit exe` | **`BYTE_IDENTICAL`**（`rc=0`） | `402 B`（empty/rep/struct/64KB + FNV-1a） | `4.288s` | `8.390s` |
| `xxHash`（`xxhash.c` + `XXH_VECTOR=0` + 确定性驱动） | `--emit exe` | **`BYTE_IDENTICAL`**（`rc=0`） | `726 B`（XXH32/64/XXH3_64/128/streaming） | `2.344s` | `5.077s` |

### 9.4 出口门禁与硬约束棘轮

- **格式与 Lint**：`cargo fmt --all -- --check` 通过；`CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` 通过（`/tmp/utiny-w6b-fix-clippy.log`）。
- **全量测试**：`134` suites / **`1,021` passed** / `0` failed / `0` ignored（`/tmp/utiny-w6b-fix-tests.log`；零 `SKIP TEST-V2-W6-ARM64`）。
- **覆盖率**：`/tmp/utiny-w6b-fix-lcov.info`（`target/llvm-cov-target` 已清理，仓内零残留）→ **`LH/LF = 61,496/70,982 (86.64%)`**、**`DA = 61,114/69,986 (87.32%)`**。
- **自检**：`bash scripts/self-check.sh` → **`4/4 PASS`**。
- **棘轮**：`SRC_FILES = 125`（`<= 150`）；最大单文件 `crates/utiny-frontend-c/src/c_v2/parser.rs = 3,178` LOC（`<= 3,200`）；`crates/*/src = 96,429` LOC；`Cargo.toml`/`Cargo.lock`/`crates/utiny-ir/src/ssa/inst.rs`/`plugins/rustc_codegen_utiny/Cargo.toml` 相对 `main` 零修改；`use super::*; = 0`（生产代码）；`*_fn.rs = 0`；`0` git-tracked stray `*.profraw`/`lcov.info`/`*.o`（`.utiny/cache/` 已 gitignore）；`rustup default` = `stable-x86_64-unknown-linux-gnu`（`rustc 1.100.0`）。

## 10. Track 6D 实测记录（2026-12-29）

### 10.1 Rust `rustc_codegen_utiny` 重型基准（`TEST-V2-W6-RUSTCG-01`，`AC-W6-06` 达成）

- 在 `plugins/rustc_codegen_utiny/tests/codegen_e2e.rs` 新增 `test_v2_w6_rustcg_01_external_serde_derive_and_anyhow_debug_release`，只读引用仓外 `/tmp/utiny-corpus/rust/serde/serde`（`1.0.230`，`features = ["std", "derive"]`，含真实 `serde_derive` proc-macro 与 `serde_core 1.0.230`）和 `/tmp/utiny-corpus/rust/anyhow`（`1.0.105`），通过 `cargo +nightly-2026-12-28 build --offline` 复用 `/opt/cargo/registry/` 缓存的 `proc-macro2 1.0.113`、`quote 1.0.47`、`syn 3.0.12`、`unicode-ident 1.0.27` 锁定解析，未修改 `/tmp/utiny-corpus/` 与任何 `Cargo.toml`/`Cargo.lock`。
- 测试程序覆盖：`#[derive(Serialize, Deserialize, Debug, PartialEq)]`（`#[serde(rename = ...)]`、`#[serde(default)]`、`#[serde(skip_serializing_if = "Option::is_none")]`、嵌套结构体、`Option<T>`、`Vec<T>`、`BTreeMap<String, T>`、有符号/无符号整数、`f32`/`f64`、布尔、转义字符串、externally tagged 枚举四类变体、internally tagged `#[serde(tag = "kind")]` 枚举）、自包含 JSON `Serializer` + `Deserializer` 双向 round-trip（断言反序列化值 `==` 原值且部分缺省 JSON 正确触发 `default` 与 `skip_serializing_if`），以及 `anyhow::{Context, Result, anyhow, bail, ensure}` 错误链、`.context`/`.with_context`/`.downcast_ref::<CustomErr>()`、`Display` 与 `Debug`。
- **双模式构建与 IR Dump**：在 `--target x86_64-unknown-linux-gnu -Cpanic=abort` 下同时完成 `debug` 与 `--release`（`OptLevel::Aggressive` → `opt_level = 3`，实跑 Track 6A `[SimplifyCfg, Sroa, Mem2Reg, ConstProp, Dce]` + `verify_ssa()`）；`UTINY_CG_DUMP_IR_DIR` 在两种模式下均产出 `10` 个 `.ll` 文件（含 `anyhow.`、`serde_core.`、`serde.`、`w6d_ext_app.`），`alloca` 总数由 `27,329`（`debug`）降至 `26,610`（`--release`，`-719`；该降幅反映 `rustc --release` MIR 优化与 Track 6A `optimize_ssa(..., 3)` 的联合效果，并非仅由 Track 6A 单独贡献）。
- **四路输出差分**：`stock_debug`、`utiny_debug`、`stock_release`、`utiny_release` 四个可执行文件均 `rc=0`、非空且 **`BYTE_IDENTICAL`**（`747 B`）。
- **TDD 红绿态与缺陷结论**：初版测试 `RUSTCG_RED_RC=101`（测试代码漏导 `serde::Serialize` derive 宏），修正后二次运行 `RUSTCG_RED2_RC=101`（四路二进制均成功编译并导出 `.ll`，仅断言子串误写 `"serde-"` 而实际 CGU 文件名为 `serde.<hash>-cgu.0.ll`）；修正为 `"serde."` 后绿态 **`RUSTCG_GREEN_RC=0`**（`47.46s`），未发现新的 `rustc_codegen_utiny` / `utiny-ir` 缺陷阻断。

### 10.2 Go 多包 `go/parser` + `go/types` 工具与 C11 混编 ABI（`TEST-V2-W6-GO-01/02`，`AC-W6-07` 达成）

- 新增 `tests/v2_w6_track6d_go.rs`（零 `SKIP`）：
  - `test_v2_w6_go_01_multipkg_go_parser_types_tool_parity`：`discovery: "go_mod"`（`module example.com/utinygoanalyzer`，`go 1.24`），包含 `internal/model`、`internal/inspector`（`go/token`、`go/parser`、`go/ast`、`go/types`、`strings`，解析并类型检查泛型/结构体/方法/接口/常量与故意 ill-typed 样本）、`main.go`（`encoding/json`）。验证 `utiny graph --jobs 1 == --jobs 4`（含 `internal/model`、`internal/inspector`、`go_pkg:go/parser`、`go_pkg:go/types`），`utiny check --full --jobs 1 == --jobs 4`（`rc=0`），`utiny build` 与 `go build -trimpath -buildvcs=false` 输出 JSON **`BYTE_IDENTICAL`**（`rc=0`）。
  - `test_v2_w6_go_02_multipkg_go_parser_types_mixed_c11_abi`：`schema_version: 2`、`abi: "utiny.abi.v1"`、`c_app`（`src/main.c`）+ `go_analyzer`（`api/facade.go` + `internal/model/model.go` + `internal/inspector/inspector.go`）。验证 `utiny abi dump` / `utiny abi header` 确定性输出、导出 `AnalyzeValidSample`/`AnalyzeTypeErrors` 且不泄漏 `Inspect`/`ValidSamples`/`IllTypedSamples`/`SortReport`；`check --full --jobs 1 == --jobs 4`（`rc=0`）；`utiny build --target native --emit exe --opt-level 2` 实跑 `rc=0` 且输出与独立 `go run` oracle 完全一致。
- **发现并修复真实排序缺陷**（`crates/utiny-bridge-go/src/compiler.rs`）：`capture.rs:181` 会对 `module.files` 做字典序排序，原 `pkg_dir_for_files` 直接取首个 `.go` 文件目录，当公共门面目录字典序晚于 `internal/`（如 `pkg/facade.go`）时会误选内部包。新增私有辅助函数 `is_internal_go_dir` 并更新 `pkg_dir_for_files` 优先选出最浅非 `internal` 目录（单目录或纯 `internal` 模块保持原样），配套单测 `compiler::tests::test_v2_w6_go_pkg_dir_prefers_non_internal_package`。
- **TDD 红绿态**：`PKGDIR_RED_RC=101`（`left: "internal/inspector" right: "pkg"`）；`GO_RED_RC=101`（`go_02` 首跑即过，`go_01` 因 Go `nil` 切片编码为 JSON `null` 触发 `.as_array().unwrap()` panic，初始化空切片后修复）。修复后 `utiny-bridge-go --lib` **`7/7 PASS`**、`v2_w6_track6d_go` **`2/2 PASS`**（`GO_GREEN_RC=0`；消除 13 条 clippy `needless_borrow`/`len_zero` 后复跑 `2/2 PASS`，`21.32s`，`/tmp/utiny-w6d-go.log`）。
- **文档注释顺手修正**：`tests/v2_w6_track6a.rs:4` 已如实改写为 5/6 标量 alloca 被提升、`%Point` 因 C11 字节偏移 GEP 保留。

### 10.3 出口门禁与硬约束棘轮

- **格式与 Lint**：`cargo fmt --all -- --check` 通过；`CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` 通过（`/tmp/utiny-w6d-clippy.log`，`CLIPPY_REAL_OK=1`）。
- **全量测试**：`135` suites / **`1,024` passed** / `0` failed / `0` ignored（`/tmp/utiny-w6d-tests.log` 与 `/tmp/utiny-w6d-cov.log` 一致；`v2_w6_track6d_go` 复跑 `2/2 PASS`，零 `SKIP`）。
- **Nightly 插件**：`plugins/rustc_codegen_utiny`（`+nightly-2026-12-28`）**`18/18 PASS`**（`0` failed、`0` ignored、`47.94s`，`/tmp/utiny-w6d-plugin.log`，含 `TEST-V2-W6-RUSTCG-01` 无 `SKIP`）。
- **覆盖率**：`/tmp/utiny-w6d-lcov.info`（`target/llvm-cov-target` 已清理，仓内零残留）→ **`LH/LF = 61,553/71,039 (86.65%)`**、**`DA = 61,169/70,042 (87.33%)`**（其中 `crates/utiny-bridge-go/src/compiler.rs`：`702/935` `75.08%` LH/LF、`698/918` `76.03%` DA）。
- **仓外 C 语料（release `utiny`）**：`scripts/acceptance/v2-native-corpus.sh cjson lz4 xxhash expat` → **`passed=4 failed=0`**（`/tmp/utiny-w6d-corpus.log`）。
- **自检**：`bash scripts/self-check.sh` → **`4/4 PASS`**（`/tmp/utiny-w6d-selfcheck.log`）。
- **棘轮**：`SRC_FILES = 125`（`<= 150`）；最大单文件 `crates/utiny-frontend-c/src/c_v2/parser.rs = 3,178` LOC（`<= 3,200`）；`crates/*/src = 96,499` LOC；`crates/utiny-ir/src/ssa/inst.rs = 33/35`；`Cargo.toml`/`Cargo.lock`/`plugins/rustc_codegen_utiny/Cargo.toml`/`crates/utiny-ir/src/ssa/inst.rs` 相对 `main` 零修改；`use super::*; = 0`（生产代码）；`*_fn.rs = 0`；`rustup default` = `stable-x86_64-unknown-linux-gnu`（`rustc 1.100.0`）。
- **Wave 6 Final P2 Polish（2026-12-29）**：
  - `OpaqueBuiltin` 指针算术 fail-closed：在 `c_parser_v3::test_v2_w6_arm64_03_opaque_builtins_fail_closed` 新增 `ptr_sub`/`ptr_add`/`ptr_index`/`const_sizeof`/`typeof_sizeof`（红态 `EXIT=101`，`ptr_sub` 误通过）；在 `sema/exprs.rs` 新增 `reject_opaque_builtin_pointee` 拦截 `BinaryOp::Add`/`Sub` 指针操作数并在 `lower/expr/ops.rs` 补纵深防御回退至 `lower_type`，绿态 `c_parser_v3` **`34/34 PASS`**。
  - Go/Rust 边界测试与缺陷顺手修复：`pkg_dir_for_files` 新增 5 组边界断言后红态 `EXIT=101`（Linux 下 `Path::new("internal\\model\\m.go").parent()` 未拆分 `\`），改为先将 `\` 归一化为 `/` 后再取 `parent`，`utiny-bridge-go --lib` **`7/7 PASS`**；`v2_w6_track6d_go` 的 `abi header` 补齐 `!contains("Inspect")` 与 `!contains("IllTypedSamples")`；`codegen_e2e.rs` 新增 `Action::Noop` round-trip（`noop_json`）与 `count_allocas` 联合归因注释，nightly 插件 **`18/18 PASS`**（`107.98s`，`/tmp/utiny-w6-p2-plugin.log`：`dumped_debug_ll_count=10 total_allocas=27439`、`dumped_release_ll_count=10 total_allocas=26767`（`-672`，反映 `rustc --release` MIR 优化与 Track 6A 联合效果）、`w6d_rustcg_stdout_bytes=773`）。
  - P2 门禁与棘轮：`cargo fmt --all -- --check`、`clippy -- -D warnings`（`/tmp/utiny-w6-p2-clippy.log`）通过；全量测试 **`135` suites / `1,024` passed / `0` failed / `0` ignored**（`/tmp/utiny-w6-p2-tests.log`）；覆盖率 **`LH/LF = 61,595/71,085 (86.65%)`**、**`DA = 61,211/70,088 (87.33%)`**（`/tmp/utiny-w6-p2-lcov.info`；`compiler.rs` `725/958` `75.68%` LH/LF、`721/941` `76.62%` DA）；`self-check.sh` **`4/4 PASS`**（`/tmp/utiny-w6-p2-selfcheck.log`）；`crates/*/src = 96,560` LOC，`SRC_FILES = 125`，`parser.rs = 3,178`，`inst.rs = 33/35`，`use super::*; = 0`，`*_fn.rs = 0`，受保护文件相对 `HEAD` 零修改。

## 11. Wave 6 验收准则总表（`AC-W6-01..07`）

| ID | 归属 | 状态 | 实测结论 |
|---|---|---|---|
| `AC-W6-01` | 6C | **达成** | `emit.rs` 拆分为 `emit/{mod,abi,inst,fmt}.rs`，最大单文件 `parser.rs = 3,178 <= 3,200`，`SRC_FILES = 125 <= 150`，`use super::*; = 0`，`*_fn.rs = 0`。 |
| `AC-W6-02` | 6C | **部分达成（如实记录）** | `Linux v6.6.70` 24-TU 空闲实测 **`1.25x`（`w=1`）/ `1.22x`（`w=4`）**（`52.394s → 41.946s` / `13.555s → 11.078s`），产物 `183,248 B` 一致；未达 `>= 1.4x–2x` 预期目标。 |
| `AC-W6-03` | 6A | **达成** | `SroaPass` 字段级标量替换、零值 `Memset` 与整结构体 `Store`/`ExtractValue` 拆解均通过 `verify_ssa()` 与 `TEST-V2-W6-SROA-*`；C11 E2E 5/6 标量 alloca 提升、`%Point` 因字节偏移 GEP 保留。 |
| `AC-W6-04` | 6A | **达成** | Cytron et al. IDF `Mem2RegPass` 与 `O(N)` 批量线性链合并 `SimplifyCfgPass` 接入 `[SimplifyCfg, Sroa, Mem2Reg, ConstProp, Dce]`，`inst.rs` 维持 `33/35`，`Linux v6.6.70` 24-TU `-O2` `24/24 PASS`。 |
| `AC-W6-05` | 6B | **达成** | 修复 `toolchain.rs` Debian `libm.so` 双重 `--sysroot` 冲突与 3 个 ARM64 前端缺陷；直接 `--emit exe`、`cJSON`/`lz4`/`xxHash` 在 `qemu-aarch64-static` 下与 `aarch64-linux-gnu-gcc` **`BYTE_IDENTICAL`**。 |
| `AC-W6-06` | 6D | **达成** | `rustc_codegen_utiny` 编译运行仓外 `serde 1.0.230`（`serde_derive`）+ `anyhow 1.0.105` `debug`/`--release`（`alloca` `27,439 → 26,767`，P2 终态，`rustc --release` MIR 优化 + Track 6A `optimize_ssa(..., 3)` 联合效应），四路输出 **`BYTE_IDENTICAL`**（`773 B`）。 |
| `AC-W6-07` | 6D | **达成** | `utiny-bridge-go` 完成多包 `go/parser`+`go/types` 工具（vs `go build` **`BYTE_IDENTICAL`**）与 C11 混编 ABI（vs `go run` 一致，零内部符号泄漏），修复 `pkg_dir_for_files` 排序缺陷；`Cargo.lock` 维持 `71/71` 零变更。 |
