# SPEC-V2-WAVE5 · UTinyCompiler Wave 5 主计划规格（`5A → 5D → 5E → 5B → 5C`）

- **状态**：已批准；Wave 5 五轨（`5A / 5D / 5E / 5B / 5C` + P2 收尾）均已完成（已 fast-forward 合入 `main` @ `492254c`），2026-12-29
- **基线提交**：`main` @ `8e741d99e7effa981055ba637736b98d4aa9c13e`（短 SHA：`8e741d9`）
- **上游规格**：[SPEC-V2-WAVE4](./SPEC-V2-WAVE4.md)、[SPEC-V2-REBUILD](./SPEC-V2-REBUILD.md)、[SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md)、[constitution.md](./constitution.md)
- **执行原则**：宪法 **C11「每一行代码都是负担」**（subtraction-first）、严格 TDD（R2，红态先于实现）、零虚假标准库/零入库第三方源码、零未经批准的第三方依赖变更（R5）。

## 1. 背景与定量基线（`main @ 8e741d9`，2026-12-29）

Wave 4（`4A / 4D / 4B / 4C`）已合入 `main @ 8e741d9`，现行实测基线如下：

- **文件与代码规模**：`SRC_FILES=111 <= 150`；`crates/*/src = 88,167 LOC`（`plugins/rustc_codegen_utiny = 7,964 LOC`）。
- **测试与覆盖率**：`127` suites / `972` passed / `0` failed / `0` ignored；`llvm-cov = 83.05%` LH/LF（`53,701/64,662`）、`83.60%` DA（`53,272/63,719`）。
- **IR 与依赖卫生**：`inst.rs = 33/35`；`Cargo.lock = 71/71` 外部 crates；`use super::*; = 0`；`*_fn.rs = 0`。
- **待收敛热点**：
  - 最后一个 `> 4,000` 行单体：`crates/utiny-frontend-c/src/c_v2/lower/expr.rs`（`6,504` LOC）。
  - 低覆盖模块：`global_init.rs`（`58.7%`）、`archive.rs`（`60.7%`）、`const_eval.rs`（`64.5%`）、`ssa/verify.rs`（`71.7%`）、`ast_bridge.rs`（`71.8%`）。
  - 尚余运行期 `UNKNOWN`：`aarch64-unknown-linux-gnu` 因本机缺少 `qemu-aarch64` 与交叉工具链，目前仅校验目标文件与 AAPCS64 HFA。

## 2. R5 依赖与工具授权记录（2026-12-29）

| 授权项 | 范围 | 第三方 `Cargo.lock` 影响 | 状态 |
|---|---|---|---|
| 第三方 `Cargo.toml` / `Cargo.lock` | 维持 `71/71` 外部 crates，零新增/变更 | `0` | **硬约束** |
| `inst.rs` 变体上限 | 维持 `33/35`，Wave 5 零新增 `Inst` 变体 | `0` | **硬约束** |
| `qemu-user-static`、`gcc-aarch64-linux-gnu`、`libc6-arm64-cross` | Track 5C 通过 `apt-get` 安装，用于执行并差分验证 `aarch64-unknown-linux-gnu` 产物 | `0` | **已批准** |
| `cranelift-codegen` / `cranelift-object` | 依据 Wave 4B 实测结论继续暂缓 | `0` | **暂缓** |

严禁在 git 仓库内遗留 `lcov.info` 或 `.profraw`（统一输出至 `/tmp/utiny-w5*-lcov.info`）。

## 3. 波次路线图与任务分解（`5A → 5D → 5E → 5B → 5C`）

### Track 5A：语义防线加固与语料锁定

