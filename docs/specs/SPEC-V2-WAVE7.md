# SPEC-V2-WAVE7 · UTinyCompiler Wave 7 主计划规格（`7A → 7B → 7C → 7D`）

- **状态**：已批准并合入 main（2026-12-30；7A/7B/7C/7D + P2 收口已通过 0 P0/0 P1 终审并 fast-forward 合入 main）
- **基线提交**：`main` @ `28ef648539ab5bcb21d8661bc8a5b675a4574b4a`（短 SHA：`28ef648`）
- **上游规格**：[SPEC-V2-WAVE6](./SPEC-V2-WAVE6.md)、[SPEC-V2-WAVE5](./SPEC-V2-WAVE5.md)、[SPEC-V2-WAVE4](./SPEC-V2-WAVE4.md)、[SPEC-V2-REBUILD](./SPEC-V2-REBUILD.md)、[SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md)、[constitution.md](./constitution.md)
- **执行原则**：宪法 **C11「每一行代码都是负担」**（subtraction-first）、严格 TDD（R2，红态先于实现）、零虚假标准库/零入库第三方源码、零未经批准的第三方依赖变更（R5）。

## 1. 背景与定量基线（`main @ 28ef648`，2026-12-30）

Wave 6（`6C / 6A / 6B / 6D` 及 P2 收口）已合入 `main @ 28ef648`，现行实测基线如下：

- **文件与代码规模**：`SRC_FILES = 125 <= 150`；`crates/*/src = 96,560 LOC`；最大单文件 `crates/utiny-frontend-c/src/c_v2/parser.rs = 3,178 <= 3,200` LOC（另：`crates/utiny-backend-llvm/src/toolchain.rs = 3,113` LOC，`plugins/rustc_codegen_utiny/src/lower.rs = 3,861` LOC）。
- **测试与覆盖率**：`135` suites / `1,024` passed / `0` failed / `0` ignored；`rustc_codegen_utiny` nightly 插件 `18/18` passed；`llvm-cov = 86.65%` LH/LF（`61,595/71,085`）、`87.33%` DA（`61,211/70,088`，`/tmp/utiny-w6-p2-lcov.info`）。
  - 待深挖低覆盖热点：`crates/utiny-bridge-rust/src/compiler.rs` `67.87%`（`659/971`）、`crates/utiny-driver/src/workspace/discovery.rs` `71.45%`（`786/1,100`）、`crates/utiny-bridge-go/src/compiler.rs` `75.68%`（`725/958`）。
- **IR 与依赖卫生**：`crates/utiny-ir/src/ssa/inst.rs = 33/35`；`Cargo.lock = 71/71` 外部 crates；`use super::*; = 0`；`*_fn.rs = 0`。
- **Wave 5B / 6C 性能参考基准**（`Linux v6.6.70` 24-TU `--emit obj -O2`）：
  - Wave 5B 空闲基线：`52.394s`（`w=1`）/ `13.555s`（`w=4`）。
  - Wave 6C 空闲实测：`41.946s`（`w=1`，`1.25x`）/ `11.078s`（`w=4`，`1.22x`），产物 `183,248 B` 字节一致；Wave 6 中 `AC-W6-02` 如实部分达成（未达 `1.4x–2x`）。
- **Wave 6 遗留技术切入点**：
  - `OpaqueBuiltin` 指针守卫已覆盖 `BinaryOp::Add`/`Sub`，仍需闭环 `ExprKind::Index`、`PreInc`/`PostInc` 与复合 `Assign`；
  - `SroaPass` 仅覆盖 `base_ty == struct_ty` 的字段 GEP，C11 对 `pt.x`/`pt.y` 发射字节偏移 `getelementptr i8, ptr %v, i64 offset`，导致 `TEST-V2-W6-OPT-E2E-01` 中 `%Point` alloca 保留；
  - Rust `rustc_codegen_utiny` `--release` 模式下 `alloca` 降幅（`27,439 → 26,767`）尚为 `rustc --release` MIR 优化与 `utiny-ir` 管线的联合效果，需引入隔离归因开关。

## 2. R5 硬约束（2026-12-30）

| 约束项 | 范围 | 第三方 `Cargo.lock` 影响 | 状态 |
|---|---|---|---|
| 第三方 `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` | 零修改，维持 `71/71` 外部 crates | `0` | **硬约束** |
| `inst.rs` 变体上限 | `crates/utiny-ir/src/ssa/inst.rs` 维持 `33/35`，Wave 7 零新增 `Inst` 变体 | `0` | **硬约束** |
| 第三方源码入库 | 零 vendored 3P 源码（外部语料仅存仓外） | `0` | **硬约束** |
| 源文件总数上限 | `SRC_FILES <= 150`（`crates/*/src`） | `0` | **硬约束** |
| 代码与仓库卫生 | `use super::*; = 0`、`*_fn.rs = 0`、仓内零遗留 `lcov.info` / `.profraw`（统一输出至 `/tmp/utiny-w7*-lcov.info`） | `0` | **硬约束** |

## 3. 波次路线图与任务分解（`7A → 7B → 7C → 7D`）

### Track 7A：领域拆分与剩余 `OpaqueBuiltin` 点指守卫闭环

- **领域边界拆分**（显式导入，零 `use super::*;`，零 `*_fn.rs`）：
  - `crates/utiny-frontend-c/src/c_v2/parser.rs`（`3,178` LOC）→ `parser/{mod,decl,expr,stmt}.rs`；
  - `crates/utiny-backend-llvm/src/toolchain.rs`（`3,113` LOC）→ `toolchain/{mod,resolve,probe_cache}.rs`；
  - `plugins/rustc_codegen_utiny/src/lower.rs`（`3,861` LOC）→ `lower/{mod,place,rvalue,term}.rs`。
- **单文件行数上限棘轮**：收紧 `crates/*/src` 最大单文件至 `<= 2,950` LOC、`plugins/*/src` 最大单文件至 `<= 2,500` LOC；`SRC_FILES <= 150`（`crates/*/src` 预计 `125 → 130 <= 150`）。
- **剩余 `OpaqueBuiltin` pointee 守卫闭环**：补齐 `ExprKind::Index`、`PreInc`/`PostInc` 与复合 `Assign` 的不完整内置类型指针操作数拦截，统一 fail-closed 发出 `E-C-TYPE`（禁止降级为 `i128` 或 panic）。

### Track 7B：`SROA` 扩展、`InstCombinePass`、支配树 `CsePass` 与隔离归因

- **字节偏移 `SROA`**：扩展 `SroaPass` 支持扁平 `SsaType::Struct` 上的字节偏移 GEP（如 `getelementptr i8, ptr %v, i64 offset`）标量替换，保留逃逸、指针双关与 `volatile` 安全拒绝。
- **离散切片标量 `SROA`**：支持小型 `[N x i8]`（`1..=128 B`、`1..=16` 个不相交切片）的 disjoint-slice scalar SROA。
- **`InstCombinePass`**：实现恒等折叠、代数化简、冗余转换/位运算消除等局部规范化合并。
- **支配树 `CsePass`**：基于支配树（dominator tree）实现安全公共子表达式消除（Common Subexpression Elimination）。
- **`PassManager` 接线**：接入 `PassManager::for_opt_level(>= 1)`，执行序列固定为 **`[SimplifyCfg, Sroa, Mem2Reg, InstCombine, ConstProp, Cse, Dce]`**，`max_rounds = 4`，强制执行 `verify_ssa()`，全程维持 `inst.rs = 33/35` 零新增 `Inst` 变体。
- **隔离归因验证**：
  - C11：在隔离测试中验证 `%Point` 结构体实现 **`0` allocas**（消除 Wave 6A 字节偏移 GEP 残留）；
  - Rust MIR：支持并对比 `UTINY_CG_DISABLE_SSA_OPT=1` vs `0`，量化分离 `rustc --release` MIR 优化与 `utiny-ir` SSA 优化管线的独立收益。

### Track 7C：低覆盖桥接/发现模块加固与 ARM64 语料扩展

