# SPEC-V2-WAVE8 · UTinyCompiler Wave 8 主计划规格（`8A → 8B → 8C → 8D`）

- **状态**：已批准并合入 main（2026-12-30；8A/8B/8B-fix/8C/8D/8D-fix 已通过 0 P0/0 P1 终审并 fast-forward 合入 main）
- **基线提交**：`main` @ `0a371eef92eaad552384c0127168489844faaabf`（短 SHA：`0a371ee`）
- **上游规格**：[SPEC-V2-WAVE7](./SPEC-V2-WAVE7.md)、[SPEC-V2-WAVE6](./SPEC-V2-WAVE6.md)、[SPEC-V2-WAVE5](./SPEC-V2-WAVE5.md)、[SPEC-V2-WAVE4](./SPEC-V2-WAVE4.md)、[SPEC-V2-REBUILD](./SPEC-V2-REBUILD.md)、[SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md)、[constitution.md](./constitution.md)（C11、R2 TDD、R5 零 `Cargo.lock` 变更）
- **执行原则**：宪法 **C11「每一行代码都是负担」**、严格 TDD（R2，红态先于实现）、零虚假标准库/零入库第三方源码、零未经批准依赖变更（R5）。

## 1. 背景与定量基线（`main @ 0a371ee`，2026-12-30）

Wave 7（`7A → 7B → 7C → 7D` 及 P2 收口）已合入 `main @ 0a371ee`，现行实测基线如下：

- **文件与代码规模**：`SRC_FILES = 132 <= 150`（`crates/*/src = 100,736 LOC`；`plugins/*/src = 8` files / `8,020 LOC`）。
- **单文件行数分布**：
  - `crates/*/src` 最大单文件：`crates/utiny-ir/src/ssa/verify.rs = 2,945 <= 2,950` LOC；
  - 次大：`crates/utiny-frontend-c/src/c_v2/lower/stmt.rs = 2,920` LOC；
  - 第 3：`crates/utiny-bridge-python/src/ast_bridge.rs = 2,725` LOC；
  - `plugins/*/src` 最大单文件：`plugins/rustc_codegen_utiny/src/intrinsics.rs = 2,240 <= 2,500` LOC。
- **测试与语料基线**：`137` suites / `1,050` passed / `0` failed / `0` ignored；ARM64 QEMU `4/4 PASS` / `0 SKIP`；nightly `rustc_codegen_utiny` `19/19 PASS` / `0 SKIP`；仓外 C 语料 `7/7 PASS`。
- **覆盖率基线**（`/tmp/utiny-w7-p2-lcov.info`）：LH/LF `65,426/74,273`（`88.09%`），DA `65,066/73,247`（`88.83%`），prod-only DA 约 `87.88%`（`58,212/66,242`）。
- **IR 与依赖卫生**：`crates/utiny-ir/src/ssa/inst.rs = 33/35`；`Cargo.lock = 71/71` 外部 crates；`use super::*; = 0`；`*_fn.rs = 0`。
- **性能基线**（`Linux v6.6.70` 24-TU `--emit obj -O2`）：
  - 空闲实测：`w=1 41.343s (1.27x)` / `w=4 10.596s (1.28x)` vs Wave 5B 基线 `52.394s` / `13.555s`（产物 `183,232 B`）。
  - 单文件热点剖析 `kernel/sysctl.c`（`3,986.4ms`）：`preproc 1,338.1ms (33.6%)`、`parse 782.8ms (19.6%)`、`sema 400.2ms (10.0%)`、`drop_pp_ast_sema ~306.5ms (~7.7%)`、`lower 146.9ms (3.7%)`、`backend_emit 56.5ms (1.4%)`。前端预处理、词法/语法分析、语义检查与 Drop 合计占总耗时约 `70.9%`，是 Wave 8B 的首要优化切入点。
- **遗留卫生问题**：`crates/utiny-backend-llvm/src/toolchain/probe_cache.rs:1221`（`test_v2_w5_perf_01_json_codec_roundtrip_and_strict_rejections`）缺失 `TEST_ENV_LOCK`，与同文件 `1154` 行 `TMPDIR` 环境变量变更在并行测试下发生竞态。

## 2. R5 与宪法硬约束（2026-12-30）

| 约束项 | 范围与阈值 | 第三方 `Cargo.lock` 影响 | 状态 |
|---|---|---|---|
| 第三方依赖清单冻结 | `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml`：`0` 变更，维持 `71/71` 外部 crates | `0` | **硬约束（R5）** |
| `inst.rs` 变体上限 | `crates/utiny-ir/src/ssa/inst.rs` 维持 `33/35`，Wave 8 全程 `0` 新增 `Inst` 变体 | `0` | **硬约束** |
| 零入库第三方源码 | 所有外部语料仅存仓外 `/tmp/utiny-corpus/`（记录上游版本与哈希） | `0` | **硬约束** |
| 源文件数与单文件棘轮 | `SRC_FILES <= 150`（`crates/*/src`）；Track 8A 后单文件上限收紧至 **`crates/*/src <= 2,750` LOC**、`plugins/*/src <= 2,500` LOC | `0` | **硬约束** |
| 代码与仓库卫生 | `use super::*; = 0`、`*_fn.rs = 0`；仓内零遗留 `*.profraw` / `lcov.info` / `*.o`（统一输出 `/tmp/utiny-w8*-lcov.info` 并删除 `target/llvm-cov-target`） | `0` | **硬约束** |

## 3. 四轨路线图与任务分解（`8A → 8B → 8C → 8D`，用户已全部签核）

### Track 8A：无损 DDD 拆分、单文件棘轮收紧与 `TMPDIR` 竞态根除

- **无损 DDD 领域拆分**（显式导入，零 `use super::*;`，零 `*_fn.rs`，符号与测试计数 100% 守恒）：
  - `crates/utiny-ir/src/ssa/verify.rs`（`2,945` LOC）→ `verify/{mod,cfg,module_checks,inst_checks,tests}.rs`（净增 `+4` 文件）；
  - `crates/utiny-frontend-c/src/c_v2/lower/stmt.rs`（`2,920` LOC）→ `lower/stmt/{mod,labels,local_init,inline_asm}.rs`（净增 `+3` 文件）。
- **棘轮收紧**：Track 8A 后 `crates/*/src` 最大单文件收紧至 **`<= 2,750` LOC**（新上限由 `crates/utiny-bridge-python/src/ast_bridge.rs = 2,725` LOC 锚定），`plugins/*/src` 维持 `<= 2,500` LOC；`SRC_FILES` 预计 `132 → 139 <= 150`。
- **根除全局 `TMPDIR` 并行竞态**：在 `crates/utiny-backend-llvm/src/toolchain/probe_cache.rs` 引入依赖注入函数 `probe_cache_dir_with(get_env, temp_dir)`（保留现有 `probe_cache_dir()` 封装），让测试不再依赖进程全局 `TMPDIR` 变更，彻底消除 `1221` 行与 `1154` 行的并行竞态（`TEST-V2-W8-8A-01`）。

### Track 8B：C11 前端 Tier 1+2+3 全量性能攻坚（零 `Cargo.lock` 变更）

瞄准 `kernel/sysctl.c` 剖析占比约 `70.9%` 的前端热路径（`preproc` / `parse` / `sema` / `drop`），按 Tier 1+2+3 全量落地且不引入任何新依赖：

- **Tier 1（Span 与溯源瘦身）**：
  - `c_v2` 内部索引化 `FileId` / `CSpan`，消除 AST 节点内 `SourceSpan` 的堆分配（仅在诊断发射时惰性转换为对外 `SourceSpan`）；
  - `PpLocation` 瘦身，并采用 `Arc<PpLocation>` 复用溯源节点；
  - 消除前端路径中的冗余 `src.to_owned()`。
- **Tier 2（预处理与词法热路径优化）**：
  - `preproc` 无宏块零克隆直通；
  - `resolve_include_with` 缓存与确定性 FxHash `CachedHeaderProvider`（保持完全确定性、无随机哈希种子抖动）；
  - 非活跃 `#if` 分支快速跳过（避免无谓 tokenization / 分配）；
  - `CToken` 瘦身：装箱 `FloatLit` / `StringLit`、去除冗余字面量 `raw: String`、增加 ASCII 快速路径；
  - `build_line_map` 扫描优化。
- **Tier 3（作用域查找优化）**：
  - `ScopeStack`（`typedef_scopes` / `sym_scopes` / `tag_scopes`）引入确定性 FxHash 只查索引，消除深层作用域线性/高开销扫描。
- **性能与等价目标**：`Linux v6.6.70` 24-TU `--emit obj -O2` 产物维持 **`183,232 B` 逐字节一致**；空闲加速比目标 **`>= 1.5x–2.0x`** vs Wave 5B 基线（`w=1 52.394s` / `w=4 13.555s`）；严格保持增量与并行（`--jobs N`）同 `--full --jobs 1` 等价且不丢失警告（R4）。

### Track 8C：中端优化深化（`inst.rs` 维持 `33/35`）

在 `crates/utiny-ir/src/ssa/passes/` 内扩展优化深度（`SRC_FILES` 预计 `139 → 141 <= 150`），全程零新增 `Inst` 变体：

- **小函数内联 `InlinePass`**（`crates/utiny-ir/src/ssa/passes/inline.rs`）：受控代价模型内联小函数，严守递归/多退出/符号可见性与 ABI 边界安全。
- **自然循环不变量外提 `LicmPass`**（`crates/utiny-ir/src/ssa/passes/licm.rs`）：基于支配树识别自然循环与 preheader，安全外提纯计算；将 `crates/utiny-ir/src/ssa/passes/dce.rs` 中的 `is_side_effecting` 提升为 `pub(super)` 复用统一副作用判定（C11 零重复实现）。
- **`cse.rs` 原地 GVN 增强**（`crates/utiny-ir/src/ssa/passes/cse.rs`）：增加有序 `ICmp` 规范化、平凡 `Phi` 折叠、`Const*` 值编号与 `Select` 规范化。
- **验证与隔离归因**：全程强制通过 `verify_ssa()`；在 Rust `serde` + `anyhow` `--release`（对比 `UTINY_CG_DISABLE_SSA_OPT=1` vs `0`）与 C11 `-O2` 上完成隔离归因定量对比。