- **C11 UBSan 真实运行时检查**：为 `--sanitize=undefined` 生成真实运行时检查（对接 `libubsan` ABI，零新增 `Inst` 变体）。
- **Python `int(float)` 守卫**：补齐范围溢出与 `NaN`/`Inf` 转换守卫。
- **Go `--lto` fail-closed**：对不支持的 Go `c-archive` `--lto` 组合严格 fail-closed。
- **C++ `parse_define_header` 引号转义对齐**：修复引号转义解析一致性。
- **语料 SHA 锁定**：更新 `scripts/corpus/fetch-corpus.sh` 锁定 Linux `v6.6.70` 精确提交 SHA `1acb10106df3062d221af9b3124de4d968ee34d2`（`refs/tags/v6.6.70^{}`，2026-12-29 已核验）。

### Track 5D：最后单体拆分与覆盖率深挖

- **领域边界拆分**：拆分最后一个 `> 4,000` 行单体 `crates/utiny-frontend-c/src/c_v2/lower/expr.rs`（`6,504` LOC），要求拆分后单文件 `<= 4,000` LOC、`0` `use super::*;`、`0` `*_fn.rs`。
- **低覆盖深挖**：聚焦 `global_init.rs`（`58.7%`）、`archive.rs`（`60.7%`）、`const_eval.rs`（`64.5%`）、`ssa/verify.rs`（`71.7%`）、`ast_bridge.rs`（`71.8%`）补齐真实分支测试，将工作区行覆盖率提升至 `>= 86%`。

### Track 5E：极简 Typestate SSA 中端 Pass 框架

- 在 `utiny-ir` 构建最小 Typestate 强约束 Pass 框架：`SsaModule<Verified> -> SsaModule<Verified>`。
- 提供 `PassManager` 与三项基础优化 Pass：`ConstProp`/`Fold`、`DCE`、`SimplifyCFG`。
- 仅在 `-O1+` 路径接线，并在优化后通过 `verify_ssa()` 复验；全程零新增 `Inst` 变体（维持 `33/35`）。

### Track 5B：数据驱动性能优化

- **`HostToolchain::discover` 磁盘探测缓存**：基于 `(canonical_path, mtime, size, inode)` 缓存工具链探测结果，消除冷启动逐 TU 重复探测开销。
- **前端剖析与算法优化**：对 `utiny-frontend-c` 进行分阶段 profiling，实施 Top-3 算法级优化。
- **回归基准**：面向 `Linux v6.6.70` 24-TU（目标加速比 `>= 2x–5x`）与 `musl` 吞吐基准记录优化前后实测数据。

### Track 5C：AArch64 真机仿真与 `rustc_codegen_utiny` 外部 crate Cross-LTO

- **AArch64 差分验证**：使用用户已批准的 `apt-get` 安装 `qemu-user-static`、`gcc-aarch64-linux-gnu`、`libc6-arm64-cross`（`0` `Cargo.lock` 变更），真实运行并差分验证 `aarch64-unknown-linux-gnu` 二进制产物，消除 `aarch64` 运行期 `UNKNOWN`。
- **`rustc_codegen_utiny` 外部 crate 与 Cross-LTO**：使用 `plugins/rustc_codegen_utiny` 编译并运行来自 `/tmp/utiny-corpus/rust` 的真实外部 Rust crate，并验证 C11 + Rust（`rustc_codegen_utiny`）LLVM-18 Cross-LTO 链接与运行。

## 4. EARS 验收准则（`AC-W5-01..10`）