- **低覆盖热点加固**：针对以下三模块补齐边界与错误处理测试（及必要缺陷修复），推动全工作区 `llvm-cov` 提升至 **`>= 88.0%` LH/LF**：
  - `crates/utiny-bridge-rust/src/compiler.rs`（基线 `67.87%` / `659/971`）；
  - `crates/utiny-driver/src/workspace/discovery.rs`（基线 `71.45%` / `786/1,100`）；
  - `crates/utiny-bridge-go/src/compiler.rs`（基线 `75.68%` / `725/958`）。
- **ARM64 `qemu-aarch64-static` 仓外语料扩展**：
  - 编译并实跑仓外 **`expat`** XML parser（与 `aarch64-linux-gnu-gcc` 输出 **`BYTE_IDENTICAL`**）；
  - 完成混合 **C11 + C++ ARM64 ABI** 端到端构建与 `qemu-aarch64-static` 运行差分（**`BYTE_IDENTICAL`**）。

### Track 7D：后端 `verify_ssa` / `emit` 性能攻坚与全量语料/文档同步

- **后端分配与耗时优化**：剖析并消除 `verify_ssa` 与 `emit` 路径中的冗余堆分配、重复遍历与格式化开销，针对 `Linux v6.6.70` 24-TU `--emit obj -O2` 持续压缩总耗时，将相对 Wave 5B 空闲基线（`52.394s` `w=1` / `13.555s` `w=4`）的累计加速比进一步推向 **`>= 1.4x–1.5x`**，且保持产物字节/语义严格等价。
- **全量语料回归与活体文档同步**：跑通全量仓外语料回归并同步更新本规格实测章节与 [INSTANCE.md](../project/INSTANCE.md)。

## 4. EARS 验收准则（`AC-W7-01..08`）

| ID | 归属 | EARS 准则 | 对应测试 ID / 证据 |
|---|---|---|---|
| `AC-W7-01` | 7A | WHEN 将 `parser.rs` 拆分为 `parser/{mod,decl,expr,stmt}.rs`、`toolchain.rs` 拆分为 `toolchain/{mod,resolve,probe_cache}.rs`、`plugins/rustc_codegen_utiny/src/lower.rs` 拆分为 `lower/{mod,place,rvalue,term}.rs`, THEN `crates/*/src` 最大单文件 SHALL `<= 2,950` LOC，`plugins/*/src` 最大单文件 SHALL `<= 2,500` LOC，`SRC_FILES <= 150`，`use super::*; = 0`，`*_fn.rs = 0`。 | `TEST-V2-W7-7A-*` + `wc -l` / 布局检查 |
| `AC-W7-02` | 7A | WHEN 在 C11 代码中对 `OpaqueBuiltin` 指针执行 `ExprKind::Index`、`PreInc`/`PostInc` 或复合 `Assign`, THEN 语义检查与降级 SHALL fail-closed 发出 `E-C-TYPE`，绝不降级为 `i128` 或 panic。 | `TEST-V2-W7-OPAQUE-*` |
| `AC-W7-03` | 7B | WHEN 对扁平 `SsaType::Struct` 的字节偏移访问及小型 `[N x i8]`（`1..=128 B`、`1..=16` 不相交切片）运行 `SroaPass`, THEN SHALL 安全标量替换（拒绝逃逸/重叠/指针双关/`volatile`）、通过 `verify_ssa()`，且隔离 C11 `%Point` 用例达到 `0` allocas。 | `TEST-V2-W7-SROA-*` |
| `AC-W7-04` | 7B | WHEN 在 `PassManager::for_opt_level(>= 1)` 按 `[SimplifyCfg, Sroa, Mem2Reg, InstCombine, ConstProp, Cse, Dce]`（`max_rounds = 4`）运行 `InstCombinePass` 与支配树 `CsePass`, THEN SHALL 强制通过 `verify_ssa()`、`inst.rs` 维持 `33/35`，并产出 Rust MIR `UTINY_CG_DISABLE_SSA_OPT=1` vs `0` 隔离归因实测数据。 | `TEST-V2-W7-COMBINE-*`、`TEST-V2-W7-CSE-*`、`TEST-V2-W7-OPT-ATTR-*` |
| `AC-W7-05` | 7C | WHEN 补强 `utiny-bridge-rust/src/compiler.rs`、`utiny-driver/src/workspace/discovery.rs` 与 `utiny-bridge-go/src/compiler.rs` 的测试与边界守卫, THEN 全工作区 `llvm-cov` LH/LF SHALL 达到 `>= 88.0%`（产物存 `/tmp/utiny-w7*-lcov.info`）。 | `TEST-V2-W7-COV-*` + `llvm-cov` 报告 |
| `AC-W7-06` | 7C | WHEN 使用直出交叉构建编译仓外 `expat` XML parser 与混合 C11+C++ ARM64 ABI 程序并在 `qemu-aarch64-static -L /usr/aarch64-linux-gnu` 下实跑, THEN 输出 SHALL 与参考交叉工具链 `BYTE_IDENTICAL`。 | `TEST-V2-W7-ARM64-*` |
| `AC-W7-07` | 7D | WHEN 对后端 `verify_ssa` 与 `emit` 路径完成分配与性能重构并在空闲环境下复跑 `Linux v6.6.70` 24-TU `--emit obj -O2`, THEN 相对 Wave 5B 基线（`52.394s`/`13.555s`）的累计加速比 SHALL 推进至 `>= 1.4x–1.5x` 且产物字节/语义严格等价（若未达标须如实记录瓶颈）。 | `TEST-V2-W7-PERF-*` + 基准报告 |
| `AC-W7-08` | 7D / 全局 | WHEN Wave 7 收口申请合入 `main`, THEN 全量仓外语料回归、文档同步、`Cargo.toml`/`Cargo.lock`/`plugins/rustc_codegen_utiny/Cargo.toml` 零修改（`71/71`）、`inst.rs = 33/35`、`self-check.sh` `4/4 PASS` 与独立只读终审 `0 P0 / 0 P1` SHALL 全部达成。 | `TEST-V2-W7-CORPUS-*` + 出口门禁证据 |

## 5. 稳定测试 ID 登记（`TEST-V2-W7-*`）

- `TEST-V2-W7-7A-*`：`parser/`、`toolchain/`、`plugins/rustc_codegen_utiny/src/lower/` 拆分回归测试
- `TEST-V2-W7-OPAQUE-*`：`OpaqueBuiltin` `ExprKind::Index`、`PreInc`/`PostInc`、复合 `Assign` fail-closed 回归测试
- `TEST-V2-W7-SROA-*`：扁平 `SsaType::Struct` 字节偏移 SROA、小型 `[N x i8]`（`1..=128 B` / `1..=16` 切片）离散切片 SROA 及 C11 `%Point` `0` allocas 端到端测试
- `TEST-V2-W7-COMBINE-*`：`InstCombinePass` 恒等/代数/转换化简与语义等价测试
- `TEST-V2-W7-CSE-*`：支配树 `CsePass` 公共子表达式消除与支配边界安全性测试
- `TEST-V2-W7-OPT-ATTR-*`：Rust MIR `UTINY_CG_DISABLE_SSA_OPT=1` vs `0` 隔离归因测试
- `TEST-V2-W7-COV-*`：`utiny-bridge-rust/src/compiler.rs`、`utiny-driver/src/workspace/discovery.rs`、`utiny-bridge-go/src/compiler.rs` 低覆盖路径加固测试
- `TEST-V2-W7-ARM64-*`：仓外 `expat` XML parser 与混合 C11+C++ ARM64 ABI `qemu-aarch64-static` 差分测试
- `TEST-V2-W7-PERF-*`：`verify_ssa` / `emit` 性能回归与 `Linux v6.6.70` 24-TU `--emit obj -O2` 等价性测试
- `TEST-V2-W7-CORPUS-*`：Wave 7D 全量仓外语料回归验证

## 6. 各 Track 出口门禁（Exit Gates）

每一 Track（`7A / 7B / 7C / 7D`）收口前均须逐项通过并留存真实命令输出：

1. **严格 TDD**：新增行为具备先红后绿的 `TEST-V2-W7-*` 记录。
2. **格式**：`cargo fmt --all -- --check`
3. **Lint**：`CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`
4. **全量测试**：`CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`
5. **Nightly 插件测试**：`plugins/rustc_codegen_utiny`（`+nightly-2026-12-28`）全量通过。
6. **覆盖率**：`cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w7*-lcov.info --fail-under-lines 80`（产物写 `/tmp`，仓内零残留）。
7. **自检**：`bash scripts/self-check.sh`
8. **独立只读终审**：达成 `0 P0 / 0 P1` 后方可进入下一 Track 或合入 `main`。