### Track 8D：重语料扩展与覆盖率冲刺 `>= 89.0%`

- **ARM64 `qemu-aarch64-static` 仓外语料扩展（`4/4 → 6/6 PASS`、`0 SKIP`）**：
  - 新增仓外 **`libuv`**（`/tmp/utiny-corpus/libuv`）交叉编译与 `qemu-aarch64-static` 实跑；
  - 新增拉取仓外 **`zlib` 或 `sqlite3`**（存 `/tmp/utiny-corpus/`，记录上游精确版本与哈希，零入库第三方源码）；
  - 两者均对比 `aarch64-linux-gnu-gcc -O2` 输出达到 **`BYTE_IDENTICAL`**。
- **Nightly `rustc_codegen_utiny` 仓外语料扩展（`0 SKIP`）**：
  - 新增仓外 **`serde_json`（`1.0.157`）**（`debug` + `--release` 双模式），对比上游 `rustc` 达到 **`BYTE_IDENTICAL`**。
- **全工作区覆盖率提升至 `>= 89.0%` LH/LF**（较基线 `88.09%` 净增 `>= +0.91 pp`）：
  - 重点加固低覆盖模块：`crates/utiny-driver/src/outcomes.rs`、`crates/utiny-abi/src/header.rs`、`crates/utiny-driver/src/session.rs`、`crates/utiny-base/src/diagnostic_explain.rs`、`crates/utiny-db/src/queries.rs`、`crates/utiny-ir/src/ssa/module.rs`、`crates/utiny-driver/src/workspace/mod.rs`、`crates/utiny-backend-llvm/src/toolchain/resolve.rs`、`crates/utiny-frontend-c/src/c_v2/lower/global_init.rs`、`crates/utiny-bridge-python/src/ssa_lower/mod.rs` 等。

## 4. EARS 验收准则总表（`AC-W8-01..08`）

| ID | 归属 | EARS 准则 | 对应测试 ID / 证据 |
|---|---|---|---|
| `AC-W8-01` | 8A | WHEN 将 `verify.rs` 拆分为 `verify/{mod,cfg,module_checks,inst_checks,tests}.rs` 且将 `lower/stmt.rs` 拆分为 `lower/stmt/{mod,labels,local_init,inline_asm}.rs`, THEN `crates/*/src` 最大单文件 SHALL `<= 2,750` LOC，`plugins/*/src` SHALL `<= 2,500` LOC，`SRC_FILES <= 150`，`use super::*; = 0`，`*_fn.rs = 0`，且符号与测试计数 100% 守恒。 | `TEST-V2-W8-8A-*` + `wc -l` / 布局检查 |
| `AC-W8-02` | 8A | WHEN 在并行测试执行下调用 `probe_cache_dir_with(get_env, temp_dir)` 覆盖环境变量回退路径, THEN SHALL 完全消除 `probe_cache.rs` 对进程全局 `TMPDIR` 的并行竞态。 | `TEST-V2-W8-8A-01` |
| `AC-W8-03` | 8B | WHEN 完成 `c_v2` 索引化 `FileId`/`CSpan`、`Arc<PpLocation>`、无宏块零克隆直通、`resolve_include_with` 缓存与 FxHash `CachedHeaderProvider`、`CToken` 瘦身、`build_line_map` 优化、非活跃 `#if` 跳过、FxHash `ScopeStack` 及消除冗余 `src.to_owned()`, THEN `Linux v6.6.70` 24-TU `--emit obj -O2` 产物 SHALL 维持 `183,232 B` 逐字节一致，空闲加速比目标 SHALL 达到 `>= 1.5x–2.0x` vs Wave 5B（`52.394s`/`13.555s`；若部分达标须如实记录剖析瓶颈），且增量/并行（`--jobs N`）与 `--full --jobs 1` 严格等价。 | `TEST-V2-W8-8B-*` + 基准报告 |
| `AC-W8-04` | 8C | WHEN 在 `utiny-ir` 接入小函数 `InlinePass`、自然循环 `LicmPass`（复用 `pub(super) dce::is_side_effecting`）及增强 `cse.rs` 原地 GVN（有序 `ICmp` 规范化、平凡 `Phi` 折叠、`Const*` 值编号、`Select` 规范化）, THEN SHALL 全程通过 `verify_ssa()`、`inst.rs` 维持 `33/35`，并产出 Rust `serde`+`anyhow` `--release`（`UTINY_CG_DISABLE_SSA_OPT=1` vs `0`）与 C11 `-O2` 隔离归因实测数据。 | `TEST-V2-W8-8C-*` + 隔离归因报告 |
| `AC-W8-05` | 8D | WHEN 使用直出交叉构建编译仓外 `libuv`（`/tmp/utiny-corpus/libuv`）与拉取仓外 `zlib` 或 `sqlite3`（记录上游版本与哈希）并在 `qemu-aarch64-static` 实跑, THEN 与 `aarch64-linux-gnu-gcc -O2` 对比 SHALL 全部达到 `BYTE_IDENTICAL`（`6/6 PASS`、`0 SKIP`）。 | `TEST-V2-W8-8D-ARM64-*` |
| `AC-W8-06` | 8D | WHEN 使用 nightly `rustc_codegen_utiny` 构建并运行仓外 `serde_json`（`1.0.157`）的 `debug` 与 `--release` 模式, THEN 输出 SHALL 与上游 `rustc` 达到 `BYTE_IDENTICAL`（`0 SKIP`）。 | `TEST-V2-W8-8D-RUST-*` |
| `AC-W8-07` | 8D | WHEN 补强 `outcomes.rs`、`abi/header.rs`、`driver/session.rs`、`diagnostic_explain.rs`、`db/queries.rs`、`ir/ssa/module.rs`、`workspace/mod.rs`、`toolchain/resolve.rs`、`lower/global_init.rs`、`python/ssa_lower/mod.rs` 等低覆盖模块, THEN 全工作区 `llvm-cov` LH/LF SHALL 达到 `>= 89.0%`（产物存 `/tmp/utiny-w8*-lcov.info` 且清理 `target/llvm-cov-target`）。 | `TEST-V2-W8-8D-COV-*` + `llvm-cov` 报告 |
| `AC-W8-08` | 全局 | WHEN Wave 8 收口申请合入 `main`, THEN `Cargo.toml`/`Cargo.lock`/`plugins/rustc_codegen_utiny/Cargo.toml` 零变更（`71/71`）、`inst.rs = 33/35`、零入库第三方源码、仓内零遗留 `*.profraw`/`lcov.info`/`*.o`、`self-check.sh` `4/4 PASS`、五道发布门与每轨/终审独立只读审计 `0 P0 / 0 P1` 以及用户签核 SHALL 全部达成。 | 出口门禁与终审证据 |

## 5. 稳定测试 ID 登记（`TEST-V2-W8-*`）

- `TEST-V2-W8-8A-01`：`probe_cache_dir_with(get_env, temp_dir)` 依赖注入与无全局 `TMPDIR` 竞态验证
- `TEST-V2-W8-8A-*`：`verify/` 与 `lower/stmt/` 无损 DDD 拆分回归测试
- `TEST-V2-W8-8B-*`：`FileId`/`CSpan` 索引化诊断位置还原、`preproc` 无宏块直通/缓存/`#if` 跳过、`CToken` 瘦身、`ScopeStack` FxHash 确定性及增量/并行等价回归测试
- `TEST-V2-W8-8C-*`：`InlinePass`、`LicmPass`、`cse.rs` 原地 GVN 增强、语义等价与 `UTINY_CG_DISABLE_SSA_OPT` 隔离归因测试
- `TEST-V2-W8-8D-ARM64-*`：仓外 `libuv` 与 `zlib`/`sqlite3` `qemu-aarch64-static` 差分测试
- `TEST-V2-W8-8D-RUST-*`：仓外 `serde_json`（`1.0.157`）`debug`/`--release` 差分测试
- `TEST-V2-W8-8D-COV-*`：低覆盖核心模块边界与错误路径加固测试

## 6. 执行治理与出口门禁（Exit Gates）

1. **严格 R2 TDD**：每一新增行为或缺陷修复必须先写稳定测试 ID（`TEST-V2-W8-*`）保留红态输出，最小实现转绿后保留绿态输出。
2. **保护文件与仓外语料**：零修改 `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml`；零入库第三方源码；所有仓外语料隔离存 `/tmp/utiny-corpus/` 并记录上游版本与哈希。
3. **每轨完整验证**：
   - `cargo fmt --all -- --check`
   - `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`
   - `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`
   - `plugins/rustc_codegen_utiny` nightly 测试全量通过（`0 SKIP`）
   - `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w8*-lcov.info --fail-under-lines 80`（收尾清理 `target/llvm-cov-target`）
   - `bash scripts/self-check.sh`（`4/4 PASS`）
4. **独立只读审计**：每一轨（`8A / 8B / 8C / 8D`）完成后须通过独立只读审计达成 **`0 P0 / 0 P1`** 方可推进下一轨。
5. **终审与合入守卫**：Wave 8 全轨完成后须完成独立终审（`0 P0 / 0 P1`）、活体文档同步（本规格实测章节与 [INSTANCE.md](../project/INSTANCE.md)）并获得**用户签核**，此前严禁合入 `main`。

## 7. Track 8A 实测记录（2026-12-30）

### 7.1 无损 DDD 拆分明细与符号/测试守恒

- **拆分 1**：`crates/utiny-ir/src/ssa/verify.rs`（`2,945` LOC，`fn = 43`，`#[test] = 2`）→ `crates/utiny-ir/src/ssa/verify/`（净增 `+4` 文件；对外 API `utiny_ir::ssa::verify::{SsaCfg, verify_ssa}` 与 `utiny_ir::ssa::verify_ssa` 零变更）。
- **拆分 2**：`crates/utiny-frontend-c/src/c_v2/lower/stmt.rs`（`2,920` LOC，`fn = 51`，`#[test] = 0`）→ `crates/utiny-frontend-c/src/c_v2/lower/stmt/`（净增 `+3` 文件；`crates/utiny-frontend-c/src/c_v2/lower/expr/mod.rs:8` 导入 `use crate::c_v2::lower::stmt::expr_has_target_label;` 无需改动）。