| ID | 归属 | EARS 准则 | 对应测试 ID / 证据 |
|---|---|---|---|
| `AC-W5-01` | 5A | WHEN 使用 `--sanitize=undefined` 编译并运行含 UB 的 C11 程序, THEN SHALL 触发真实 `libubsan` 运行时诊断且 `inst.rs` 维持 `33/35`。 | `TEST-V2-W5-UBSAN-01` |
| `AC-W5-02` | 5A | WHEN Python 调用 `int(float)` 传入 `NaN`/`Inf`/越界值, THEN SHALL 触发范围/NaN 守卫而非未定义转换。 | `TEST-V2-W5-PY-INT-01` |
| `AC-W5-03` | 5A | WHEN 对 Go `c-archive` 路径启用 `--lto`, THEN SHALL fail-closed 返回诊断错误且不发布产物。 | `TEST-V2-W5-GO-LTO-01` |
| `AC-W5-04` | 5A | WHEN C++ `parse_define_header` 解析含引号转义的 LLVM IR define 函数头且拉取 Linux 语料, THEN 引号转义解析 SHALL 与基准一致且 `fetch-corpus.sh` SHALL 精确锁定 `1acb10106df3062d221af9b3124de4d968ee34d2`。 | `TEST-V2-W5-CPP-QUOTE-01` + 脚本校验 |
| `AC-W5-05` | 5D | WHEN 拆分 `crates/utiny-frontend-c/src/c_v2/lower/expr.rs`, THEN 仓库单文件 SHALL `<= 4,000` LOC，`use super::*;` 与 `*_fn.rs` 均保持 `0`，且 `SRC_FILES <= 150`。 | `TEST-V2-W5-5D-*` + `wc -l` / `crate_file_layout` |
| `AC-W5-06` | 5D | WHEN 运行 `cargo llvm-cov` 覆检上述 5 个低覆盖模块, THEN 工作区总行覆盖率 SHALL `>= 86%` 且仓内零覆盖率残留文件。 | `TEST-V2-W5-5D-*` + `/tmp/utiny-w5d-lcov.info` |
| `AC-W5-07` | 5E | WHEN 在 `-O1+` 运行 `utiny-ir` `PassManager`（`ConstProp`/`Fold`、`DCE`、`SimplifyCFG`）, THEN 签名 SHALL 维持 `SsaModule<Verified> -> SsaModule<Verified>`、经 `verify_ssa()` 复验通过、语义等价且 `inst.rs` 维持 `33/35`。 | `TEST-V2-W5-PASS-*` |
| `AC-W5-08` | 5B | WHEN 启用 `HostToolchain::discover` `(canonical_path, mtime, size, inode)` 磁盘缓存及 `utiny-frontend-c` Top-3 算法优化, THEN `Linux v6.6.70` 24-TU SHALL 实测提速 `>= 2x–5x` 且 `musl` 回归无退化、产物语义等价。 | `TEST-V2-W5-PERF-*` + 基准报告 |
| `AC-W5-09` | 5C | WHEN 通过 `qemu-user-static` 与 `gcc-aarch64-linux-gnu`/`libc6-arm64-cross` 执行 `aarch64-unknown-linux-gnu` 产物, THEN SHALL 完成真实运行与差分验证并消除 `aarch64` 运行期 `UNKNOWN`。 | `TEST-V2-W5-AARCH64-*` |
| `AC-W5-10` | 5C | WHEN 使用 `plugins/rustc_codegen_utiny` 编译 `/tmp/utiny-corpus/rust` 外部 Rust crate 并与 C11 执行 LLVM-18 Cross-LTO, THEN 编译、链接与运行 SHALL 全部通过且 `Cargo.lock` 零变动。 | `TEST-V2-W5-RUSTCG-*` |

## 5. 稳定测试 ID 登记（`TEST-V2-W5-*`）

- `TEST-V2-W5-UBSAN-01`：C11 `--sanitize=undefined` 真实 `libubsan` ABI 运行时检查测试
- `TEST-V2-W5-PY-INT-01`：Python `int(float)` 范围与 `NaN`/`Inf` 守卫测试
- `TEST-V2-W5-GO-LTO-01`：Go `--lto` fail-closed 测试
- `TEST-V2-W5-CPP-QUOTE-01`：C++ `parse_define_header` 引号转义一致性测试
- `TEST-V2-W5-5D-*`：`expr.rs` 拆分回归与 `global_init.rs`/`archive.rs`/`const_eval.rs`/`ssa/verify.rs`/`ast_bridge.rs` 覆盖率测试
- `TEST-V2-W5-PASS-*`：`utiny-ir` `PassManager`、`ConstProp`/`Fold`、`DCE`、`SimplifyCFG` 与 `verify_ssa()` 复验测试
- `TEST-V2-W5-PERF-*`：`HostToolchain::discover` 磁盘探测缓存命中/失效及 `Linux v6.6.70`/`musl` 性能回归测试
- `TEST-V2-W5-AARCH64-*`：`aarch64-unknown-linux-gnu` `qemu-user-static` 真机仿真与差分验证测试
- `TEST-V2-W5-RUSTCG-*`：`plugins/rustc_codegen_utiny` 外部 Rust crate 编译运行与 C11 + Rust LLVM-18 Cross-LTO 测试

