# SPEC-V2-WAVE7 · UTinyCompiler Wave 7 主计划规格（`7A → 7B → 7C → 7D`）

- **状态**：已批准（用户于 2026-12-29/30 签核生效；开发分支 `feat/v2-wave7`）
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

`Track 7A` 已在分支 `feat/v2-wave7` 完成并通过全部出口门禁；`Track 7B`、`Track 7C`、`Track 7D` 尚未执行，对应指标在完成实测前保持 `UNKNOWN` / 待验证。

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

| 模块 | 拆分前（`fns / tests / structs / enums / traits / consts`） | 拆分后合计（`fns / tests / structs / enums / traits / consts`） | 状态 |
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

