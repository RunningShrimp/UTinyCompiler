# SPEC-V2-WAVE5 · UTinyCompiler Wave 5 主计划规格（`5A → 5D → 5E → 5B → 5C`）

- **状态**：已批准（2026-12-29，工作分支：`feat/v2-wave5`）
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