## 6. 各 Track 出口门禁（Exit Gates）

每一 Track（`5A / 5D / 5E / 5B / 5C`）收口前均须逐项通过并留存真实命令输出：

1. **严格 TDD**：新增行为具备先红后绿的 `TEST-V2-W5-*` 记录。
2. **格式**：`cargo fmt --all -- --check`
3. **Lint**：`CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`
4. **全量测试**：`CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`
5. **覆盖率**：`cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w5*-lcov.info --fail-under-lines 80`（产物写 `/tmp`，仓内零残留）。
6. **自检**：`bash scripts/self-check.sh`
7. **独立只读终审**：达成 `0 P0 / 0 P1` 后方可进入下一 Track 或合入 `main`。

## 7. Track 5B 实测结果与基准记录（2026-12-29，基线 `4e81086`）

- **原始日志**：`/tmp/utiny-w5b-bench.log`、`/tmp/utiny-w5b-linux.log`。
- **工具与缓存（5B.1，`TEST-V2-W5-PERF-01`）**：在 `ToolchainPort` 增加默认 `supports_probe_cache() -> false`，仅 `ProcessToolchainPort` 返回 `true`（确保 mock/fake port 始终调用 `port.run()`）；`HostToolchain::discover` 接入 L1（`OnceLock<Mutex<BTreeMap<...>>>`）+ L2（`probes.json`，`0o700` 目录、`0o600` 原子 `rename` 写盘，零新增依赖 JSON 编解码，坏盘自动恢复），键为 `(canonical_path, size, mtime_secs, mtime_nanos, dev, ino)`，`UTINY_NO_TOOLCHAIN_CACHE=1` 完整旁路。
- **Top-3 算法级热路径优化（5B.3，`TEST-V2-W5-PERF-02`）**：
  1. **延迟/按文件索引的宏来源挂载**（`c_v2/mod.rs`、`c_v2/parser.rs`、`adapters.rs`）：消除无诊断时的 `extract_macro_origins` 全量扫描、重复提取及 `Vec<MacroOriginEntry>` 克隆，改为 `attach_macro_origins_from_tokens` 仅针对存在诊断的文件/span 按需挂载，并为公开 `attach_macro_origins` 增加按文件分桶索引（保持原顺序与去重语义）。
  2. **修复 `Sema::check_func_def` 函数间局部集合 `O(F²)` 泄漏**（`c_v2/sema/decls.rs`）：进入/退出 `check_func_def` 时 `std::mem::take` 并恢复 `initialized_locals`/`read_locals`/`written_locals`/`null_ptr_locals`/`poisoned_locals`，消除后续函数在 `if`/循环/死分支上克隆累计上万个跨函数 `SymbolId` 的开销。
  3. **预处理宏表与 Provenance 链去克隆**（`preproc/macro_expand.rs`、`preproc/lexer.rs`）：仅内部查找的 `MacroTable` 改用 `HashMap`（零迭代、IR/诊断严格确定），借用 `MacroDef` 与 `Cow::Borrowed(&def.body)` 消除双重宏体克隆，并将 `PpLocation::expansion_from` 从 `Box` 改为 `Arc`（`Arc::make_mut` 按需写时复制）。

### 7.1 三大代表性 Linux TU 分阶段剖析（`--emit obj -O2`，ms）