## 7. Track 7A 实测记录（2026-12-30）

`Track 7A` 与 `Track 7B` 已在分支 `feat/v2-wave7` 完成并通过全部出口门禁；`Track 7C`、`Track 7D` 尚未执行，对应指标在完成实测前保持 `UNKNOWN` / 待验证。

### 7.1 领域拆分逐文件行数表

| 原文件（拆分前 LOC） | 新子模块路径 | 行数（LOC） | 上限 |
|---|---|---:|---:|
| `crates/utiny-frontend-c/src/c_v2/parser.rs`（`3,178`） | `crates/utiny-frontend-c/src/c_v2/parser/mod.rs` | `873` | `<= 1,500` |
| | `crates/utiny-frontend-c/src/c_v2/parser/decl.rs` | `1,071` | `<= 1,500` |
| | `crates/utiny-frontend-c/src/c_v2/parser/expr.rs` | `792` | `<= 1,500` |
| | `crates/utiny-frontend-c/src/c_v2/parser/stmt.rs` | `478` | `<= 1,500` |
| `crates/utiny-backend-llvm/src/toolchain.rs`（`3,113`） | `crates/utiny-backend-llvm/src/toolchain/mod.rs` | `1,228` | `<= 1,500` |
| | `crates/utiny-backend-llvm/src/toolchain/probe_cache.rs` | `1,303` | `<= 1,500` |
| | `crates/utiny-backend-llvm/src/toolchain/resolve.rs` | `643` | `<= 1,500` |
| `plugins/rustc_codegen_utiny/src/lower.rs`（`3,861`） | `plugins/rustc_codegen_utiny/src/lower/mod.rs` | `1,072` | `<= 1,600` |
| | `plugins/rustc_codegen_utiny/src/lower/place.rs` | `580` | `<= 1,600` |
| | `plugins/rustc_codegen_utiny/src/lower/rvalue.rs` | `1,308` | `<= 1,600` |
| | `plugins/rustc_codegen_utiny/src/lower/term.rs` | `956` | `<= 1,600` |

- **单文件上限棘轮**：
  - `crates/*/src` 最大单文件：`crates/utiny-frontend-c/src/c_v2/lower/stmt.rs` = **`2,920`** LOC（`<= 2,950`），次大 `crates/utiny-ir/src/ssa/verify.rs` = `2,896` LOC；总计 `96,687` LOC。
  - `plugins/*/src` 最大单文件：`plugins/rustc_codegen_utiny/src/intrinsics.rs` = **`2,240`** LOC（`<= 2,500`），次大 `plugins/rustc_codegen_utiny/src/lower/rvalue.rs` = `1,308` LOC；总计 `8,019` LOC。

### 7.2 拆分前后符号/测试计数守恒证明

| 模块 | 拆分前（`fns / tests / structs / enums / traits / consts+statics`） | 拆分后合计（`fns / tests / structs / enums / traits / consts+statics`） | 状态 |
|---|---|---|---|
| `parser` | `98 / 0 / 1 / 1 / 0 / 1` | `98 / 0 / 1 / 1 / 0 / 1` | 100% 守恒 |
| `toolchain` | `91 / 9 / 17 / 1 / 1 / 7` | `91 / 9 / 17 / 1 / 1 / 7` | 100% 守恒 |
| `lower` | `65 / 0 / 2 / 0 / 0 / 0` | `65 / 0 / 2 / 0 / 0 / 0` | 100% 守恒 |

### 7.3 `TEST-V2-W7-7A-01` 严格 R2 TDD 红/绿证据

- **测试位置**：`crates/utiny-frontend-c/tests/c_parser_v3.rs::test_v2_w7_7a_01_opaque_builtin_pointee_complete_guard`（覆盖 `&p[1]`、裸 `p[1]`、`1[p]`、`++p`/`p++`/`--p`/`p--`、`p += 1`/`p -= 1`、`1 + p`、`p - 1`、`const __Float32x4_t *` 相减，全部断言 sema 直接拒绝并产生 `E-C-TYPE`）。
- **RED（2026-12-30）**：`CARGO_INCREMENTAL=0 cargo test --locked -p utiny-frontend-c --test c_parser_v3 test_v2_w7_7a_01_opaque_builtin_pointee_complete_guard -- --nocapture` 失败：`case 'addr_of_index' unexpectedly passed sema without error: void f(__Float32x4_t *p) { __Float32x4_t *q = &p[1]; (void)q; }`（`0 passed; 1 failed`）。
- **修复**：在 `crates/utiny-frontend-c/src/c_v2/sema/exprs.rs` 的 `ExprKind::PostInc | PostDec`、`ExprKind::Index`、`check_addr_of_lvalue`（`ExprKind::Index`）、`UnaryOp::PreInc | PreDec` 及 `check_assign`（`AssignOp::Add | AssignOp::Sub`）补齐 `reject_opaque_builtin_pointee` 守卫。
- **GREEN（2026-12-30）**：`CARGO_INCREMENTAL=0 cargo test --locked -p utiny-frontend-c --test c_parser_v3 -- --nocapture` 通过（`35 passed; 0 failed; 0 ignored`）。

### 7.4 出口门禁与棘轮实测（2026-12-30）