| 模块 / 文件 | 拆分前 LOC | 拆分后 LOC | `fn` 计数 | `#[test]` 计数 |
|---|---:|---:|---:|---:|
| `crates/utiny-ir/src/ssa/verify.rs`（已移除） | `2,945` | — | `43` | `2` |
| `crates/utiny-ir/src/ssa/verify/mod.rs` | — | `617` | `18` | `0` |
| `crates/utiny-ir/src/ssa/verify/cfg.rs` | — | `176` | `5` | `0` |
| `crates/utiny-ir/src/ssa/verify/module_checks.rs` | — | `450` | `6` | `0` |
| `crates/utiny-ir/src/ssa/verify/inst_checks.rs` | — | `829` | `8` | `0` |
| `crates/utiny-ir/src/ssa/verify/tests.rs` | — | `916` | `6` | `2` |
| **`verify/` 小计（守恒）** | **`2,945`** | **`2,988`** | **`43` = `43`** | **`2` = `2`** |
| `crates/utiny-frontend-c/src/c_v2/lower/stmt.rs`（已移除） | `2,920` | — | `51` | `0` |
| `crates/utiny-frontend-c/src/c_v2/lower/stmt/mod.rs` | — | `1,011` | `14` | `0` |
| `crates/utiny-frontend-c/src/c_v2/lower/stmt/labels.rs` | — | `453` | `16` | `0` |
| `crates/utiny-frontend-c/src/c_v2/lower/stmt/local_init.rs` | — | `545` | `7` | `0` |
| `crates/utiny-frontend-c/src/c_v2/lower/stmt/inline_asm.rs` | — | `957` | `14` | `0` |
| **`lower/stmt/` 小计（守恒）** | **`2,920`** | **`2,966`** | **`51` = `51`** | **`0` = `0`** |

注：`lower/stmt/labels.rs` 中被 `lower/expr/mod.rs` 访问的 `push_local_labels` 与经 `lower/stmt/mod.rs` 重导出的 `expr_has_target_label` 设为 `pub(in crate::c_v2::lower)`；`lower/stmt/mod.rs` 以 `pub(super) use labels::expr_has_target_label;` 对外保持原签名与可见性。`crates/utiny-backend-llvm/src/toolchain/probe_cache.rs` 由 `1,303` LOC 增至 `1,386` LOC。

### 7.2 `probe_cache` `TMPDIR` 全局竞态根除（R2 TDD 与压测证据）

- **依赖注入重构**：`crates/utiny-backend-llvm/src/toolchain/probe_cache.rs` 提取 `probe_cache_dir_with(get_env, temp_dir)`（严格保持 `UTINY_TOOLCHAIN_CACHE_DIR` > `XDG_CACHE_HOME` > `HOME` > `temp_dir` + Unix `euid` 后缀 / 非 Unix 回退顺序与非空过滤语义），`probe_cache_dir()` 委托调用之。
- **消除全局环境变更**：`test_v2_w5_perf_01_cache_dir_fallback_priority` 与新增 `test_v2_w8_8a_01_probe_cache_dir_with_fallback_priority_no_env_race` 均通过 `probe_cache_dir_with` 覆盖全部 4 级回退优先级与空串过滤，零 `EnvGuard::set` / `TMPDIR` / `HOME` 进程全局变更。
- **残余 `EnvGuard::set` 审计**：文件中其余 8 处 `EnvGuard::set`（行 `859`、`897`、`974`、`1022`、`1052`、`1086`、`1109`、`1271`）均持有 `TEST_ENV_LOCK` 且仅修改 `UTINY_TOOLCHAIN_CACHE_DIR` / `UTINY_NO_TOOLCHAIN_CACHE`，**零**测试修改 `TMPDIR`、`XDG_CACHE_HOME` 或 `HOME`。
- **RED 态**（`/tmp/utiny-w8a-red.log`）：`cargo test --locked -p utiny-backend-llvm --lib test_v2_w8_8a_01` → 退出码 `101`，4 处 `error[E0425]: cannot find function probe_cache_dir_with in module super`。
- **GREEN 态**（`/tmp/utiny-w8a-green.log`）：`cargo test --locked -p utiny-backend-llvm --lib 'toolchain::probe_cache::tests'` → `7 passed; 0 failed; 0 ignored`（`0.05s`）。
- **20 轮并行压测**（`/tmp/utiny-w8a-race-stress.log`）：`cargo test --locked -p utiny-backend-llvm --lib toolchain:: -- --test-threads=8` 循环 20 轮 → **`20/20 PASS`**。

### 7.3 出口门禁与棘轮核验（2026-12-30）

| 门禁 / 棘轮项 | 阈值 | 实测值 | 日志 / 证据 | 结果 |
|---|---|---|---|---|
| `cargo fmt --all -- --check` | 退出码 `0` | 退出码 `0` | `/tmp/utiny-w8a-fmt.log` | PASS |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `0` warning | 退出码 `0`（`0` warning） | `/tmp/utiny-w8a-clippy.log` | PASS |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets` | `0` fail / `0` ignore | `137` suites / `1,051` passed / `0` failed / `0` ignored | `/tmp/utiny-w8a-tests.log` | PASS |
| `bash scripts/self-check.sh` | `4/4 PASS` | `4/4 PASS`（`PASS: self-check`） | `/tmp/utiny-w8a-selfcheck.log` | PASS |
| `crates/*/src` 文件数 | `<= 150` | `139`（`+7` 净增，`100,908` LOC） | `find crates -path '*/src/*.rs'` | PASS |
| `crates/*/src` 最大单文件 | `<= 2,750` LOC | `ast_bridge.rs = 2,725` LOC | `glob + splitlines` | PASS |
| `plugins/*/src` 文件数 / 最大单文件 | `<= 2,500` LOC | `8` files / `8,020` LOC（最大 `intrinsics.rs = 2,240` LOC） | `glob + splitlines` | PASS |
| `use super::*;` / `*_fn.rs` | `0` / `0` | `0` / `0` | `rg` / `find` | PASS |
| 保护文件 diff（`Cargo.toml` / `Cargo.lock` / `plugins/.../Cargo.toml` / `inst.rs`） | 空 | 空（`inst.rs = 33/35`） | `git diff main -- ...` | PASS |
| `rustup default` | `stable-x86_64-unknown-linux-gnu` | `stable-x86_64-unknown-linux-gnu (default)` | `rustup default` | PASS |

## 8. Track 8B 实测记录（2026-12-30）

### 8.1 Tier 1+2+3 落地明细与关键偏差说明

- **确定性 FxHash（零 `Cargo.lock` 变更）**：`crates/utiny-base/src/hash.rs` 已存在（含 `blake3_*` / `sha256_*` / `Sha256Builder`），故直接在其内追加 `FxHasher` / `FxBuildHasher`（`K = 0x517c_c1b7_2722_0a95`，seed `0`），移除 `preproc/lexer.rs` 中的 `PpStrBuildHasher` 与 `preproc/macro_expand.rs` 中的 `MacroBuildHasher`。因此 `crates/*/src` 源文件数为 **`139 → 140 <= 150`**（仅新增 `crates/utiny-frontend-c/src/c_v2/span.rs`）。
- **`preproc/` 优化**：`PpLocation` 数值字段由 `usize` 收窄为 saturating `u32`；新增 `set_expansion_from_arc` 与 `MacroDef.body_loc_arc` 复用 `Arc<PpLocation>`（保留 `Arc::make_mut` CoW 隔离语义）；函数式宏参数改为 `Arc<str>`；新增 `can_trigger_expansion` 无宏前缀/分块零克隆直通（`output.extend_from_slice`）；`CondFrame` 改为保存 `loc_idx: usize`；`CachedHeaderProvider.cache` 改用只查 `FxBuildHasher`；预计算 `quote_include_len` / `unified_include_dirs` 并缓存非 `#include_next` 解析结果（含 `Arc<LexedHeader>` 复用，`#include_next` **永不缓存**）。
- **`c_v2/` 优化**：新增 `c_v2/span.rs`（`FileId`、`CSpan`、`CTokenLoc`、`FileTable` 含 `Arc::ptr_eq` 单槽缓存、`FastScopeStack<V: Copy>` 两级 `FxBuildHasher` 映射 + undo trail + 排序去重 `find_similar_name`）；AST 全局由 `SourceSpan` 切换为 `Copy` `CSpan`，仅在诊断发射与 `lower/` 边缘惰性还原 `SourceSpan`；`TranslationUnit` 保存 `files: FileTable` 与按 `FileId` 索引的 `line_map: Vec<Vec<(u32, u32, u32)>>`（`build_line_map` 在单调有序时跳过排序）；`IntLit`/`FloatLit`/`CharLit`/`StringLit` 移除冗余 `raw: String`（仅保留 `is_non_decimal` / `imaginary`），删除 `lower/mod.rs` 中死函数 `is_imaginary_raw`，`decode_string_literal` 增加纯 ASCII 无反斜杠快速路径；为消除 `u128` 16B 对齐填充（`80B → <= 72B`），除 `Float`/`Str` 外同步装箱 `CTokenKind::Int(Box<IntLit>)`；`typedef_scopes` / `sym_scopes` / `tag_scopes` 切至 `FastScopeStack`（`check_parsed` 经 `to_root_btree()` 输出确定性 `BTreeMap`）；`adapters.rs` 处 `CSemaConfig.source_text` 改为 `Option<Arc<str>>` 消除整 TU `src.to_owned()`。
- **零随机哈希泄漏审计**：`include_resolve_cache`、`CachedHeaderProvider.cache` 与 `FileTable.index` 均为只查映射，无对外无序迭代；`FastScopeStack::to_root_btree` 与 `find_similar_name` 均显式排序；无残留剖析钩子或环境变量。