| TU | 阶段 | BEFORE (`4e81086`) | AFTER (5B) | 加速比 |
|---|---:|---:|---:|---:|
| `kernel/sysctl.c` | `preproc` | `2,203.66` | `1,700.70` | `1.30x` |
| `kernel/sysctl.c` | `parse` (`extract` 含重复提取) | `3,057.71` | `1,030.34` | `2.97x` |
| `kernel/sysctl.c` | `sema` (`fn` `2,005.73 -> 181.89`, `attach` `2,203.47 -> 78.00`) | `4,486.82` | `423.68` | `10.59x` |
| `kernel/sysctl.c` | `lower` / `ssa_passes` / `llvm_emit` / `clang_obj` | `144.48 / 37.90 / 16.26 / 316.92` | `134.43 / 36.99 / 15.57 / 331.55` | — |
| `kernel/sysctl.c` | `toolchain_discover` | `45.44` | `0.81` | `56.10x` |
| `kernel/sysctl.c` | **总墙钟** (`527,139 B` IR / `31,512 B` `.o`) | **`11,563.19`** | **`4,709.48`** | **`2.46x`** |
| `mm/mprotect.c` | `preproc` / `parse` / `sema` | `1,279.00 / 3,011.02 / 3,264.76` | `982.50 / 627.41 / 249.42` | `1.30x / 4.80x / 13.09x` |
| `mm/mprotect.c` | **总墙钟** (`467,752 B` IR / `9,096 B` `.o`) | **`8,934.79`** | **`3,047.98`** | **`2.93x`** |
| `init/calibrate.c` | `preproc` / `parse` / `sema` | `443.60 / 590.04 / 412.22` | `372.89 / 204.32 / 79.20` | `1.19x / 2.89x / 5.20x` |
| `init/calibrate.c` | **总墙钟** (`78,187 B` IR / `6,512 B` `.o`) | **`1,938.98`** | **`1,046.85`** | **`1.85x`** |

### 7.2 回归吞吐基准（BEFORE 启用 `UTINY_NO_TOOLCHAIN_CACHE=1`，AFTER 默认缓存）

| 基准 | 配置 | BEFORE (`4e81086`) | AFTER (5B) | 加速比 | 产物一致性 |
|---|---|---|---|---:|---|
| `Linux v6.6.70` 24-TU 逐 TU | `obj -O2 w=1` | `111.327s` (`0.22 TU/s`) | `52.394s` (`0.46 TU/s`) | **`2.12x`** | `24/24 PASS`, `ELF64 REL x86-64`, `183,248 B` 完全一致 |
| `Linux v6.6.70` 24-TU 逐 TU | `obj -O2 w=4` | `29.460s` (`0.81 TU/s`) | `13.555s` (`1.77 TU/s`) | **`2.17x`** | `24/24 PASS`, `183,248 B` 完全一致 |
| `musl v1.2.5` 逐 TU (`N=250`, `.utiny-w4b2-bench.json`) | `obj -O0 w=1` | `34.444s` (`7.26 TU/s`) | `22.257s` (`11.23 TU/s`) | **`1.55x`** | `250/250 PASS`, `483,752 B` 完全一致 |
| `musl v1.2.5` 逐 TU (`N=250`, `.utiny-w4b2-bench.json`) | `obj -O0 w=4` | `8.786s` (`28.45 TU/s`) | `5.495s` (`45.49 TU/s`) | **`1.60x`** | `250/250 PASS`, `483,752 B` 完全一致 |
| `musl v1.2.5` 单 manifest (`.utiny-w4b2-bench.json`, 链接阶段因 `__stdin_FILE` `E-SSA-GLOBAL` `rc=1`) | `obj -O0 j=1/j=4` | `4.445s / 1.347s` | `2.924s / 1.106s` | `1.52x / 1.22x` | 同集合前端全过 |
| `musl v1.2.5` 单 manifest (`.utiny-w4b2-bench.json`, 同上 `rc=1`) | `obj -O2 j=1/j=4` | `5.148s / 2.731s` | `3.825s / 2.119s` | `1.35x / 1.29x` | 同集合前端全过 |
| `musl v1.2.5` 单 manifest (非 `stdio` 头 `x86_64` clean-merge `N=250`, `rc=0`) | `obj -O0 j=1/j=4` | 未重跑（区别于 `w4b2` `477,776 B` 集合） | `3.304s` (`75.67 TU/s`) / `1.551s` (`161.18 TU/s`) | — | `rc=0`, `270,336 B` |
| `musl v1.2.5` 单 manifest (非 `stdio` 头 `x86_64` clean-merge `N=250`, `rc=0`) | `obj -O2 j=1/j=4` | 未重跑（区别于 `w4b2` `352,624 B` 集合） | `6.279s` (`39.82 TU/s`) / `4.470s` (`55.93 TU/s`) | — | `rc=0`, `160,208 B` |

