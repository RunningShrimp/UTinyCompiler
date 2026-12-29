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