### 8.2 结构体 `size_of` 前后对比（x86_64 Linux）

| 结构体 | 优化前 | 优化后 | 断言 / 依据 |
|---|---:|---:|---|
| `PpLocation` | `56 B` | **`40 B`** | `preproc_v3.rs:1680`（RED 实测 `56`，GREEN `assert_eq!(..., 40)`） |
| `PpToken` | `88 B` | **`<= 72 B`**（字段布局 `72 B`） | `preproc_v3.rs:1686`（`PpLocation 40 + Arc<str> 16 + Option<Arc> 8 + 4×1B + 4B pad`） |
| `SourceSpan` → `CSpan` | `40 B` + heap `String` | **`12 B`**（`Copy`，零堆分配） | `c_v2/span.rs:329`（`assert_eq!(..., 12)`） |
| `CTokenLoc` | `56 B`（原 `PpLocation`） | **`20 B`**（`Copy`，零 `Arc`） | `c_v2/span.rs:330`（`assert_eq!(..., 20)`） |
| `CToken` | `144 B` | **`<= 72 B`**（字段布局 `64 B`） | `c_v2/span.rs:331`（未装箱 `IntLit` 时 `80 B`；装箱后 `CTokenKind 24 + CTokenLoc 20 + Arc<str> 16 + bool 1 + 3B pad`） |

### 8.3 空闲前后基准对比（冷构建 `--full`，零并发作业）

基准脚本：`bench_w8b.py`；原始日志：`/tmp/utiny-w8b-bench-before.log`、`/tmp/utiny-w8b-bench-after.log`、`/tmp/utiny-w8b-linux-{before,after1,after2}.log`。

| 基准项 | Wave 5B 基线 | BEFORE (`a710c5b`) | AFTER-1 (w8b) | AFTER-2 (w8b) | 加速比（vs W5B / vs BEFORE） | 产物与等价核验 |
|---|---:|---:|---:|---:|---|---|
| `Linux v6.6.70` 24-TU `-O2` `w=1` | `52.394s` | `39.294s` (`sum=39.260s`) | `36.142s` (`sum=36.106s`) | **`32.949s`** (`sum=32.908s`) | `1.45x` / `1.09x`（A1）；**`1.59x` / `1.19x`（A2）** | `24/24 PASS`，**`183,232 B`** |
| `Linux v6.6.70` 24-TU `-O2` `w=4` | `13.555s` | `10.856s` (`sum=41.717s`) | `9.310s` (`sum=36.205s`) | **`9.172s`** (`sum=34.683s`) | `1.46x` / `1.17x`（A1）；**`1.48x` / `1.18x`（A2）**（`sum` `1.20x`） | `24/24 PASS`，**`183,232 B`** |
| 单 TU `kernel/sysctl.c` `-O2`（3 次中位数） | — | `3.620s`（`3.951 / 3.564 / 3.620`） | **`3.268s`**（`3.529 / 3.268 / 3.154`） | `3.313s`（`3.148 / 3.439 / 3.313`） | vs BEFORE：`1.11x`（A1）/ `1.09x`（A2） | `31,432 B` 一致 |
| `musl v1.2.5` clean-merge `N=250` `-O0` `j=1` | — | `2.814s` | **`2.437s`** | `2.513s` | vs BEFORE：`1.15x`（A1）/ `1.12x`（A2） | `rc=0`，**`367,400 B`** |
| `musl v1.2.5` clean-merge `N=250` `-O0` `j=4` | — | `1.335s` | `1.285s` | **`1.278s`** | vs BEFORE：`1.04x`（A1/A2） | `rc=0`，**`367,400 B`** |

- **24-TU 逐字节 SHA256 与警告等价性**：Python 逐 TU 比对 `before` / `after1` / `after2` 全部 24 个 `.o` → **`mismatches=0, warn_diffs=0, total_bytes=183232`**。
- **目标达成诚实评估（R6）**：`w=1` 在 AFTER-2 达成 **`1.59x`** vs Wave 5B（AFTER-1 为 `1.45x`）；`w=4` 两轮分别为 `1.46x` / `1.48x` vs Wave 5B，距 `1.50x` 下界尚差 `0.02x–0.04x`（单次 wall-clock 抖动及残余后端/进程启动开销所致），如实记录不虚报。
- **说明**：`cargo fmt --all` 与 71 处 `clippy::clone_on_copy`（仅移除 `Copy` 类型 `CSpan` 上的冗余 `.clone()`）及测试文件 `c_parser_v3.rs:1551`（`bracket_pos as u32`）在 AFTER 基准采样后完成，无任何语义变动；随后已重新构建 `target/release/utiny` 并通过 `7/7` 仓外 C 语料验收。

### 8.4 R2 TDD、仓外 C 语料与出口门禁（2026-12-30）

- **RED 态**（`/tmp/utiny-w8b-red.log`）：3 项测试全部如期失败（`E0433/E0425` 缺失 `FxHasher`/`FxBuildHasher`；`E0432` 缺失 `c_v2::span` 类型；`preproc_v3` 断言 `PpLocation` 为 `56B != 40B`）。
- **GREEN 态**（`/tmp/utiny-w8b-green.log`）：3/3 全部通过（`utiny_base::hash::tests::test_v2_w8_perf_01_fx_hasher_deterministic`、`utiny_frontend_c::c_v2::span::tests::test_v2_w8_perf_01_cspan_file_table_and_fast_scope_stack`、`preproc_v3::test_v2_w8_perf_01_preproc_fast_path_and_include_cache_parity`）。
- **7 项仓外 C 语料**（`/tmp/utiny-w8b-corpus.log`）：`cjson`、`lz4`、`xxhash`、`expat`、`libuv`、`musl`、`busybox` → **`passed=7 failed=0`**。