> **R6 口径说明**：`Linux v6.6.70` 24-TU（`w=1`/`w=4`）达成 `2.12x`/`2.17x`（达标 `>= 2x–5x`），但逐 TU 绝对吞吐仍为 `0.46–1.77 TU/s`（剩余大头为单 TU 独立进程重跑 `preproc/expand` `~1.14s`、`parse_tu + convert` `~0.79s` 与 `drop` `~0.45s`，区别于 `musl` 单 manifest 共享缓存的 `75.67–161.18 TU/s`）；`musl` 逐 TU 因探测缓存省去 `500` 次 `clang` 子进程探测获 `1.55x–1.60x` 加速，全仓 `v2-native-corpus.sh cjson lz4 xxhash expat` 为 `4/4 PASS`。`simplify_cfg.rs` 在 `kernel/sysctl.c` `-O2` 仅耗 `12.81 ms`（`< 0.3%`），本次未列入 Top-3 修改。

## 8. Track 5C 实测结果与 Wave 5 全轨收口记录（2026-12-29，已合入 `main @ 492254c`）

五轨（`5A → 5D → 5E → 5B → 5C`）及 P2 收尾（`492254c`）全部完成并通过门禁，已从 `feat/v2-wave5`（基线 `main @ 8e741d9`）fast-forward 合入 `main @ 492254c`。

- **5C.1 交叉工具链安装（零 `Cargo.lock` 变更）**：`qemu-user-static 1:8.2.2+ds-0ubuntu1.20`、`gcc-aarch64-linux-gnu 4:13.2.0-7ubuntu1`、`libc6-arm64-cross 2.39-0ubuntu8cross1`。
- **5C.2 两处真实 `aarch64` 缺陷修复（先红后绿，`TEST-V2-W5-AARCH64-01`）**：
  1. **交叉 sysroot 头文件检索**（`crates/utiny-frontend-c/src/preproc/mod.rs`）：原 `default_sysroot_include_dirs` 在 `sysroot.is_some()` 时跳过 `compiler_builtin_include_dir()` 且忽略 Debian/Ubuntu 交叉路径 `{base}/include`（RED：`/tmp/utiny-w5c-red.log`，`<stdarg.h>`/`<stdint.h>`/`<stddef.h>`/`<stdio.h>` 报 `E-C-PREPROC`）；修复后在 Linux/Apple 均前置 clang 资源目录并按存在性追加 `{base}/include`。
  2. **AAPCS64 Linux `va_arg` 降级**（`crates/utiny-backend-llvm/src/emit.rs`，`3,947 <= 4,000` LOC）：原通用 `va_arg ptr %ap, T` 在 `ext_calls_utiny` 读错参数（RED：`/tmp/utiny-w5c-red-bug2.log`，`va_gp=1407976346773488` vs `1300`、`va_fp=65.00` vs `539.00`、`va_mix=8390221.05` vs `157.25`）；修复后新增仅面向 `CcId::Aapcs64 && target.is_linux()` 的私有 IR 辅助函数 `@__utiny_va_arg_aapcs64_{gp,fp,hfa}`（`aarch64-apple-darwin` 保持原路径），对齐 `clang-18` 的 32 字节 `struct __va_list`（`__int128` 16B 对齐、`HFA N=1..4` 连续 VR 槽与部分溢出回退、非 HFA Direct 聚合体按未调整自然对齐走 GP/栈、Indirect 大聚合体经 GP 指针解引用）。
  - **QEMU 双向差分**：`tests/v2_w5_track5c_aarch64.rs` 覆盖 `Vec2`/`Pair`/`FUnion`/`D2`/`Big` `sret`/`vla2d`/`vla_loop`/`va_gp`（>8 + `va_copy` + helper）/`va_fp`（>8）/`va_mix`/`va_edge`（`__int128` 寄存器与栈对齐、`Pack1`/`S12`/`G16`/`PackAttr`、GP/VR 部分溢出边界）/`pack1`/`packa`/`bits`，`-O0` 与 `-O2` 下 `utiny+gcc` 与 `utiny+clang-18` 在 `qemu-aarch64-static -L /usr/aarch64-linux-gnu` 上与纯 `aarch64-linux-gnu-gcc -O2` 字节完全一致（`BYTE_IDENTICAL`，`aarch64` 运行期 `UNKNOWN` 已消除）。
  - **诚实限制**：直接 `utiny build --emit exe --linker aarch64-linux-gnu-gcc --sysroot /usr/aarch64-linux-gnu` 因 `ld --sysroot=/usr/aarch64-linux-gnu` 对 Debian 链接脚本内绝对路径 `/usr/aarch64-linux-gnu/lib/libm.so.6` 双重加前缀而报 `E-NATIVE-LINKER-FAILED`；交叉 `.o` + 外部 `aarch64-linux-gnu-gcc` 链接路径全通。