| 门禁 / 棘轮 | 命令 / 产物 | 实测结果 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | `PASS` |
| Lint | `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`（`/tmp/utiny-w7a-clippy.log`） | `PASS`（`0` warnings） |
| 工作区全量测试 | `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（`/tmp/utiny-w7a-tests.log`） | `135` suites / **`1,025` passed** / `0` failed / `0` ignored |
| Nightly 插件 | `+nightly-2026-12-28` `build` + `test`（`/tmp/utiny-w7a-plugin.log`） | **`18/18` passed** / `0` failed / `0` ignored / `0` `SKIP`（`debug_allocas=27439`, `release_allocas=26767`, `stdout_bytes=773`） |
| 覆盖率 | `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w7a-lcov.info --fail-under-lines 80` | **LH/LF `61,619/71,104`（`86.66%`）** / **DA `61,235/70,107`（`87.35%`）**；`target/llvm-cov-target` 已清理 |
| 自检 | `bash scripts/self-check.sh`（`/tmp/utiny-w7a-selfcheck.log`） | **`4/4 PASS`** |
| `SRC_FILES` | `find crates -path '*/src/*.rs' \| wc -l` | **`130 <= 150`**（`plugins/*/src = 8`） |
| `use super::*;` / `*_fn.rs` | `rg` / `find` | `0` / `0` |
| 受保护文件 diff vs `main` | `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` / `inst.rs` | 空 diff；`inst.rs = 33/35` |
| 默认工具链与仓内卫生 | `rustup default` / `git ls-files` | `stable-x86_64-unknown-linux-gnu`；仓内 `0` 遗留 `*.profraw`/`lcov.info`/`*.o` |

## 8. Track 7B 实测记录（2026-12-30）

`Track 7B` 已在分支 `feat/v2-wave7` 完成并通过全部出口门禁；`PassManager::for_opt_level(>= 1)` 接线序列固定为 **`[SimplifyCfgPass, SroaPass, Mem2RegPass, InstCombinePass, ConstPropPass, CsePass, DcePass]`**（`max_rounds = 4`，强制 `verify_ssa()`，`inst.rs = 33/35` 零新增 `Inst` 变体）。

### 8.1 新增与修改源码文件、LOC 与覆盖率

| 文件 | 变更 | LOC | `llvm-cov` LH/LF | `llvm-cov` DA |
|---|---|---:|---:|---:|
| `crates/utiny-ir/src/ssa/passes/sroa.rs` | 扩展：扁平 `Struct` 字节偏移 GEP / 直接 field-0 `Load`/`Store` / `abi_layouts` 校验 + 离散切片 `[N x i8]`（`1..=128 B`、`1..=16` 切片） | `851` | `531/573`（`92.67%`） | `522/563` |
| `crates/utiny-ir/src/ssa/passes/inst_combine.rs` | 新增：`InstCombinePass`（no-op/往返转换、零偏移 GEP、`Select`、反射整型 `ICmp`、同操作数整型 `BinOp`） | `208` | `132/143`（`92.31%`） | `129/140` |
| `crates/utiny-ir/src/ssa/passes/cse.rs` | 新增：基于支配树的 `CsePass`（排除陷阱 div/rem 与 `FpToSI`/`FpToUI`，保持浮点顺序，复用 `mem2reg::compute_dom_tree`） | `390` | `192/210`（`91.43%`） | `191/209` |
| `crates/utiny-ir/src/ssa/passes/mem2reg.rs` | 抽取共享 `pub(super) fn compute_dom_tree` | `395` | `247/272`（`90.81%`） | `244/269` |
| `crates/utiny-ir/src/ssa/passes/const_prop.rs` | 开放 `pub(super)` `mask_u128` / `sext_u128` 供 `sroa.rs` 与 `inst_combine.rs` 复用 | `375` | `249/266`（`93.61%`） | `240/257` |
| `crates/utiny-ir/src/ssa/passes/mod.rs` | 导出并接线 `InstCombinePass`、`CsePass` | `307` | `180/185`（`97.30%`） | `178/183` |
| `crates/utiny-ir/src/ssa/mod.rs` | 重新导出 `CsePass`、`InstCombinePass` | `39` | — | — |
| `plugins/rustc_codegen_utiny/src/lib.rs` | 新增 `UTINY_CG_DISABLE_SSA_OPT=1` 隔离归因开关（仅控制 `LlvmSsaEmitter` 的 `opt_level`） | `642` | —（nightly 插件） | — |

### 8.2 严格 R2 TDD 红/绿证据（2026-12-30）

| 测试 | RED 日志 / 失败断言 | GREEN 结果 |
|---|---|---|
| `ssa_passes::test_v2_w7_sroa_01_byte_offset_struct_and_direct_field0` | `/tmp/utiny-w7b-red-ir.log`：`assertion failed: stats.changed_passes > 0` | `PASS`（含 `abi_layouts` 字段偏移不匹配与 `i8 252 (-4)` 负偏移拒绝） |
| `ssa_passes::test_v2_w7_sroa_02_byte_array_disjoint_slices_and_rejections` | `/tmp/utiny-w7b-red-ir.log`：`assertion failed: stats.changed_passes > 0` | `PASS`（`[16 x i8]` 零 Memset + 不相交切片归零；10 类安全拒绝） |
| `ssa_passes::test_v2_w7_combine_01_casts_zero_gep_select_icmp` | `/tmp/utiny-w7b-red-ir.log`：`InstCombinePass must optimize module` | `PASS`（注：因 `verify_ssa` 禁止同型 `Trunc`/`ZExt`/`SExt`/`FpExt`，测试改用合法同型 `BitCast` 并保留 `FCmp(x, x)` NaN 安全） |
| `ssa_passes::test_v2_w7_cse_01_dominator_scoped_and_sibling_safety` | `/tmp/utiny-w7b-red-ir.log`：`CsePass must eliminate dom duplicates` | `PASS`（兄弟分支隔离、陷阱 `SDiv/UDiv/SRem/URem` 与 `FAdd` 顺序保护） |
| `v2_w6_track6a::test_v2_w6_opt_e2e_01_c11_local_vars_and_structs_promoted_at_o2` | `/tmp/utiny-w7b-red-e2e.log`：`left: 1, right: 0`（`%Point` 保留在 `compute_promoted`） | `PASS`：**`compute_promoted` `-O2` = `0` allocas**（`-O0` = `6` allocas），含指针双关/`volatile`/逃逸结构体 UBSan `-O2` 校验 |
| `codegen_e2e::test_v2_w7_opt_rust_01_isolated_utiny_ir_sroa_mem2reg_attribution` | `/tmp/utiny-w7b-red-plugin.log`：`no_opt=26767, opt=26767, delta=0` | `PASS`：**`no_opt=28,375 → opt=10,977`（`delta=17,398`，`-61.3%`）**，`BYTE_IDENTICAL` |

### 8.3 隔离归因与仓外语料/交叉回归（2026-12-30）

- **C11 `%Point` `0`-alloca 实证**：`tests/v2_w6_track6a.rs` 中 `compute_promoted` 在 `-O0` 为 `6` 个 `alloca`，在 `-O2` 经字节偏移与直接 field-0 `SROA` + `Mem2Reg` 后降至 **`0` 个 `alloca`**，且 `dead_marker()` 被完全消除，`-O0 == -O2 == UBSan -O2`（含 `pun_struct`/`volatile_struct`/`escape_struct`）。
- **Rust MIR 隔离归因（`serde` + `anyhow` `--release --offline`）**：
  - 同一份 `rustc --release` MIR 输入下，`UTINY_CG_DISABLE_SSA_OPT=1` = **`28,375`** allocas vs `UTINY_CG_DISABLE_SSA_OPT=0` = **`10,977`** allocas（**纯 `utiny-ir` 独立消除 `17,398` allocas，降幅 `61.3%`**），stdout `BYTE_IDENTICAL`。
  - `test_v2_w6_rustcg_01`：`debug_allocas=27,439`、`release_allocas=10,977`（较 Wave 6A/7A `26,767` 再降 **`15,790` / `-59.0%`**），`stdout_bytes=773`（`BYTE_IDENTICAL`）。
- **`Linux v6.6.70` 24-TU（`--emit obj -O2`，`w=4`，`/tmp/utiny-w7b-linux.log`）**：
  - **`24/24 PASS`**（注：通过只读源树拷贝隔离执行，未修改 `/tmp/utiny-corpus/`，对 `init/version-timestamp.c` 按 kbuild 真实 `.cmd` 补齐 `forced_includes: include/generated/utsversion.h`）。
  - 实测：`wall=11.578s`、`sum=41.728s`、`bytes=183,232 B`（对比 Wave 6A：`wall=12.171s` / `sum=46.190s` / `183,224 B`；wall `-4.9%`、sum `-9.7%`；仅 `init/do_mounts_initrd.c` `4,768 → 4,776 B`，其余 23 TU 字节数完全一致）。
- **x86_64 C 语料（`/tmp/utiny-w7b-corpus.log`）**：`cjson`, `lz4`, `xxhash`, `expat` **`4/4 PASS`**。
- **ARM64 `qemu-aarch64-static`（`/tmp/utiny-w7b-arm64.log`）**：**`2/2 PASS` / `0 SKIP`**（`exe` + `cdylib` + `cjson`/`lz4`/`xxhash` 全部 `BYTE_IDENTICAL`）。

### 8.4 出口门禁与棘轮实测（2026-12-30）

| 门禁 / 棘轮 | 命令 / 产物 | 实测结果 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | `PASS` |
| Lint | `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`（`/tmp/utiny-w7b-clippy.log`） | `PASS`（`0` warnings） |
| 工作区全量测试 | `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（`/tmp/utiny-w7b-tests.log`） | `135` suites / **`1,029` passed** / `0` failed / `0` ignored |
| Nightly 插件 | `+nightly-2026-12-28` `build` + `test`（`/tmp/utiny-w7b-plugin.log`） | **`19/19` passed** / `0` failed / `0` ignored / `0` `SKIP` |
| 覆盖率 | `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w7b-lcov.info --fail-under-lines 80` | **LH/LF `62,176/71,706`（`86.71%`）** / **DA `61,784/70,700`（`87.39%`）**；`target/llvm-cov-target` 已清理 |
| 自检 | `bash scripts/self-check.sh`（`/tmp/utiny-w7b-selfcheck.log`） | **`4/4 PASS`** |
| `SRC_FILES` | `crates/*/src` `.rs` 文件数 | **`132 <= 150`**（`plugins/*/src = 8`） |
| 单文件上限棘轮 | `crates/*/src` / `plugins/*/src` | `lower/stmt.rs = 2,920 <= 2,950`（总 `97,673` LOC）/ `intrinsics.rs = 2,240 <= 2,500`（总 `8,020` LOC） |
| `use super::*;` / `*_fn.rs` | `rg` / `find` | `0` / `0` |
| 受保护文件 diff vs `main` | `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` / `inst.rs` | 空 diff；`inst.rs = 33/35` |
| 默认工具链与仓内卫生 | `rustup default` / `git ls-files` | `stable-x86_64-unknown-linux-gnu`；仓内 `0` 遗留 `*.profraw`/`lcov.info`/`*.o` |

## 9. Track 7C 实测记录（2026-12-30）

`Track 7C` 已在分支 `feat/v2-wave7` 完成并通过全部出口门禁（`AC-W7-05` 全工作区 `LH/LF >= 88.0%` 与 `AC-W7-06` ARM64 `expat` + 混合 C11+C++20 `BYTE_IDENTICAL` 均达成）。环境已安装 `g++-aarch64-linux-gnu`（提供 `/usr/aarch64-linux-gnu/include/c++/13` 与 `libstdc++.so`）。

### 9.1 实测发现并修复的真实缺陷

1. **跨语言 C11 + C++20 结构体 ABI 签名键不一致**（`crates/utiny-bridge-cpp/src/abi.rs`、`crates/utiny-bridge-cpp/src/compiler.rs`）：
   - RED 阶段 `TEST-V2-W7-ARM64-02` 触发 `E-ABI-SIGNATURE-MISMATCH`：C11 将 `struct Vec2 { float x; float y; }` 与 `struct Stats { int count; int sum; double avg; }` 编码为结构键 `struct{f32,f32}` / `struct{i32,i32,f64}`，而 `utiny-bridge-cpp` 导出名义名 `Vec2` / `Stats`。
   - 修复：新增 `extract_abi_surface_and_checks_with_headers`（扫描工作区 `headers` 与模块源文件），对纯 C 布局结构体（含 `typedef struct`、多声明符、嵌套结构体、`__attribute__((packed))`、无名 `struct Tag` 形参）解析为与 `utiny-driver/src/abi_manifest.rs` 一致的 `struct{...}` / `packed:struct{...}` 键；含位域/数组/方法/模板/冲突重定义的结构体保守 fail-closed 回退名义名；同步以 `scan_file_abi(file, toks, state)` 消除 `clippy::too_many_arguments`。
   - 回归单测：`utiny_bridge_cpp::abi::tests::test_v2_w7c_structural_c_struct_abi_keys`（`PASS`）。
2. **Cargo `--emit obj` / `--emit llvm-ir` 侧产物漏检**（`crates/utiny-bridge-rust/src/compiler.rs`）：
   - RED 阶段 `test_v2_w7_cov_rust_rustc_and_cargo_all_emit_kinds` 失败：`cargo rustc --lib --message-format=json -- --emit=obj|llvm-ir` 在 JSON `filenames` 中仅报告 `lib<name>-<hash>.rmeta`，未列出同目录 `<name>-<hash>.o` / `.ll`，导致返回 `E-RUST-COMPILE: cargo produced no matching artifact`。
   - 修复：新增 `find_emitted_cargo_file`，优先匹配直接 `.o`/`.ll`，否则按 `lib<name>-<hash>.rmeta` 的去 `lib` 前缀同目录兄弟文件定位真实产物。
3. **ARM64 `clang++-18` 交叉 C++20 探测结果**：`clang++-18 -target aarch64-unknown-linux-gnu --sysroot=/usr/aarch64-linux-gnu` 安装 `g++-aarch64-linux-gnu` 后可直接自动解析 `/usr/aarch64-linux-gnu/include/c++/13` 与 `aarch64-linux-gnu` 子目录，无需对 `utiny-bridge-cpp/src/compiler.rs` 增加硬编码 sysroot 补丁。

### 9.2 ARM64 `qemu-aarch64-static` 差分验证（`AC-W7-06`）

测试文件：`tests/v2_w7_track7c_arm64.rs`（`/tmp/utiny-w7c-arm64.log`，**`2/2 PASS` / `0` `SKIP`**；未修改 `/tmp/utiny-corpus/`，均拷贝至临时目录并写入等价 `lib/expat_config.h`）。

| 测试 ID | 目标与对比工具链 | ELF 检查 | 输出字节数 | 耗时（`utiny` / 参考） | 结论 |
|---|---|---|---:|---:|---|
| `TEST-V2-W7-ARM64-01` | 仓外 `expat`（`xmlparse.c`+`xmltok.c`+`xmlrole.c`+分块流式驱动，含属性/实体/CDATA/注释/畸形 XML 错误码）vs `aarch64-linux-gnu-gcc -std=gnu11 -O2` | `ELF64 EM_AARCH64 (183)` | `1,379 B` | `14.170s` / `5.628s` | **`BYTE_IDENTICAL`**（`rc=0`） |
| `TEST-V2-W7-ARM64-02` | 混合 `schema_version: 2` / `utiny.abi.v1` C11+C++20（`<vector>`/`<string>`/`<algorithm>`/`<stdexcept>`/模板/命名空间/HFA `Vec2` + `Stats` 结构体/C11 回调/捕获 `std::runtime_error`/`noexcept` + `ABI-CC-10` 逃逸 `throw` 静态拒绝 `E-ABI-UNWIND-UNSUPPORTED`）vs `aarch64-linux-gnu-gcc` + `aarch64-linux-gnu-g++ -std=c++20 -O2` | `ELF64 EM_AARCH64 (183)` | `80 B` | `3.061s` / `1.224s` | **`BYTE_IDENTICAL`**（`rc=0`） |

### 9.3 覆盖率前后对比表（`AC-W7-05`：`/tmp/utiny-w7b-lcov.info` → `/tmp/utiny-w7c-lcov.info`）

| 文件 | Track 7B 基线 LH/LF（%） | Track 7C 实测 LH/LF（%） | 增量（LH / pp） | 实测 DA（%） |
|---|---:|---:|---:|---:|
| `crates/utiny-bridge-rust/src/compiler.rs` | `659/971`（`67.87%`） | **`1,177/1,352`（`87.06%`）** | `+518` / `+19.19 pp` | `1,174/1,317`（`89.14%`） |
| `crates/utiny-driver/src/workspace/discovery.rs` | `786/1,100`（`71.45%`） | **`1,202/1,335`（`90.04%`）** | `+416` / `+18.58 pp` | `1,187/1,293`（`91.80%`） |
| `crates/utiny-bridge-go/src/compiler.rs` | `725/958`（`75.68%`） | **`1,053/1,253`（`84.04%`）** | `+328` / `+8.36 pp` | `1,059/1,236`（`85.68%`） |
| `crates/utiny-bridge-go/src/diagnostics.rs` | `607/810`（`74.94%`） | **`994/1,034`（`96.13%`）** | `+387` / `+21.19 pp` | `994/1,029`（`96.60%`） |
| `crates/utiny-driver/src/artifact_io.rs` | `717/899`（`79.76%`） | **`904/1,079`（`83.78%`）** | `+187` / `+4.03 pp` | `914/1,038`（`88.05%`） |
| `crates/utiny-bridge-cpp/src/compiler.rs` | `1,442/1,709`（`84.38%`） | **`1,556/1,775`（`87.66%`）** | `+114` / `+3.29 pp` | `1,603/1,768`（`90.67%`） |
| `crates/utiny-bridge-cpp/src/abi.rs` | `1,145/1,302`（`87.94%`） | **`1,461/1,661`（`87.96%`）** | `+316` / `+0.02 pp` | — |
| `crates/utiny-bridge-rust/src/abi.rs` | `893/1,045`（`85.45%`） | **`1,002/1,101`（`91.01%`）** | `+109` / `+5.55 pp` | — |
| `crates/utiny-bridge-python/src/ssa_lower/func_emit.rs` | `1,625/1,963`（`82.78%`） | **`1,700/1,963`（`86.60%`）** | `+75` / `+3.82 pp` | — |
| **全工作区总计** | `62,176/71,706`（`86.71%`） | **`64,693/73,502`（`88.02%`）** | **`+2,517` / `+1.31 pp`** | **`64,330/72,480`（`88.76%`）** |

> 注：`crates/utiny-bridge-go/src/compiler.rs` 的 LH/LF 为 `84.04%`（DA `85.68%`），距单文件 `85%` 软目标差 `0.96 pp`；生产代码行口径（排除 `#[cfg(test)]`）下上述六模块 DA 分别为 `82.87%`（`692/835`） / `90.08%` / `79.86%` / `95.65%` / `83.27%`（`617/741`） / `86.67%`。`/tmp/utiny-w7c-lcov.info` 采自 `clippy` 仅将 `scan_file_abi` 签名收敛为 `&mut AbiScanState<'_>`（净 `-18` 行参数样板，零行为变更）之前；随后的 `7C-fix` 修复了审计 `P1-1`（`crates/utiny-bridge-cpp/src/abi.rs` 对 `#pragma pack`/`_Pragma("pack...")`、`alignas`/`_Alignas`、`[[...]]`、非白名单 `__attribute__`（如 `aligned`/`packed(...)`）、继承 `:`/`final`、`namespace` 内结构体与 `class`/`union`/`enum` 碰撞一律 fail-closed 为名义名，并收敛 `tests/v2_w7_track7c_coverage.rs` 的 2 处错误码断言），基于该最终代码重采 `/tmp/utiny-w7c-fix-lcov.info`：全工作区 **LH/LF `64,971/73,798`（`88.04%`）** / **DA `64,602/72,772`（`88.77%`）**，`crates/utiny-bridge-cpp/src/abi.rs` **LH/LF `1,739/1,957`（`88.86%`）** / **DA `1,740/1,918`（`90.72%`）**（生产行 DA `1,354/1,530`，`88.50%`）；全量测试 `137` suites / `1,047` passed / `0` failed / `0` ignored，`target/llvm-cov-target` 已删除。

### 9.4 严格 R2 TDD 红/绿证据（2026-12-30）

| 测试 | RED 证据 | GREEN 证据 |
|---|---|---|
| `v2_w7_track7c_arm64::test_v2_w7_arm64_01_external_expat_xml_parser_qemu_differential` | `/tmp/utiny-w7c-red-arm64.log`：缺失 `expat_config.h`（`E-C-PREPROC`） | `PASS`（`BYTE_IDENTICAL`, `1,379 B`） |
| `v2_w7_track7c_arm64::test_v2_w7_arm64_02_mixed_c11_cpp20_abi_qemu_differential` | `/tmp/utiny-w7c-red-arm64.log`：`E-ABI-SIGNATURE-MISMATCH`（`Vec2`/`Stats` 名义名 vs `struct{...}`） | `PASS`（`BYTE_IDENTICAL`, `80 B` + `E-ABI-UNWIND-UNSUPPORTED`） |
| `utiny_bridge_rust::compiler::tests::test_v2_w7_cov_rust_rustc_and_cargo_all_emit_kinds` | Cargo `Object`/`LlvmIr` 返回 `cargo produced no matching artifact` | `PASS`（`find_emitted_cargo_file` 修复后全模式通过） |
| `utiny_bridge_go::diagnostics::tests::*` + `m3_feedback_quality_audit` | 首次全量 `llvm-cov` 拦截未登记诊断码 `"E-GO-SYNTAX"`（`1/370`） | 改用目录注册码 `"E-GO1-SYNTAX"` 后 `m3_feedback_quality_audit` `4/4 PASS` |
| `tests/v2_w7_track7c_coverage.rs` + 4 crate 单元覆盖测试 | `py3` 清单/空指针 offsetof/未调用 `bad_op` 逐一收敛为真实契约断言 | 全部 `PASS` |

### 9.5 出口门禁与棘轮实测（2026-12-30）

| 门禁 / 棘轮 | 命令 / 产物 | 实测结果 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | `PASS` |
| Lint | `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`（`/tmp/utiny-w7c-clippy.log`） | `PASS`（`0` warnings） |
| ARM64 专项 | `CARGO_INCREMENTAL=0 cargo test --locked --test v2_w7_track7c_arm64 -- --nocapture`（`/tmp/utiny-w7c-arm64.log`） | **`2/2 PASS`** / `0` `SKIP` |
| 工作区全量测试 | `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（`/tmp/utiny-w7c-tests.log`；`7C-fix` 终态见 §9.3 注） | `7C`：`137` suites / `1,045` passed；**`7C-fix`：`137` suites / `1,047` passed / `0` failed / `0` ignored** |
| Nightly 插件 | `+nightly-2026-12-28` `build` + `test`（`/tmp/utiny-w7c-plugin.log`） | **`19/19` passed** / `0` failed / `0` ignored / `0` `SKIP`（`debug_allocas=27,439`, `release_allocas=10,977`, `delta=17,398`, `stdout_bytes=773`） |
| 覆盖率 | `cargo llvm-cov --locked --all-features --workspace --lcov`（`/tmp/utiny-w7c-lcov.info` → `/tmp/utiny-w7c-fix-lcov.info`） | `7C`：`64,693/73,502`（`88.02%`）；**`7C-fix`：LH/LF `64,971/73,798`（`88.04% >= 88.0%`） / DA `64,602/72,772`（`88.77%`）**；`target/llvm-cov-target` 已清理 |
| 自检 | `bash scripts/self-check.sh`（`/tmp/utiny-w7c-selfcheck.log`） | **`4/4 PASS`** |
| `SRC_FILES` | `crates/*/src` `.rs` 文件数 | **`132 <= 150`**（`plugins/*/src = 8`） |
| 单文件上限棘轮 | `crates/*/src` / `plugins/*/src` | `lower/stmt.rs = 2,920 <= 2,950`（`7C` `99,812` → `7C-fix` `100,155` LOC）/ `intrinsics.rs = 2,240 <= 2,500` |
| `use super::*;` / `*_fn.rs` | `rg`（`crates plugins`）/ `find` | `0` / `0` |
| 受保护文件 diff vs `main` | `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` / `inst.rs` | 空 diff（`0`）；`inst.rs = 33/35` |
| 默认工具链与仓内/语料卫生 | `rustup default` / `git ls-files` / `/tmp/utiny-corpus/` | `stable-x86_64-unknown-linux-gnu`；仓内 `0` 遗留；`/tmp/utiny-corpus/` 未修改 |

## 10. Track 7D 实测记录（2026-12-30）

`Track 7D` 已在分支 `feat/v2-wave7` 完成（基于 `86cdaeb`），无损且 100% 确定性地优化了 `verify_ssa`、`emit` 与热路径前端分配，修复了 `scripts/acceptance/v2-native-corpus.sh` 遗留参数并跑通全量 `7/7` 仓外 C 语料，并同步更新本规格与 [INSTANCE.md](../project/INSTANCE.md)；连同 P2 收口（`7d04186`）**已通过 `0 P0 / 0 P1 / 0 P2` 独立只读终审并 fast-forward 合入 `main`**。

### 10.1 空闲基线剖析与瓶颈定位（`86cdaeb`，`UTINY_W7D_PROF` 临时探针已全部清除）

在零并发 Cargo 作业环境下对 `kernel/sysctl.c`（`total=3,986.4ms`、`rc=0`、`bytes=31,432 B`、`toks=901,716`、`types=294`、`fns=5,630`）与 `Linux v6.6.70` 24-TU（`w=1`, `wall=40,599.1ms`）分阶段耗时测量如下（`/tmp/utiny-w7d-prof-before.log`）：

| 阶段 | `kernel/sysctl.c` 耗时（占比） | `24-TU w=1` 累计耗时 | 说明 |
|---|---:|---:|---|
| `preproc` | `1,338.1ms`（`33.6%`） | — | `process_tokens` 占绝大部分（含 850 次 `#include`、`901,716` tokens、每 token 多 `Arc` clone/drop） |
| `parse` | `782.8ms`（`19.6%`） | `7,949.0ms` | 另次采样：`convert_pp_tokens=239.4ms`、`parse_tu=416.0ms`、`build_line_map=89.1ms`、`drop(tokens)=~83ms` |
| `sema` | `400.2ms`（`10.0%`） | `3,984.9ms` | 语义类型检查 |
| `lower` | `146.9ms`（`3.7%`） | `1,332.3ms` | 含 `verify_ssa=13.7ms`（`24-TU` `48` 次总计 `151.3ms`） |
| `compile_unit_ir` 序列化 | `13.0ms`（`0.3%`） | `112.0ms` | `3,858,739 B` JSON |
| `backend_emit`（`clone` / `optimize_ssa` / `emit_ssa_module`） | `56.5ms`（`1.4%`） | `432.0ms` | `clone=4.9ms`、`optimize_ssa=36.8ms`（含 `verify_ssa=5.3ms`、`r1..r4`）、`emit_ssa_module=14.8ms` |
| `drop_pp_ast_sema`（另次采样） / `clang -x ir -O2` | `~306.5ms` / `~348.9ms` | — | 其余为驱动与文件 I/O 开销 |

**关键结论（R6 诚实记录）**：在当前架构下，`verify_ssa` + `optimize_ssa` + `emit_ssa_module` + `clone` 仅占 `kernel/sysctl.c` 的 **`1.4%`（`56.5ms`）** 与 24-TU 的 **`1.1%`（`432.0ms`）**；真正主导墙钟耗时的是 **`preproc`（`~33.6%`）+ `parse`（`~19.6%`）+ `sema`（`~10.0%`）+ 大体量 `Arc` token 树释放**（合计 `> 63%`）。因此仅靠优化后端 `verify_ssa`/`emit` 无法单独将整体加速比推至 `>= 1.4x–1.5x`。

### 10.2 已落地的无损确定性优化

- **`utiny-ir`（`crates/utiny-ir/src/ssa/verify.rs` `2,945 <= 2,950` LOC、`types.rs`）**：
  - `SsaCfg` 新增 `tin`/`tout: Vec<u32>`，在 `SsaCfg::build` 中以扁平 `first_child`/`next_sibling` 迭代 DFS 构造 Euler tour，将 `SsaCfg::dominates` 从沿 `idom` 链回溯改为 **`O(1)`** 区间判断（`tin[a] <= tin[b] && tout[b] <= tout[a]`），且深链 CFG 零栈溢出。
  - 复用 `BlockRefCollector`、零分配 `DomCheckVisitor`、稠密 `SeenDefs`（`Vec<bool>` + 回退 `BTreeSet`）、按需构造 `reach_preds`、借用 `&str` 名称及零 `Vec` 分配 `verify_call_sig_iter`。
  - `types.rs` 为标量 `size_of`/`align_of` 新增 `scalar_layout` 快速路径，避免无谓 `BTreeMap` 分配。
- **`utiny-backend-llvm`（`crates/utiny-backend-llvm/src/emit/{fmt,mod,abi,inst}.rs`）**：
  - 模块级预计算 `ty_strs: Vec<String>`（按 `TypeId` O(1) 借用 `&str`），消除海量 `llvm_ty -> String` 临时分配；`asm_tokens` 改为 `BTreeSet<&str>` 零克隆借用。
  - 新增 `push_u128`/`push_u32`/`write_val_id`/`write_llvm_global_name`/`write_escaped_llvm_str` 直写格式化；`inst.rs` 使用稠密 `Vec<Option<ValRepr>>`、预估容量与跨块缓冲复用，零 `HashMap` 迭代依赖。
- **`utiny-frontend-c`（热路径克制优化）**：
  - `CTokenKind::Ident(String) → CTokenKind::Ident(Arc<str>)`（`c_v2/mod.rs`、`parser/{mod,decl,expr,stmt}.rs`、`tests/c_parser_v3.rs`），直接复用 `PpToken.text` `Arc<str>` 消除标识符堆字符串重复拷贝。
  - `parser/mod.rs::build_line_map` 使用 `Arc::ptr_eq` 活跃文件缓冲快速路径；`preproc/mod.rs::normalize_path` 增加干净路径字节扫描快路径；`preproc/lexer.rs` 为只查不迭代的 `PpStrInterner` 接入确定性 `PpStrBuildHasher`。
  - `preproc/macro_expand.rs` 暴露 `pub(super) fn expand_pending`，`preproc/directives.rs` 跨 chunk 复用 `pending_chunk` 与 `scratch_pragmas` 缓冲。

### 10.3 空闲 BEFORE / AFTER 基准对比（零并发作业）

| 基准 | Wave 5B 基线 | Wave 6C | Track 7D BEFORE（`86cdaeb`） | Track 7D AFTER-1 | Track 7D AFTER-2 | 累计加速比（vs 5B / vs 7D BEFORE） | 字节数一致性 |
|---|---:|---:|---:|---:|---:|---|---|
| `Linux v6.6.70` 24-TU `--emit obj -O2` `w=1` | `52.394s` | `41.946s` | `41.045s`（`sum=41.017s`） | `41.352s`（`sum=41.323s`） | `41.343s`（`sum=41.310s`） | **`1.27x`** / `0.99x`（`+0.7%`） | `24/24 PASS`，**`183,232 B`**（与 BEFORE 逐 TU 一致；Wave 6C 为 `183,248 B`） |
| `Linux v6.6.70` 24-TU `--emit obj -O2` `w=4` | `13.555s` | `11.078s` | `12.091s`（`sum=45.855s`） | `10.745s`（`sum=41.363s`） | **`10.596s`**（`sum=41.076s`） | **`1.28x`** / **`1.14x`**（`sum -10.4%`） | `24/24 PASS`，**`183,232 B`**（`ELF64 REL x86-64`） |
| `musl v1.2.5` clean-merge `N=250` `-O0` `j=1` | — | — | `3.048s`（`82.02 TU/s`） | `3.496s`（`71.51 TU/s`） | `3.153s`（`79.28 TU/s`） | — / `0.97x`（另次复跑 `3.165s–3.241s`） | `rc=0`，**`367,400 B`**（完全一致） |
| `musl v1.2.5` clean-merge `N=250` `-O0` `j=4` | — | — | `1.435s`（`174.19 TU/s`） | `1.502s`（`166.47 TU/s`） | `1.551s`（`161.20 TU/s`） | — / `0.93x`（另次复跑 `1.458s–1.520s`） | `rc=0`，**`367,400 B`**（完全一致） |

- 单 TU `kernel/sysctl.c`（release，3 次实测）：`3.721s` / `3.827s` / `3.854s`（`llvm-ir`: `3.471s`），相对带探针基线 `3.986s`–`4.088s` 下降约 `3%–9%`。
- **关于 `w=4` vs `w=1` 差异的诚实分析**：降低大量堆分配/释放使 4 并发进程下的 CPU 总和从 `45.855s` 骤降至 `41.076s`（`-4.779s`，`-10.4%`），`w=4` 墙钟优于 Wave 6C（`11.078s → 10.596s`）与 Track 7D BEFORE（`12.091s → 10.596s`）；单线程 `w=1`（`41.343s` vs `41.045s`）与 `musl` `-O0`（`3.153s` vs `3.048s`）波动在 `±3.5%` 内，且距离 Wave 5B `1.4x–1.5x` 目标（`37.4s–34.9s` `w=1` / `9.68s–9.04s` `w=4`）仍有差距，**`AC-W7-07` 如实判定为「部分达成」**。后续若推进 `1.5x+`，应将重心放在 `preproc` 零拷贝 token / `FileId` 索引化 `PpLocation` 与 `parse`/`sema` 结构精简。

### 10.4 严格 R2 TDD 红/绿证据与全量仓外语料 `7/7`

| 验证项 | RED / 修复前证据 | GREEN / 实测结果 |
|---|---|---|
| `utiny-ir::ssa_passes::test_v2_w7_perf_01_cfg_euler_tour_dominators_match_idom_walk` | `/tmp/utiny-w7d-red.log`：纯 `E0609`（`no field tin/tout on type SsaCfg`，8 处） | `PASS`（`0.00s`；覆盖菱形/嵌套循环/多前驱 switch/不可达块/`600` 块深链无栈溢出，与暴力 `idom` 链逐对等价） |
| `utiny-backend-llvm::backend_llvm_v3::test_v2_w7_perf_01_emit_type_cache_deterministic` | 新建确定性回归用例（`/tmp/utiny-w7d-green.log`） | `PASS`（`0.00s`；重复 `emit_ssa_module` 输出 `ir1 == ir2` 逐字节一致） |
| `scripts/acceptance/v2-native-corpus.sh cjson lz4 xxhash expat libuv musl busybox` | 首次实跑 `4/7`（`libuv` 缺 `_GNU_SOURCE`/`_POSIX_C_SOURCE=200112`、`musl` 缺 `obj/include` 与 `_XOPEN_SOURCE=700`、`busybox` 缺 `forced_includes: ["include/autoconf.h"]` 与 `c11-native/0.5`） | 修复脚本参数后 **`7/7 PASS`**（`/tmp/utiny-w7d-corpus.log`，未修改 `/tmp/utiny-corpus/`） |

### 10.5 出口门禁与棘轮实测（2026-12-30）

| 门禁 / 棘轮 | 命令 / 产物 | 实测结果 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | `PASS` |
| Lint | `CARGO_INCREMENTAL=0 cargo clippy --locked --workspace --all-targets -- -D warnings`（`/tmp/utiny-w7d-clippy.log`） | `PASS`（`0` warnings，`17.74s`） |
| 工作区全量测试 | `CARGO_INCREMENTAL=0 cargo test --locked --workspace --all-targets`（`/tmp/utiny-w7d-tests.log`） | **`137` suites / `1,049` passed / `0` failed / `0` ignored** |
| ARM64 专项 | `v2_w6_track6b_arm64` + `v2_w7_track7c_arm64` `--nocapture`（`/tmp/utiny-w7d-arm64.log`） | **`4/4 PASS`** / `0` `SKIP`（`23.71s` + `20.09s`；`expat 1,379 B`、`mixed C11+C++20 80 B` 均 `BYTE_IDENTICAL`） |
| Nightly 插件 | `+nightly-2026-12-28` `build` + `test`（`/tmp/utiny-w7d-plugin.log`） | **`19/19 PASS`** / `0` failed / `0` ignored / `0` `SKIP`（`50.14s`；`no_opt_allocas=28,375`、`release_allocas=10,977`、`delta=17,398`、`stdout_bytes=773`） |
| 覆盖率 | `cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w7d-lcov.info --fail-under-lines 80` | **LH/LF `65,420/74,267`（`88.09% >= 88.0%`）** / **DA `65,058/73,239`（`88.83%`）**；`target/llvm-cov-target` 已清理 |
| 全量 C 语料 | `v2-native-corpus.sh cjson lz4 xxhash expat libuv musl busybox`（`/tmp/utiny-w7d-corpus.log`） | **`7/7 PASS`** |
| 自检 | `bash scripts/self-check.sh`（`/tmp/utiny-w7d-selfcheck.log`） | **`4/4 PASS`**（文档同步后复跑确认） |
| `SRC_FILES` | `crates/*/src` `.rs` 文件数 | **`132 <= 150`**（`plugins/*/src = 8`） |
| 单文件上限棘轮 | `crates/*/src` / `plugins/*/src` | `verify.rs = 2,945 <= 2,950`（次大 `lower/stmt.rs = 2,920`；总 `100,713` LOC）/ `intrinsics.rs = 2,240 <= 2,500`（总 `8,020` LOC） |
| `use super::*;` / `*_fn.rs` | `rg`（`crates plugins`）/ `find` | `0` / `0` |
| 受保护文件 diff vs `main` | `Cargo.toml` / `Cargo.lock` / `plugins/rustc_codegen_utiny/Cargo.toml` / `inst.rs` | 空 diff（`0`）；`inst.rs = 33/35` |
| 默认工具链与仓内/语料卫生 | `rustup default` / `git ls-files` / `/tmp/utiny-corpus/` | `stable-x86_64-unknown-linux-gnu`；仓内 `0` 遗留；`/tmp/utiny-corpus/` 未修改；`UTINY_W7D_PROF` 残留 `0` |

> **P2 收口备注（2026-12-30）**：① `crates/utiny-backend-llvm/src/emit/inst.rs` 新增零分配 `DbgSuffix(Option<u32>)`（实现 `Display`），消除 `emit_inst` 与 `emit_term` 中每指令/每终结符 eager `dbg_owned` `String` 分配，并同步更新 `emit_call_arg` / `emit_call_site` / `coerce_int_width` 签名（`rg "dbg_owned" crates/utiny-backend-llvm/src/` 为 `0` 命中，保留全部 `write_dbg` 与 `{dbg}` 插值），补齐单测 `emit::inst::tests::test_v2_w7_p2_dbg_suffix_display`（无 `use super::*;`）及既有 DWARF 测试通过；② 消歧 §8.4 / §9.5 / §10.5 棘轮表中的 `lower/stmt.rs = 2,920`（与 `parser/stmt.rs = 478` 区分）；③ 复跑全量 P2 门禁（`/tmp/utiny-w7-p2-*.log`）：`fmt PASS`、`clippy PASS`（`0` warnings）、全量测试 `137` suites / **`1,050` passed** / `0` failed / `0` ignored（首次并发运行 `probe_cache::tests::test_v2_w5_perf_01_json_codec_roundtrip_and_strict_rejections` 命中既有 `TMPDIR` 测试竞争，复跑全绿）、ARM64 **`4/4 PASS`** / `0 SKIP`、Nightly 插件 `+nightly-2026-12-28` **`19/19 PASS`** / `0` failed / `0` ignored（带 `-L native` / `-rpath` sysroot lib）、`llvm-cov` **LH/LF `65,426/74,273`（`88.09% >= 88.0%`） / DA `65,066/73,247`（`88.83%`）**（`target/llvm-cov-target` 已清理）、`self-check.sh` **`4/4 PASS`**；棘轮：`SRC_FILES = 132 <= 150`（`plugins/*/src = 8`）、`crates/*/src = 100,736 LOC`（`verify.rs = 2,945`、`lower/stmt.rs = 2,920`）、`plugins/*/src = 8,020 LOC`（`intrinsics.rs = 2,240`）、`use super::*; = 0`、`*_fn.rs = 0`、受保护文件空 diff vs `main`、`rustup default = stable-x86_64-unknown-linux-gnu`。

## 11. Wave 7 验收准则总表（`AC-W7-01..08`）

| ID | 归属 | 实测摘要 | 结论（R6） |
|---|---|---|---|
| `AC-W7-01` | 7A | `parser/`、`toolchain/`、`lower/` 拆分完成，`SRC_FILES=132<=150`、`verify.rs=2,945<=2,950`、`intrinsics.rs=2,240<=2,500`、`use super::*;=0`、`*_fn.rs=0` | **PASS** |
| `AC-W7-02` | 7A | `OpaqueBuiltin` `Index`/`PreInc`/`PostInc`/复合 `Assign` fail-closed `E-C-TYPE` | **PASS** |
| `AC-W7-03` | 7B | 扁平 `Struct` 字节偏移 + `[N x i8]` 离散切片 `SroaPass`，隔离 C11 `%Point` `0` allocas | **PASS** |
| `AC-W7-04` | 7B | `[SimplifyCfg, Sroa, Mem2Reg, InstCombine, ConstProp, Cse, Dce]`（`max_rounds=4`），`inst.rs=33/35`，Rust 隔离归因 `28,375 → 10,977`（`delta=17,398`） | **PASS** |
| `AC-W7-05` | 7C | 全工作区 `llvm-cov` LH/LF `88.02%`（7C）→ `88.04%`（7C-fix）→ **`88.09%`**（7D，`65,420/74,267 >= 88.0%`） | **PASS** |
| `AC-W7-06` | 7C | ARM64 `qemu-aarch64-static` 仓外 `expat`（`1,379 B`）与混合 C11+C++20（`80 B`）`BYTE_IDENTICAL`；全套 `4/4 PASS` / `0 SKIP` | **PASS** |
| `AC-W7-07` | 7D | `verify_ssa` Euler tour + `emit` 类型缓存与直写格式化落地，产物逐 TU 字节一致（`183,232 B`）；`Linux` 24-TU 相对 Wave 5B 为 **`1.27x`**（`w=1` `41.343s`）/ **`1.28x`**（`w=4` `10.596s`，`sum -10.4%`），未达 `>= 1.4x–1.5x`（已定位真实瓶颈在 `preproc`/`parse`/`sema` 占 `>63%` 而后端仅 `1.4%`） | **部分达成（诚实记录瓶颈）** |
| `AC-W7-08` | 7D / 全局 | `7/7` C 语料、`4/4` ARM64、`19/19` 插件、P2 收口（`7d04186`）`1,050` 工作区测试、`88.09%` LH/LF（`65,426/74,273`）/ `88.83%` DA（`65,066/73,247`）、`self-check.sh` `4/4 PASS`、受保护文件空 diff 与文档同步已完成；独立只读终审 **`PASS WITH NOTES`（`0 P0 / 0 P1 / 0 P2`）** | **已签核并合入 `main`** |