| 门禁 / 棘轮项 | 阈值 | 实测值 | 日志 / 证据 | 结果 |
|---|---|---|---|---|
| `cargo fmt --all -- --check` | 退出码 `0` | 退出码 `0` | `/tmp/utiny-w8b-fmt.log` | PASS |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `0` warning | 退出码 `0`（`0` warning） | `/tmp/utiny-w8b-clippy.log` | PASS |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets` | `0` fail / `0` ignore | `137` suites / `1,054` passed / `0` failed / `0` ignored | `/tmp/utiny-w8b-tests.log` | PASS |
| ARM64 QEMU（`v2_w6_track6b_arm64` + `v2_w7_track7c_arm64`） | `4/4 PASS` / `0 SKIP` | `4/4 PASS` / `0 SKIP`（含 `cjson`/`lz4`/`xxhash`/`expat`/`mixed C11+C++20` `BYTE_IDENTICAL`） | `/tmp/utiny-w8b-arm64.log` | PASS |
| 仓外 C 语料（`v2-native-corpus.sh`） | `7/7 PASS` | `passed=7 failed=0` | `/tmp/utiny-w8b-corpus.log` | PASS |
| `bash scripts/self-check.sh` | `4/4 PASS` | `4/4 PASS`（`PASS: self-check`） | `/tmp/utiny-w8b-selfcheck.log` | PASS |
| `crates/*/src` 文件数 / 总 LOC | `<= 150` | `140` files / `101,456` LOC | `glob + splitlines` | PASS |
| `crates/*/src` 最大单文件 | `<= 2,750` LOC | `ast_bridge.rs = 2,725`（`sema/stmts.rs = 2,721`、`sema/decls.rs = 2,715`、`c_v2/mod.rs = 2,710`、`lower/expr/builtins.rs = 2,683`、`lower/mod.rs = 2,571`） | `glob + splitlines` | PASS |
| `plugins/*/src` 文件数 / 最大单文件 | `<= 2,500` LOC | `8` files / `8,020` LOC（最大 `intrinsics.rs = 2,240` LOC） | `glob + splitlines` | PASS |
| `use super::*;` / `*_fn.rs` | `0` / `0` | `0` / `0` | `rg` / `find` | PASS |
| 保护文件 diff（`Cargo.toml` / `Cargo.lock` / `plugins/.../Cargo.toml` / `inst.rs`） | 空 | 空（`inst.rs = 33/35`） | `git diff main -- ...` | PASS |
| `rustup default` / `/tmp/utiny-corpus/` | `stable-x86_64-unknown-linux-gnu` / 未改动 | `stable-x86_64-unknown-linux-gnu (default)` / 未改动 | `rustup default` / `ls -la` | PASS |

### 8.5 8B-fix 收口注（2026-12-30）

- **缺陷修复明细（零基准后代码修改）**：
  - **P1**（`crates/utiny-frontend-c/src/preproc/directives.rs:463-475`）：在 `pending_chunk.is_empty() && paren_depth == 0` 快速路径的 `self.output.extend_from_slice(&slice[..first_exp])` 与 `if first_exp == slice.len() { continue; }` **之前**，扫描 `&slice[..first_exp]` 更新 `paren_depth`（`(` `+1`，`)` `saturating_sub(1)`），彻底闭合跨 `#if`/`#endif` 指令时 `first_exp == slice.len()`（Case A）与 `0 < first_exp < slice.len()`（Case B）漏记括号深度导致函数式宏未展开的缺陷。
  - **P2-1**（`crates/utiny-frontend-c/src/c_v2/span.rs:144-147` + `crates/utiny-frontend-c/src/c_v2/lower/mod.rs:995-1013, 1938`）：在 `FileTable` 新增 `pub fn get(&self, path: &str) -> Option<FileId>`，在 `ModuleLowerer` 新增 `resolve_debug_loc_source_span(&self, span: &SourceSpan)`（`span.file` 为空时回退 `self.config.source_file.as_deref()`，保持与 `a710c5b` 完全一致），并将参数 `Inst::Store` 的 `DebugLoc` 恢复为基于 `sym.span` 解析（保留 `param_cspan` 供 `lower_vla_pointee_dims` 使用）。
  - **P2-2**（`crates/utiny-frontend-c/src/c_v2/parser/mod.rs:128-135`）：`build_line_map` 改为比较完整三元组 `(b, line, col) < (prev_b, prev_l, prev_c)`，使同字节偏移的去重顺序与 `a710c5b` 严格一致。
- **R2 TDD 证据**：
  - **RED**（`/tmp/utiny-w8b-fix-red.log`，`EXIT=101`）：新增 `preproc_v3::test_v2_w8_8b_fix_fast_path_paren_depth_across_directives`（覆盖 Case A、Case B、`#undef`/重定义验证 `paren_depth` 归零与 EOF 不平衡 `(`），如期在 Case A 失败：`Case A must expand M(1) instead of leaving raw M`。
  - **GREEN**（`/tmp/utiny-w8b-fix-green.log`，`EXIT=0`）：`preproc_v3::test_v2_w8_8b_fix_fast_path_paren_depth_across_directives`（`1/1 PASS`）与 `c_v2::span::tests::test_v2_w8_perf_01_cspan_file_table_and_fast_scope_stack`（含 `FileTable::get` 断言，`1/1 PASS`）全部通过。
- **修复后出口门禁与棘轮**：
  - `cargo fmt --all -- --check`：退出码 `0`（`/tmp/utiny-w8b-fix-fmt.log`，于发布构建与基准之前完成）。
  - `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`：退出码 `0`，`0` warning（`/tmp/utiny-w8b-fix-clippy.log`）。
  - `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`：**`137` suites / `1,055` passed / `0` failed / `0` ignored**（`/tmp/utiny-w8b-fix-tests.log`）。
  - `CARGO_INCREMENTAL=0 cargo build --release --locked --bin utiny`：退出码 `0`（`/tmp/utiny-w8b-fix-release.log`）。
  - `bash scripts/self-check.sh`：见 `/tmp/utiny-w8b-fix-selfcheck.log`（`4/4 PASS`）。
  - 棘轮：`crates/*/src = 140 <= 150`（`101,490` LOC，最大 `ast_bridge.rs = 2,725 <= 2,750`，`lower/mod.rs = 2,591`）；`plugins/*/src = 8`（`8,020` LOC，最大 `intrinsics.rs = 2,240 <= 2,500`）；`use super::*; = 0`；`*_fn.rs = 0`；保护文件 diff vs `main` 为空（`inst.rs = 33/35`）；`rustup default = stable-x86_64-unknown-linux-gnu`。
- **修复后空闲 `Linux v6.6.70` 24-TU `-O2` 抽检**（`/tmp/utiny-w8b-fix-bench.log`）：
  - `w=1`：`24/24 PASS`，`wall=36.195s`（`sum=36.157s`，`tu_s=0.66`），**`183,232 B`**（vs W5B `1.45x` / vs BEFORE `1.09x`）。
  - `w=4`：`24/24 PASS`，`wall=8.992s`（`sum=34.700s`，`tu_s=2.67`），**`183,232 B`**（vs W5B **`1.51x`** / vs BEFORE **`1.21x`**）。
  - 逐 TU SHA256 与警告比对 `/tmp/utiny-w8b-linux-before.log`：**`tus=24 mismatches=0 warn_diffs=0`**；采样后无任何代码修改。

## 9. Track 8C 实测记录（2026-12-30）

### 9.1 落地明细与零新增 `Inst` 变体约束

- **`dce::is_side_effecting` 复用**（`crates/utiny-ir/src/ssa/passes/dce.rs:32`，`163` LOC）：提升为 `pub(super) fn is_side_effecting(inst: &Inst) -> bool`，作为全 33 个 `Inst` 变体的唯一穷举副作用真相源（零 wildcard、零重复实现）。
- **小函数内联 `InlinePass`**（`crates/utiny-ir/src/ssa/passes/inline.rs`，`458` LOC，`+1` 文件 → `141`）：
  - 严格限定：`Linkage::Internal`、`!is_declaration`、`!variadic`、`section.is_none()`、`!is_noreturn`、`callee_id != caller_id`、`calling_conv` 与实参/返回值类型严格匹配、零 `byval_align` 参数、`1..=4` 可达块、`<= 32` 总指令、`>= 1` 可达 `Term::Ret`、零 `Call`/`CallIndirect`/`Alloca`/`InlineAsm`/`VaArg`/`VaCtl`/`Term::CallBr`/`Term::Trap`；单调用者增量上限 `MAX_INLINES_PER_CALLER = 16`、`MAX_CALLER_GROWTH_INSTS = 256`（按单次 `InlinePass::run_on_module` 调用计数）。
  - 单块直接原位 splice（零 CFG 拆分）；多块拆分 `call_bb` → `cloned_entry..cont_bb`，重写原后继（含自环 `call_bb`）`Phi` 前驱并同步 `Term::CallBr` 的 `ValueKind::CallBrResult` 归属块，单返回直代、多返回插入 `Phi`；**DWARF 安全**：所有克隆指令的 `debug_loc` 与 `span` 强制重写为调用点位置（不泄漏 callee `DISubprogram`）。修改后调用 `compact_function(caller, None)`。
- **自然循环 LICM `LicmPass`**（`crates/utiny-ir/src/ssa/passes/licm.rs`，`287` LOC，`+1` 文件 → `142`）：
  - 基于 `SsaCfg` 支配关系识别自然循环（按 `(loop_blocks.len(), header.0)` 内→外排序），仅对唯一可达外部前驱（`outside_preds.len() == 1` 且 `header != cfg.entry`）执行外提：复用 `Term::Br(header)` preheader，或在确认存在 `>= 1` 条可外提指令且外部前驱非 `Term::CallBr` 时惰性创建 `ph_bb`（重写前驱全部 `header` 目标边及 `header` `Phi` 入边，并重建 `SsaCfg` 支持嵌套循环跨轮外提）。
  - `is_hoistable` 严格排除 `is_side_effecting`（含 `Load`/`Store`/`Call`/`SDiv`/`UDiv`/`SRem`/`URem`/`Alloca { count: Some(_) }`/`InlineAsm` 等）、`Phi`、`Alloca`、`FpToSI`/`FpToUI`、`FDiv`/`FRem` 及操作数来自 `ValueKind::CallBrResult` 的指令。修改后调用 `compact_function(func, None)`。
- **原地支配树 GVN 增强 `CsePass`**（`crates/utiny-ir/src/ssa/passes/cse.rs`，`498` LOC，`0` 新文件）：
  - 有序 `ICmp` 规范化：`Sgt ≡ Slt`、`Sge ≡ Sle`、`Ugt ≡ Ult`、`Uge ≡ Ule`（交换 `(lhs, rhs)` 共享规范 tag）；
  - 平凡 `Phi` 折叠：`phi(x, x) -> x` 与 `phi(self, x) -> x`（经 `val_dominates_block` 严格检查支配关系，保守排除 `ValueKind::CallBrResult`），并支持同块等价 `Phi`（排序后 `(pred, val)` 一致）去重；
  - 常量值编号：`ConstInt` / `ConstFloat`（按完整 `bits: u128` 区分，**`+0.0` 与 `-0.0` 绝不混淆**）/ `ConstNull` / `ConstAddr`；
  - 平凡 `Select(cond, x, x) -> x`。
- **管线接线**（`crates/utiny-ir/src/ssa/passes/mod.rs`、`crates/utiny-ir/src/ssa/mod.rs`）：导出 `InlinePass`、`LicmPass`；`PassManager::for_opt_level(>= 1)`（`max_rounds = 4`）顺序为 `[SimplifyCfgPass, SroaPass, Mem2RegPass, InstCombinePass, ConstPropPass, CsePass, LicmPass, DcePass, InlinePass]`。
- **受影响既有测试同步调整（均源自新优化按预期生效）**：
  - `tests/native_m2_c_llvm_ir.rs:2108-2126`（`test_v2_w4_vla_2d_01_multidim_native_diff_and_loop_reclaim`）：`static void record_cleanup(int *p)`（4 条指令叶函数）被 `InlinePass` 内联并折叠常量 `7` 到 `call void @llvm.stackrestore.p0` 之前；断言更新为允许在 `run_vla_tests` 中出现 `call void @record_cleanup` 或内联的 `ptr @g_cleanup_seen` 访存且严格先于 `stackrestore`，与 `clang-18` 差分执行一致通过。
  - `crates/utiny-ir/tests/ssa_passes.rs:6234, 6240`（`test_v2_w7_cse_01_dominator_scoped_and_sibling_safety`）：原 `Select(eq2, sum2, sum1)` 在 `sum2 -> sum1` 后被新平凡 `Select` 折叠消除导致 `eq1` 死掉被 DCE 清除（`ICmp::Eq = 0`）；将 `else_val` 改为 `a`（保留 `sum2 -> sum1` 与 `eq2 -> eq1` 可观测性）并消除未使用变量 `sum1` 警告。

### 9.2 R2 TDD、隔离归因与跨语料实测（2026-12-30）

- **RED 态**（`/tmp/utiny-w8c-red.log`，`EXIT=101`）：在 `crates/utiny-ir/tests/ssa_passes.rs` 新增 `TEST-V2-W8-OPT-01..03`，如期因缺失 `utiny_ir::ssa::InlinePass` 与 `utiny_ir::ssa::LicmPass`（`E0432`）失败。
- **GREEN 态**（`/tmp/utiny-w8c-green.log`，`EXIT=0`）：`test_v2_w8_opt_01_inline_small_internal_leaf_and_guards`、`test_v2_w8_opt_02_licm_hoists_pure_loop_invariants_and_guards`、`test_v2_w8_opt_03_cse_gvn_ordered_icmp_trivial_phi_and_const_vn` **`3/3 PASS`**（`0.02s`）。
- **Nightly `rustc_codegen_utiny` 隔离归因**（`/tmp/utiny-w8c-plugin.log`，`serde` + `anyhow` `--release`）：
  - 全量插件测试 **`19/19 PASS` / `0 failed` / `0 ignored` / `0 SKIP`**（`55.87s`）；`stdout_bytes=773`（`BYTE_IDENTICAL`）；`debug_allocas=27,439`。
  - 同一 `rustc --release` MIR 隔离对比：Track 7B/7D 为 `28,375 → 10,977`（`delta=17,398`，`-61.3%`）；**Track 8C 为 `no_opt_allocas=28,375 → release_allocas=10,952`（`delta=17,423`，`-61.4%`，净多消除 `25` 个 alloca）**。
- **空闲 `Linux v6.6.70` 24-TU `--std gnu11 --emit obj --opt-level 2 --full`**（`/tmp/utiny-w8c-linux.log`，只读源树拷贝隔离执行，未改动 `/tmp/utiny-corpus/`）：
  - `w=1`：`24/24 PASS`，`wall=35.598s`（`sum=35.506s`，`tu_s=0.67`），**`183,544 B`**（vs Track 8B-fix `36.195s` 缩短 `0.597s`，vs Wave 5B `52.394s` 为 **`1.47x`**）。
  - `w=4`：`24/24 PASS`，`wall=9.390s`（`sum=35.999s`，`tu_s=2.56`），**`183,544 B`**（vs Track 8B-fix `8.992s` `+0.398s`，vs Wave 5B `13.555s` 为 **`1.44x`**）。
  - **`w=1` vs `w=4` 严格等价**：24 个 `.o` SHA256 逐字节一致、`warn_diffs=0`；相对 Track 8B-fix（`183,232 B`）净差 **`+312 B`（`+0.17%`）**（部分 TU 经折叠收缩如 `kernel/sysctl.c -264 B`、`lib/dump_stack.c -64 B`、`arch/x86/entry/common.c -64 B`、`arch/x86/kernel/i8259.c -48 B`，部分 TU 因小叶函数内联复制略增如 `mm/mprotect.c +136 B`、`fs/fsopen.c +104 B`、`arch/x86/kernel/cpu/centaur.c +104 B`、`fs/anon_inodes.c +96 B`、`fs/proc/cpuinfo.c +96 B`、`init/calibrate.c +80 B`；注：本次临时脚本直接从 kbuild `.cmd` 构造 `-mcmodel=kernel` manifest，故与 Track 8B-fix 未留存 manifest 的 SHA256 不逐字节同源，如实记录不虚报）。
- **注（R6）**：`SsaFunction` 尚未建模 `__attribute__((noinline))`，当前 `InlinePass` 依据 `Linkage::Internal` 与大小/叶函数/栈自由守卫决策（已通过 `7/7` 仓外 C 语料、`4/4` ARM64、`19/19` nightly 插件及 `24/24` Linux 内核 TU 验证）。

### 9.3 出口门禁与棘轮核验（2026-12-30）

| 门禁 / 棘轮项 | 阈值 | 实测值 | 日志 / 证据 | 结果 |
|---|---|---|---|---|
| `cargo fmt --all -- --check` | 退出码 `0` | 退出码 `0` | `/tmp/utiny-w8c-fmt.log` | PASS |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `0` warning | 退出码 `0`（`0` warning） | `/tmp/utiny-w8c-clippy.log` | PASS |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets` | `0` fail / `0` ignore | **`137` suites / `1,058` passed / `0` failed / `0` ignored** | `/tmp/utiny-w8c-tests.log` | PASS |
| ARM64 QEMU（`v2_w6_track6b_arm64` + `v2_w7_track7c_arm64`） | `4/4 PASS` / `0 SKIP` | **`4/4 PASS` / `0 SKIP`**（`cjson 873 B` / `lz4 402 B` / `xxhash 726 B` / `mixed C11+C++20 80 B` / `expat 1,379 B` 全 `BYTE_IDENTICAL`） | `/tmp/utiny-w8c-arm64.log` | PASS |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`） | `19/19 PASS` / `0 SKIP` | **`19/19 PASS` / `0 SKIP`**（`no_opt=28,375 → opt=10,952`，`delta=17,423`，`773 B` `BYTE_IDENTICAL`） | `/tmp/utiny-w8c-plugin.log` | PASS |
| 仓外 C 语料（`v2-native-corpus.sh`） | `7/7 PASS` | **`passed=7 failed=0`**（`cjson`/`lz4`/`xxhash`/`expat`/`libuv`/`musl`/`busybox`） | `/tmp/utiny-w8c-corpus.log` | PASS |
| `Linux v6.6.70` 24-TU `-O2`（`w=1` / `w=4`） | `24/24 PASS` | `w=1 35.598s` / `w=4 9.390s` / `183,544 B`（`w=1 == w=4`，`warn_diffs=0`） | `/tmp/utiny-w8c-linux.log` | PASS |
| `bash scripts/self-check.sh` | `4/4 PASS` | **`4/4 PASS`**（`PASS: self-check`） | `/tmp/utiny-w8c-selfcheck.log` | PASS |
| `crates/*/src` 文件数 / 总 LOC | `<= 150` | **`142`** files / `102,349` LOC | `glob + splitlines` | PASS |
| `crates/*/src` 最大单文件 | `<= 2,750` LOC | `ast_bridge.rs = 2,725`（`sema/stmts.rs = 2,721`、`sema/decls.rs = 2,715`、`c_v2/mod.rs = 2,710`） | `glob + splitlines` | PASS |
| `plugins/*/src` 文件数 / 最大单文件 | `<= 2,500` LOC | `8` files / `8,020` LOC（最大 `intrinsics.rs = 2,240` LOC） | `glob + splitlines` | PASS |
| `use super::*;` / `*_fn.rs` | `0` / `0` | `0` / `0` | `rg` / `find` | PASS |
| 保护文件 diff（`Cargo.toml` / `Cargo.lock` / `plugins/.../Cargo.toml` / `inst.rs`） | 空 | 空（`inst.rs = 33/35`） | `git diff main -- ...` | PASS |
| `rustup default` / `/tmp/utiny-corpus/` | `stable-x86_64-unknown-linux-gnu` / 未改动 | `stable-x86_64-unknown-linux-gnu (default)` / 未改动 | `rustup default` | PASS |

## 10. Track 8D 实测记录（2026-12-30）

### 10.1 仓外重语料扩展（`zlib v1.3.1`、`libuv` ARM64、`serde_json 1.0.157`）

- **`zlib v1.3.1` 拉取与仓外脚本接线（零入库第三方源码）**：
  - `scripts/corpus/fetch-corpus.sh` 新增 `zlib`（固定上游 `https://github.com/madler/zlib.git` tag `v1.3.1`，`ZLIB_REF=51b7f2abdade71cd9bb0e7a373ef2610ec6f9daf`），已拉取至 `/tmp/utiny-corpus/zlib` 并核验 `git -C /tmp/utiny-corpus/zlib rev-parse HEAD` == `51b7f2abdade71cd9bb0e7a373ef2610ec6f9daf`。
  - `scripts/acceptance/v2-native-corpus.sh` 新增 `zlib` 项（`deflate.c`，`include_dirs=[]`），重建 release `utiny` 后实跑 `cjson lz4 xxhash expat libuv musl busybox zlib` → **`passed=8 failed=0`**（`/tmp/utiny-w8d-corpus.log`）。