- **5C.3 `rustc_codegen_utiny` 外部 Cargo crate 与真 CLI C11+Rust LLVM-18 Cross-LTO**（`/tmp/utiny-w5-p2-plugin.log`：**`17 passed; 0 failed; 0 ignored`**）：
  - `TEST-V2-W5-RUSTCG-01`：仓外路径依赖 `/tmp/utiny-corpus/rust/anyhow`（`1.0.105`）与 `serde/serde_core`（`1.0.230`），练习 `anyhow!`/`bail!`/`.with_context`/`.chain`/`.downcast_ref`/`Display`/`Debug` 与 `serde_core::Serialize`/`Serializer`（`BTreeMap`/`Record`/`Option`/`bool`/`&[i32]`/`f64`）；`UTINY_CG_DUMP_IR_DIR` 确认输出 `anyhow`/`serde_core`/`w5c_ext_app` `.ll`；与 stock `rustc +nightly-2026-12-28 -Cpanic=abort` **`BYTE_IDENTICAL`**（`0` 插件源码与 `Cargo.toml` 改动）。
  - `TEST-V2-W5-RUSTCG-02`：使用真实 `utiny` CLI `--emit llvm-ir -O2` 生成的 C11 `.ll` 与 `rustc_codegen_utiny` Rust `.ll` 双向互调（`main -> rust_compute -> c_offset`），经 `llvm-link-18` + `opt-18 -passes='default<O2>'` 后 `@main` 内已内联消除 `@rust_compute` 与 `@c_offset` 调用并常量折叠为 `43`，生成可执行文件运行输出 `cross_lto=43\n`（`rc=0`）。
- **Wave 5 全仓终态指标（2026-12-29，已合入 `main @ 492254c`）**：`132` suites / `1,006` passed / `0` failed / `0` ignored（`/tmp/utiny-w5-p2-tests.log`）；`rustc_codegen_utiny` **`17/17`** PASS（`/tmp/utiny-w5-p2-plugin.log`）；`llvm-cov` **`86.18%`** LH/LF（`59,604/69,161`，已满足 `AC-W5-06 >= 86%` 并在 `80%` 门禁之上）、**`86.89%`** DA（`59,236/68,176`，`/tmp/utiny-w5-p2-lcov.info`）；`SRC_FILES=120 <= 150`；`crates/*/src = 93,968 LOC`；最大单文件 `emit.rs = 3,947 <= 4,000`；`use super::*; = 0`；`*_fn.rs = 0`；`Cargo.toml`/`Cargo.lock`/`inst.rs`（`33/35`）/`plugins/rustc_codegen_utiny/Cargo.toml` 相对 `8e741d9` 零修改。