- **ARM64 `qemu-aarch64-static` 扩展（`tests/v2_w8_track8d_arm64.rs`，`4/4 → 6/6 PASS` / `0 SKIP`）**：
  - `TEST-V2-W8-ARM64-01`（`libuv`，35 个 Linux/Unix C TUs，`-D_GNU_SOURCE -D_POSIX_C_SOURCE=200112 -D_FILE_OFFSET_BITS=64 -D_LARGEFILE_SOURCE`，`-lpthread -ldl -lrt`，确定性事件循环/timer/idle/prepare/check/async/mutex/cond/rwlock/queue_work/strscpy/ip4/version/err 驱动）：`ELF64 EM_AARCH64 (183)`、`rc=0`、**`BYTE_IDENTICAL`**（`bytes=268`, `utiny=36.267s`, `gcc=9.754s`）。
  - `TEST-V2-W8-ARM64-02`（`zlib v1.3.1`，11 个核心 C TUs + 含 `gzguts.h` 头文件，`compress2`/`uncompress` level `0/1/6/9`、17B 流式切片、raw `-15`、gzip `15+16`、preset dict、`Z_DATA_ERROR`/`Z_BUF_ERROR`）：`ELF64 EM_AARCH64 (183)`、`rc=0`、**`BYTE_IDENTICAL`**（`bytes=1,080`, `utiny=8.447s`, `gcc=5.248s`）。
  - **真 Bug 修复（R2 TDD）**：`zlib` 暴露 `ExternDecl` `[0 x i8]` 与 `External` `[N x i8]` 链接失败（`/tmp/utiny-w8d-red-arm64.log`）。在 `crates/utiny-ir/src/ssa/linker.rs` 新增 `is_compatible_incomplete_array` 与 `resolve_global_slot` 统一同元素类型不完整数组声明/定义，并在 `crates/utiny-ir/tests/ssa_ir_v3.rs` 新增 `test_v2_w8_8d_link_incomplete_array_extern_global`（GREEN）。
  - 全量 ARM64 门禁（`/tmp/utiny-w8d-arm64.log`）：`v2_w6_track6b_arm64` + `v2_w7_track7c_arm64` + `v2_w8_track8d_arm64` → **`6/6 PASS` / `0 SKIP`**（`exe`/`cdylib`/`cjson 873 B`/`lz4 402 B`/`xxhash 726 B`/`mixed C11+C++20 80 B`/`expat 1,379 B`/`zlib 1,080 B`/`libuv 268 B` 全 `BYTE_IDENTICAL`）。
- **Nightly `rustc_codegen_utiny` 仓外 `serde_json 1.0.157`（`19/19 → 20/20 PASS` / `0 SKIP`）**：
  - `plugins/rustc_codegen_utiny/tests/codegen_e2e.rs` 新增 `test_v2_w8_rust_01_external_serde_json_debug_release_differential`（离线引用 `/opt/cargo/registry/src/index.crates.io-*` 中 `serde_json-1.0.157` / `itoa-1.0.19` / `zmij-1.0.23` / `memchr-2.8.4` 及 `/tmp/utiny-corpus/rust/serde/`；零修改仓库依赖清单或 `/tmp/utiny-corpus/`）。
  - **真 Bug 修复（RED `/tmp/utiny-w8d-red-rust.log` → GREEN `/tmp/utiny-w8d-green-rust.log`）**：
    - `plugins/rustc_codegen_utiny/src/constant.rs`：`is_internal_simd_sym` 改用 `effective_visibilities(()).is_exported(local_def_id)`（放行 crate 私有 SIMD 跨 CGU 调用，继续拒绝导出 `pub fn` SIMD 边界）。
    - `plugins/rustc_codegen_utiny/src/lower/term.rs`：实现 `lower_inline_asm`（`zmij` 编译器屏障，`e→k, r→q, x→w, l→b, h→h` 修饰符与 `~{memory}`）；对 `tcx.is_foreign_item(inst.def_id())` 拦截 `ExternAbi::LlvmIntrinsic`。
    - `plugins/rustc_codegen_utiny/src/intrinsics.rs`：新增 `lower_llvm_intrinsic`（`sse2`/`ssse3`/`avx2` `pmulhu.w`、`pshuf.b`、`psll`/`psrl`）、`simd_{lt,le,gt,ge,add,sub,mul,shl,shr,extract,insert}`；`ordering_from_generic` 改为直接解码 `ValTree`（`try_to_leaf`/`try_to_branch` + `parse_ordering_const`），根除 `memchr` 下 `Debug` 格式化触发的 `trimmed_def_paths` ICE，并移除未使用 `Size` 导入（0 编译警告）。
  - **定量实测（`/tmp/utiny-w8d-plugin.log`，`+nightly-2026-12-28`，`20 passed; 0 failed; 0 ignored; 0 warnings`，`110.64s`）**：
    - `serde_json`：`debug_allocas=53,155`、`release_allocas=13,296`、`stdout_bytes=697`（`debug`/`release` 均 `BYTE_IDENTICAL`）；隔离归因 `serde_json_iso_no_opt_allocas=47,701 → serde_json_iso_opt_allocas=13,296`（`delta=34,405`，`-72.1%`）。
    - `serde+anyhow`：`debug_allocas=27,439`、`release_allocas=10,952`、`stdout_bytes=773`（`BYTE_IDENTICAL`）；隔离归因 `28,375 → 10,952`（`delta=17,423`，`-61.4%`）。

### 10.2 `P2-4` 断言收紧与全工作区覆盖率提升（`8D-fix` 前初测表：`88.09% → 89.03%` LH/LF，已被 §10.3 / §10.5 取代）

> **注（`P2-N2`）**：本节表格保留 `8D-fix` 之前的 Track 8D 初测快照（`89.03%`，`/tmp/utiny-w8d-lcov.info`）；因该轮包含 `--no-clean` 陈旧 `.profraw` 合并且测于 `abi.rs` 压缩前，**已被取代**。干净重跑的 `8D-fix` 最终基线（**`89.02%`**，`66,510/74,710`，DA **`89.75%`**，`/tmp/utiny-w8d-fix-lcov.info`）请以 **§10.3 / §10.5** 为准。

- **Track 8C `P2-4` 收紧**：`tests/native_m2_c_llvm_ir.rs:2112-2124` 改为精确匹配内联 `g_cleanup_seen += 7` 的相邻三指令序列（`load i32, ptr @g_cleanup_seen` → `add i32 ..., 7` → `store i32 ..., ptr @g_cleanup_seen`），避免误命中函数返回处的 `load`。
- **低覆盖加固（零空壳/伪覆盖）**：新增 `tests/v2_w8_track8d_coverage.rs`（`cov_01..11`，其中 `cov_07..10` 直调 `Session` 进程内插桩）、`crates/utiny-backend-llvm/src/toolchain/resolve.rs` / `crates/utiny-driver/src/workspace/mod.rs` / `crates/utiny-driver/src/outcomes.rs` / `crates/utiny-bridge-go/src/abi.rs` 单测，以及 `crates/utiny-frontend-kit/tests/frontend_kit_contract.rs` 断言补强。
- **覆盖率总表**（`/tmp/utiny-w7-p2-lcov.info` → `/tmp/utiny-w8d-lcov.info`，`target/llvm-cov-target` 已清理）：

| 范围 / 模块 | Wave 7 P2 基线 | Track 8D 实测 | 净增 |
|---|---|---|---|
| **全工作区 LH/LF** | `65,426 / 74,273`（`88.09%`） | **`66,550 / 74,747`（`89.03%`）** | **`+0.95 pp`** |
| **全工作区 DA** | `65,066 / 73,247`（`88.83%`） | **`66,166 / 73,714`（`89.76%`）** | **`+0.93 pp`** |
| `crates/utiny-driver/src/outcomes.rs` | `15 / 53`（`28.30%`） | `69 / 69`（`100.00%`） | `+71.70 pp` |
| `crates/utiny-abi/src/header.rs` | `38 / 55`（`69.09%`） | `55 / 55`（`100.00%`） | `+30.91 pp` |
| `crates/utiny-base/src/diagnostic_explain.rs` | `66 / 91`（`72.53%`） | `90 / 91`（`98.90%`） | `+26.37 pp` |
| `crates/utiny-db/src/queries.rs` | `94 / 125`（`75.20%`） | `125 / 125`（`100.00%`） | `+24.80 pp` |
| `crates/utiny-ir/src/ssa/module.rs` | `141 / 182`（`77.47%`） | `182 / 182`（`100.00%`） | `+22.53 pp` |
| `crates/utiny-driver/src/session.rs` | `144 / 199`（`72.36%`） | `180 / 199`（`90.45%`） | `+18.09 pp` |
| `crates/utiny-frontend-kit/src/token_stream.rs` | `49 / 60`（`81.67%`） | `59 / 60`（`98.33%`） | `+16.67 pp` |
| `crates/utiny-driver/src/workspace/mod.rs` | `266 / 338`（`78.70%`） | `367 / 390`（`94.10%`） | `+15.40 pp` |
| `crates/utiny-cli/src/commands.rs` | `272 / 336`（`80.95%`） | `322 / 336`（`95.83%`） | `+14.88 pp` |
| `crates/utiny-frontends/src/registry.rs` | `65 / 81`（`80.25%`） | `74 / 81`（`91.36%`） | `+11.11 pp` |
| `crates/utiny-backend-llvm/src/toolchain/resolve.rs` | `396 / 497`（`79.68%`） | `474 / 535`（`88.60%`） | `+8.92 pp` |
| `crates/utiny-frontend-c/src/preproc/directives.rs` | `844 / 1,042`（`81.00%`） | `1,000 / 1,133`（`88.26%`） | `+7.26 pp` |
| `crates/utiny-driver/src/workspace/capture.rs` | `569 / 708`（`80.37%`） | `613 / 708`（`86.58%`） | `+6.21 pp` |
| `crates/utiny-bridge-go/src/abi.rs` | `637 / 785`（`81.15%`） | `785 / 899`（`87.32%`） | `+6.17 pp` |
| `crates/utiny-bridge-python/src/ssa_lower/mod.rs` | `1,012 / 1,243`（`81.42%`） | `1,044 / 1,243`（`83.99%`） | `+2.57 pp` |
| `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs` | `1,399 / 1,720`（`81.34%`） | `1,415 / 1,715`（`82.51%`） | `+1.17 pp` |

注：顺带观察到 `crates/utiny-frontend-c/src/c_v2/lower/global_init.rs:2051-2058` 在非常量表达式 `int g = 1; int *p = (int *)(g * 2);` 上静默回退 `GlobalInit::ZeroInit` 而未发诊断；不在本轨修改语义，留作后续跟进项（R6）。

### 10.3 出口门禁与棘轮核验（2026-12-30，已通过 0 P0/0 P1 终审并合入 main）

| 门禁 / 棘轮项 | 阈值 | 实测值 | 日志 / 证据 | 结果 |
|---|---|---|---|---|
| `cargo fmt --all -- --check` | 退出码 `0` | 退出码 `0` | `/tmp/utiny-w8d-fix-fmt.log` | PASS |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings` | `0` warning | 退出码 `0`（`0` warning） | `/tmp/utiny-w8d-fix-clippy.log` | PASS |
| `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets` | `0` fail / `0` ignore | **`139` suites / `1,076` passed / `0` failed / `0` ignored** | `/tmp/utiny-w8d-fix-tests.log` | PASS |
| ARM64 QEMU（`v2_w6_track6b_arm64` + `v2_w7_track7c_arm64` + `v2_w8_track8d_arm64`） | `6/6 PASS` / `0 SKIP` | **`6/6 PASS` / `0 SKIP`** | `/tmp/utiny-w8d-fix-arm64.log` | PASS |
| Nightly `rustc_codegen_utiny`（`+nightly-2026-12-28`） | `22/22 PASS` / `0 SKIP` | **`22/22 PASS` / `0 SKIP` / `0` warning**（`188.08s`） | `/tmp/utiny-w8d-fix-plugin.log` | PASS |
| 仓外 C 语料（`v2-native-corpus.sh` 8 语料） | `8/8 PASS` | **`passed=8 failed=0`**（`cjson`/`lz4`/`xxhash`/`expat`/`libuv`/`musl`/`busybox`/`zlib`） | `/tmp/utiny-w8d-corpus.log` | PASS |
| `cargo llvm-cov`（全工作区 LH/LF） | `>= 89.0%` | **`89.02%`**（`66,510/74,710`，DA **`89.75%`** `66,127/73,677`，`target/llvm-cov-target` 已删） | `/tmp/utiny-w8d-fix-lcov.info` | PASS |
| `bash scripts/self-check.sh` | `4/4 PASS` | **`4/4 PASS`** | `/tmp/utiny-w8d-fix-selfcheck.log` | PASS |
| `crates/*/src` 文件数 / 总 LOC | `<= 150` | **`142`** files / `102,616` LOC | `glob + splitlines` | PASS |
| `crates/*/src` 最大单文件 | `<= 2,750` LOC | `crates/utiny-bridge-go/src/abi.rs = 2,727`（`ast_bridge.rs = 2,725`、`sema/stmts.rs = 2,721`） | `wc -l` / `glob` | PASS |
| `plugins/*/src` 文件数 / 最大单文件 | `<= 2,500` LOC | `8` files / `8,513` LOC（最大 `intrinsics.rs = 2,456` LOC） | `glob + splitlines` | PASS |
| `use super::*;` / `*_fn.rs` / `rustc-ice-*.txt` | `0` / `0` / `0` | `0` / `0` / `0` | `rg` / `find` | PASS |
| 保护文件 diff（`Cargo.toml` / `Cargo.lock` / `plugins/.../Cargo.toml` / `inst.rs`） | 空 | 空（`inst.rs = 33/35`） | `git diff main -- ...` | PASS |
| `rustup default` / `target/llvm-cov-target` | `stable` / 不存在 | `stable-x86_64-unknown-linux-gnu (default)` / `ABSENT` | `rustup default` / `test -e` | PASS |

### 10.5 8D-fix 收口注（2026-12-30）

- **R6 `SimdVector` 边界策略（`plugins/rustc_codegen_utiny/src/constant.rs`）**：将 `has_library_output` 拆分为 `has_rlib_output` 与 `has_foreign_library_output`：
  - 外部库产物（`cdylib`/`dylib`/`staticlib`/`proc-macro`）同时拒绝 `is_exported` 与 `is_reachable_non_generic` 的 `SimdVector` 符号（新增 `test_v2_w8_8d_fix_foreign_dylib_rejects_reachable_simd_helper` 验证 `--crate-type=dylib` 拒绝 `#[inline] pub fn` 调用的私有 SIMD helper，且同源码 `--crate-type=rlib` 放行）。
  - `rlib` 产物拒绝导出（`pub fn`）、`extern` 与 reify fn-ptr 的 `SimdVector` 符号，仅在同质 `-Zcodegen-backend=rustc_codegen_utiny` Cargo 构建图下放行仅经 `#[inline]`/泛型 MIR 可达的私有（`!is_exported`）`CanonAbi::Rust` helper（例如 `zmij::to_bcd_4x4`）；混用 `rustc_codegen_utiny` `.rlib` 与 stock `rustc_codegen_llvm` 下游 crate 不受支持，跨 crate 直接调用仍由 `crate_defined_fns` 闭环拒绝。
- **`P1-1` 内联汇编加固（`plugins/rustc_codegen_utiny/src/lower/term.rs`）**：拒绝 `InlineAsmOptions::RAW` 与 `InlineAsmOptions::MAY_UNWIND`；校验 `InOut` 输入/输出位宽一致；修饰符白名单 `'e'|'r'|'x'|'l'|'h'` 遇未知修饰符即 `fatal`；未声明 `PRESERVES_FLAGS` 时发射 `~{dirflag},~{fpsr},~{flags}`。`test_v2_w8_8d_fix_inline_asm_flags_clobber_and_fail_closed` 覆盖上述 5 类用例（Case 4/5 兼容 `rustc` 前端早拒及后端防御式 `fatal`）。
- **`P2-1` 链接器不完整数组 rank 同步（`crates/utiny-ir/src/ssa/linker.rs`）**：在 `resolve_global_slot` 修复 `g_is_incomplete_arr` 情形下 `linkage_rank` 提升，并在 Pass 2 使用 `global_overrides` 将胜出者的 `linkage`/`ty` 盖回重定位全局；`test_v2_w8_8d_link_incomplete_array_extern_global` 已补齐 `ExternDecl [0 x i8]` + `ExternWeak [4 x i8]` 双向顺序断言（RED `/tmp/utiny-w8d-fix-p21-red.log` → GREEN）。
- **`P2-2` 重叠拷贝安全**：`plugins/rustc_codegen_utiny/src/intrinsics.rs:1750` `simd_insert` 初始 `Inst::Memcpy` 置 `allow_overlap: true`（文件保持 `2,456 <= 2,500` LOC）。
- **`P2-3` 干净全套门禁**：`/tmp/utiny-w8d-fix-plugin.log`（`22/22`）与 `/tmp/utiny-w8d-fix-arm64.log`（`6/6`）在全部插件与 crate 源码编辑完成后干净通过；`/tmp/utiny-w8d-fix-{fmt,clippy,llvmcov,tests}.log` 与 `/tmp/utiny-w8d-fix-lcov.info` 在最后一次互不相交的根测试文件编辑（`tests/v2_w8_track8d_coverage.rs`）后干净通过，此后零代码变更（`cargo fmt --all -- --check` diff 为 `0` 行）。
- **`P2-4` 断言收紧与 `cov_08` 根因修复（`tests/v2_w8_track8d_coverage.rs`）**：收紧 4 处弱/丢弃断言（`discover_root` CMake → `E-PROJECT-DISCOVERY`、`session.graph(&bad_in)`、`py_err.json`、`py_cyc.json` 精确节点/边/空环断言）。同时查明 `cov_08` 原调 `Session::build` 走 `BridgeBuildKind::CheckOnly` 导致 `crates/utiny-bridge-python/src/ssa_lower/mod.rs:152-154` 早退（旧 `/tmp/utiny-w8d-lcov.info` 中 `mod.rs:671-702`/`func_emit.rs:116-121` 来自 `--no-clean` 陈旧 `.profraw` 合并，且旧 `abi.rs` 为压缩前 `785/899`）；改用 `Session::build_native_artifact(..., EmitKind::LlvmIr)` 并断言生成含 `compute` 定义的 LLVM IR 后，无陈旧 profile 实测全工作区 LH/LF 为 **`66,510 / 74,710`（`89.02%`）**、DA 为 **`66,127 / 73,677`（`89.75%`）**（`abi.rs = 738/852`、`ssa_lower/mod.rs = 1,044/1,243`、`func_emit.rs = 1,718/1,963`、`token_stream.rs = 58/60`、`linker.rs = 510/598`）。
- **`P2-5` 文档同步**：§10.3 `self-check.sh` 更新为 `PASS`，本节与 `INSTANCE.md` 同步全部最新实测值；后续收尾跑 `bash scripts/self-check.sh` → `/tmp/utiny-w8d-fix-selfcheck.log`。

## 11. Wave 8 验收准则总表（`AC-W8-01..08`）

| ID | 归属 | 状态 | 核心证据与备注 |
|---|---|---|---|
| `AC-W8-01` | 8A | **PASS** | `verify/`（5 文件，`43` fn，`2` test）与 `lower/stmt/`（4 文件，`51` fn）无损拆分；`crates/*/src = 142 <= 150`（`102,616` LOC），最大 `2,727 <= 2,750`，`plugins/*/src` 最大 `2,456 <= 2,500`（`8,513` LOC），`use super::*; = 0`，`*_fn.rs = 0`（§7.1、§10.3） |
| `AC-W8-02` | 8A | **PASS** | `probe_cache_dir_with(get_env, temp_dir)` 消除进程全局 `TMPDIR` 竞态；20 轮 `--test-threads=8` 压测 `20/20 PASS`（§7.2） |
| `AC-W8-03` | 8B | **PASS（`w=4` 达成 `1.51x`，`w=1` 为 `1.45x–1.59x`）** | `FileId`/`CSpan`/`Arc<PpLocation>`/`CToken` 瘦身/FxHash 缓存与 `ScopeStack`；8B-fix 闭合括号深度 P1；`Linux v6.6.70` 24-TU `-O2` `183,232 B` `mismatches=0, warn_diffs=0`（§8.1–§8.5） |
| `AC-W8-04` | 8C | **PASS** | `InlinePass` + `LicmPass`（复用 `pub(super) dce::is_side_effecting`）+ `CsePass` GVN 增强；`inst.rs = 33/35`；`serde+anyhow` 隔离归因 `28,375 → 10,952`（`delta=17,423`，`-61.4%`）；`Linux` 24-TU `-O2` `w=1 35.598s` / `w=4 9.390s`（§9.1–§9.3） |
| `AC-W8-05` | 8D | **PASS** | 仓外 `libuv`（`268 B`）与 `zlib v1.3.1`（`51b7f2abdade71cd9bb0e7a373ef2610ec6f9daf`，`1,080 B`）`qemu-aarch64-static` 对比 `aarch64-linux-gnu-gcc -O2` 全 `BYTE_IDENTICAL`；ARM64 `6/6 PASS` / `0 SKIP`（§10.1、§10.3） |
| `AC-W8-06` | 8D / 8D-fix | **PASS** | 仓外 `serde_json 1.0.157` `debug`/`--release` 均 `BYTE_IDENTICAL`（`697 B`，隔离归因 `47,701 → 13,296`，`delta=34,405`，`-72.1%`）；8D-fix 闭合内联汇编旗标/选项/修饰符防线与 `rlib`/外部库 `SimdVector` 边界（§10.5）；nightly 插件 **`22/22 PASS` / `0 SKIP` / `0` warning**（`188.08s`） |
| `AC-W8-07` | 8D / 8D-fix | **PASS** | 清除陈旧 profile 并修复 `cov_08` `CheckOnly` 早退后，全工作区 `llvm-cov` LH/LF `65,426/74,273 (88.09%)` → **`66,510/74,710 (89.02%)`**（`+0.93 pp`，DA **`89.75%`**）；`/tmp/utiny-w8d-fix-lcov.info` 已留存且 `target/llvm-cov-target` 已清理（§10.2、§10.5） |
| `AC-W8-08` | 全局 | **PASS（已签核并合入 main）** | 保护文件零变更（`inst.rs = 33/35`）、零入库第三方源码、零遗留临时文件、`8/8` 仓外 C 语料、`6/6` ARM64、`22/22` nightly 插件、`139/1,076` 全量测试、`self-check.sh` **`4/4 PASS`**（`/tmp/utiny-w8d-fix-selfcheck.log`）；最终独立只读复审结论 `PASS WITH NOTES (0 P0 / 0 P1 / 2 P2, 已于合入提交收口)`，已签核并 fast-forward 合入 `main` |
