# SPEC-V2-REBUILD：UTinyCompiler v2.0 激进重构与 6 大标杆攻坚实施规格书（Wave 0–3）

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
> *本规格书同时遵循仓库 EARS / Given-When-Then 规格规范与 `writing-plans` 实施计划标准。*

**Goal:** 按用户裁决 A1–A5 将 UTinyCompiler 重建为零虚拟机、高内聚、源码净减 ≥52% 的纯原生多语言狭腰编译器基础设施，并按路线 A 最短路径依次攻克 `libuv`、`TinyCore`、`Linux kernel`、`rustc`、Go `cmd/compile` 与 `FastAPI`。

**Architecture:** 彻底移除 3 套解释器/VM、IR v1、`.utir`、死胡同 `utiny-lir`/`c11-emit`、玩具 profile、假标准库与违宪资产；重组为 8–9 个单向无环 DDD 限界上下文（`utiny-base` ← `utiny-abi` ← `utiny-ir` v3 ← `{utiny-db, utiny-frontend-kit, utiny-frontend-c, utiny-bridge-*, utiny-backend-llvm}` ← `utiny-driver` ← `utiny-cli`）；所有语言共享单一正交 SSA 寄存器 IR（Arena + Typed Index + Typestate `Verified` + 统一 Visitor/Rewriter）与 `llvm-ir`（含 `inline asm`/`callbr`/DWARF5）原生后端。

**Tech Stack:** Rust 2024、Cargo workspace、本机 `clang`/`lld`/`ar`（目标三元组驱动，零宿主 `#[cfg]` 泄漏）、仓外 `QEMU`/`ASan`/`UBSan`/`TSan` 验收；第三方依赖受 R5 预审卡（下节）控制。

**Spec:** [UTinyCompiler 项目宪法 v2.0 草案](./constitution.md)（`G0-v2` 签核后为真相源）。

**目标 LOC 曲线（`crates/*/src/`）**：`201,262`（现状，1,248 文件）→ `~160,500`（Wave 1 后）→ **`~85,000–92,000`**（Wave 2 后，≤150 文件，净减 ≥54%）→ **`~45,000–65,000`**（Wave 3 上游桥接完全替换旧玩具前端后）。

---

## Global Constraints

- **语言与构建**：Rust 2024、Cargo workspace、单机 CLI + 同进程 Rust 库，严禁网络服务（C6）。
- **零红线禁区**：零虚拟机/解释器、零 `.utir`/`.utir.lazy`、零 MCP/Agent 编排信封/`llms*.txt`、零假标准库头文件或篡改 `type_traits`、零入库第三方源码与原始构建日志（C3、C7）。
- **质量硬门**：`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace --all-targets`、`cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`（C7）。
- **模块内聚**：废除 300 行机械切文件门禁；启用 DDD 依赖白名单、零循环、`clippy::cognitive_complexity` 与跨文件 `use super::*; < 5%` 棘轮（C7、C11）。
- **正确性不变量**：仅 `SsaModule<Verified>` 可进入优化/后端；缓存命中必须保留 `warning` 且涵盖头文件闭包/宏/标志/工具链指纹；零宿主 `#[cfg(target_os)]` 泄漏至交叉编译输出（C4、C5）。
- **依赖审批**：未经用户在下方 R5 预审卡书面批准前，严禁修改 `Cargo.toml`/`Cargo.lock` 新增第三方 crate（C6、R5）。
- **活体索引限制**：`docs/project/INSTANCE.md` 行数保持 `≤ 80`（`tests/schema_self_check.rs:33`）。

---

## R5 候选依赖评审卡（ADR-022 预审 · 请用户在签核时逐项勾选）

> 所有候选 crate 均为**纯 Rust、零 C/C++ 绑定**，且彼此独立可开关；若某项未获批准，将自动回退至右侧无依赖方案。

| 候选 crate | 引入波次 | 纯 Rust（0 C 绑定） | 替代的自研负债 | 预估净减 LOC | 消除的具体已知缺陷 | 若未批准的回退方案 |
|---|---|---:|---|---:|---|---|
| **`clap`**（`derive` 最小特性） | Wave 2 | 是 | 手写 CLI 解析（`utiny-cli`） | **~1,100** | 根除 `query_commands.rs` 字面量 `"--name=VALUE"`  bug、统一 `CommonOpts` 与 `--help`、拦截未知参数 | 重写单个约 250 行规范解析器（严禁按子命令散落） |
| **`blake3`**（`pure` 特性） | Wave 2 | 是 | 64 位 FNV-1a（`utiny-query`）+ 3 份重复 SHA-256 辅助 | **~200** | 消除 64 位哈希碰撞隐患，统一全仓高速内容寻址指纹 | 复用现有 `sha2` 单一封装函数（删 FNV 与重复实现） |
| **`salsa`** | Wave 2 | 是 | 残缺 `utiny-query`（230）+ `Cache v3`（1,028）+ `query_layers`（247） | **~1,200** | 获得真按需递归红绿验证、Early Cutoff、环检测与无锁读 | 手写 ~450 行最小完整红绿 `utiny-db`（单线程验证+磁盘序列化） |
| **`object`**（`write`/`read` 最小特性） | Wave 2/3 | 是 | 缺符号表的纯 Rust `ar` 写入器（`driver/artifact.rs`） | **~300** | 生成合规 ELF/Mach-O 归档符号表（`/`、`__.SYMDEF`）并校验对象节区 | 调用宿主 `ar rcs` 工具并校验退出码 |
| **`cranelift-codegen` + `cranelift-object`** | Wave 3（可选） | 是 | Debug `-O0` 下外部 `clang` 子进程启动延迟 | 可选加速后端 | 提供无外部进程快速开发态 `.o` 发射（仍由 `lld`/`ld` 链接） | 维持 `llvm-ir` → `clang` 单一主力后端（推荐默认先不启用，待 Wave 3 测速后再决） |

---

## Review Focus（五大最易致命故障面与回归测试锚定）

1. **头文件闭包 / `-D` / `-I` / forced-include 改动失效与 `--deny-warnings` 警告保留** → 同一 Session 内改 `.h` 或宏必触发重编；暖缓存命中仍完整重放 `warning` 并令 `--deny-warnings` 失败 → 锚定 **`TEST-V2-DB-01`、`TEST-V2-DB-02`**（Task 2.1）。
2. **交叉编译目标三元组完全隔离（零宿主 `#[cfg(target_os)]` 泄漏）** → 在 Linux x86_64 宿主指定 `--target-triple aarch64-unknown-linux-gnu`、`aarch64-apple-darwin`、`wasm32-unknown-unknown` 时，datalayout、`stdout` 符号、linker flags 均严格匹配目标而非宿主 → 锚定 **`TEST-V2-TARGET-01`**（Task 1.4、2.3）。
3. **SysV AMD64 与 AAPCS64 ABI 一致性（浮点 HFA 结构体值传递、packed 位域、超对齐、变参 `va_list`）** → 对每个ABI用例与宿主 `clang` 差分校验 `sizeof`/`alignof`/传参寄存器与返回值 → 锚定 **`TEST-V2-ABI-01..04`**（Task 2.1、3A.2、3A.3）。
4. **跨 TU 链接符号隔离（同名 `static` 全局变量、`extern inline`、`weak`/`alias`/`section`）** → `a.c` 与 `b.c` 各自 `static int x` 不得共享存储单元；头文件 `inline` 函数不得引发重复符号错误 → 锚定 **`TEST-V2-LINK-01..02`**（Task 2.3、3A.2）。
5. **对抗性畸形 SSA IR 校验拦截（终结符未定义寄存器、未支配 Phi 操作数、非法 `callbr` 目标、不匹配 `InlineAsm` 操作数类型）** → `verify_ssa` 必返回确定性 `Err` 且绝不抵达后端 → 锚定 **`TEST-V2-IR-VERIFY-01..04`**（Task 2.2）。

---

## EARS 验收需求（`AC-V2-01` .. `AC-V2-12`）

- **AC-V2-01（零虚拟机净化）**：WHEN Wave 1 完成，THEN `rg -n 'utiny-vm|LirInterp|\.utir|minilang|c0-safe|go0' crates/ tests/` SHALL 返回 **0 命中**，且 `cargo build --locked --workspace` 全绿。
- **AC-V2-02（治理与架构边界门）**：WHEN 运行 `cargo test --locked --workspace --test crate_file_layout` 与 `bash scripts/self-check.sh`，THEN 依赖方向白名单、零循环、`utiny-base` 零 IO / 零语言常量、`use super::*;` 棘轮均通过，且仓库内不存在 `tools/utiny-mcp/`、`scripts/refactor/`、`llms*.txt`、`acceptance/{boundary,lang-fixtures}/` 或 `docs/acceptance/*.info`。
- **AC-V2-03（单一正交 SSA IR）**：WHEN 任意前端/桥接向 `utiny-ir` v3 发射模块，THEN 该模块 SHALL 仅使用 ≤35 个正交机器级指令变体，并通过 `verify_ssa()` 转化为 `SsaModule<Verified>` 后才可调用优化或 `NativeEmitter::emit()`。
- **AC-V2-04（真红绿 `utiny-db`）**：WHEN 在相同 `Session` 或跨进程修改任意源文件、头文件、`-D` 宏、`-I` 路径或工具链参数，THEN `utiny-db` SHALL 精确重算受影响单元且与 `--full --jobs 1` 在产出 IR 与诊断（含 `warning`）上 100% 等价。
- **AC-V2-05（洁净 SPI 与零全局状态）**：WHEN 并行构建两个携带不同 `FrontendRegistry` / `BackendRegistry` / `ToolchainPort` 的 `Session`，THEN 两者互不干扰（零全局可变 `RwLock`），且 SPI Trait 中不存在任何 `unreachable!()` 默认方法。
- **AC-V2-06（真 sysroot 与零假标准库）**：WHEN 编译 C/C++ 原生目标，THEN 预处理器 SHALL 从显式 `--sysroot` 或目标真实系统 include 目录解析头文件，并直链目标系统 `libc`/`libpthread`/`libstdc++`，零引用虚拟头文件或 `utiny-stdlib`。
- **AC-V2-07（代码减半与内聚）**：WHEN Wave 2 出口门达成，THEN `crates/*/src/` 总行数 SHALL `≤ 95,000 LOC`（较 201,262 净减 ≥52%），`.rs` 文件数 `≤ 150`，跨文件 `use super::*;` 占比 `< 5%`，`ExplainRegistry` 零重复 ID。
- **AC-V2-08（`libuv` P0 通过）**：WHEN 从仓外锁定 SHA 拉取 `libuv`，THEN `utiny` SHALL 独立编译全部 C TU、链接系统 `libc`/`libpthread` 并跑通 `libuv` 核心测试集，结果与 `clang` 一致且 `ASan`/`UBSan` 零报错。
- **AC-V2-09（`TinyCore` 用户态 P1 通过）**：WHEN 从仓外锁定 SHA 拉取 `musl` 与 `BusyBox`，THEN `utiny` SHALL 编译链接并产出可用用户态二进制，核心命令行为与上游参考编译器一致。
- **AC-V2-10（`Linux kernel tinyconfig` P2 通过）**：WHEN 从仓外准备 `linux` `x86_64 tinyconfig`，THEN 100% 所需 C TU 经过 `utiny` 前端 → SSA IR → `utiny-backend-llvm`（含 inline asm 与 `callbr`）并链接出 `vmlinux`/`bzImage`，QEMU 启动到达内核初始化锚点，编译吞吐 `≥ 50 TU/s`。
- **AC-V2-11（上游桥接打通 `rustc` / Go / C++ / `FastAPI`）**：WHEN 对应 Track 3B 桥接 crate 就绪，THEN 各自复用同一 `utiny-ir` + `utiny-abi` + `utiny-backend-llvm` 狭腰，验收通过后旧残缺玩具前端全部退役删除。
- **AC-V2-12（纯原生 CLI 与 Sanitizer 门）**：WHEN 使用 `utiny build --sanitize=address,undefined,thread` 或默认 `utiny build`，THEN CLI 严格遵守 `diagnostic-json.schema.json`（零 Agent 控制信封字段），失败绝不发布残缺二进制。

### 核心 Given-When-Then 场景

- **GWT-1（缓存警告不丢失）**：Given 含 `warning` 的 C 模块已完成首次 `utiny check --deny-warnings`（退出码非 0）；When 不改源码立即重跑第二次；Then 命中 `utiny-db` 缓存但**仍重放同一 `warning` 并以非 0 退出**（`TEST-V2-DB-02`）。
- **GWT-2（`static` 全局隔离）**：Given `a.c` 含 `static int g = 1; int fa(void){ return ++g; }`，`b.c` 含 `static int g = 100; int fb(void){ return ++g; }`；When 经 `utiny build` 链接运行 `fa() + fb()`；Then 返回 `103` 且与 `clang` 一致（`TEST-V2-LINK-01`）。
- **GWT-3（`asm goto` / `callbr`）**：Given 含 GNU `asm goto("jmp %l[target]" : : : : target)` 的 C 函数；When 经 `utiny build --emit llvm-ir` 编译并运行；Then 生成合法 LLVM `callbr` 并跳转至 `target` 标签，产物与 `clang` 一致（`TEST-V2-ASM-GOTO-01`）。

---

## Wave 0：治理复位与违宪噪音清理（零 Rust 业务代码改动，净减 `>263,000` 非源码行）

> **目标与回滚边界**：每个 Task 独立 `git commit`，回滚仅需 `git revert`。

### Task 0.1：落盘宪法 v2.0、`AGENTS.md` v2.0 与规格状态复位

**Files:**
- Create: `docs/archive/constitution-v0.1-2026-12.md`
- Modify: `docs/specs/constitution.md`、`AGENTS.md`、`docs/specs/README.md`、`docs/project/INSTANCE.md`（严守 `≤ 80` 行）

**Interfaces:**
- Consumes: 用户签核的 [constitution-v2-draft.md](./constitution.md)
- Produces: 生效中的 `docs/specs/constitution.md` (v2.0) 与 `AGENTS.md` (v2.0)

- [ ] **Step 1: 归档旧宪法并替换为 v2.0**（含同步替换 `AGENTS.md`、更新 `docs/specs/README.md` 将旧 VM/v0.1–0.7 规格标 `DEPRECATED (v2.0)` 并链接本规格书、更新 `INSTANCE.md` 保持 `≤ 80` 行且保留 `G5.5` 与新增 `G0-v2` 审批行）。
- [ ] **Step 2: 校验文档门禁**
  Run: `test "$(wc -l < docs/project/INSTANCE.md)" -le 80 && test "$(wc -l < AGENTS.md)" -le 50 && grep -q '版本：2.0' docs/specs/constitution.md`
  Expected: exit 0，无报错。
- [ ] **Step 3: 提交**
  `git commit -m "docs(governance): ratify constitution v2.0 and AGENTS.md v2.0 (G0-v2)"`

### Task 0.2：废除 300 行机械切文件门禁，建立纯架构边界门

**Files:**
- Delete: `tests/crate_file_oversize/mod.rs`、`tests/frontend_oversize/mod.rs`、`scripts/refactor/`（15 文件 / `-6,970` 行）
- Modify: `tests/crate_file_layout.rs`、`tests/frontend_crate_layout.rs`、`scripts/posttool-rust-gate.py`、`docs/coding/style-and-naming.md`

**Interfaces:**
- Produces: `TEST-ARCH-01`（依赖方向白名单与零循环）、`TEST-ARCH-02`（禁止非授权第三方依赖变化）、`TEST-ARCH-03`（`use super::*;` 文件占比棘轮：初始记录当前基线 `75.1%`，只允许下降直至 `< 5%`）、`TEST-ARCH-04`（禁止新增 `*_fn.rs` / `*_2.rs` 命名）。

- [ ] **Step 1: 先写失败测试确认新规则可拦截违规**（构造内存样本断言依赖越界、`use super::*;` 飙升及 `foo_fn.rs` 触发违规）。
- [ ] **Step 2: Run verification (Red)**
  Run: `cargo test --locked --workspace --test crate_file_layout`
  Expected: 新增自测按预期捕获注入违规。
- [ ] **Step 3: 移除 `LIMIT = 300` 门禁与 `scripts/refactor/`，修复 `scripts/posttool-rust-gate.py` 仅执行 `rustfmt --check`（删除失效的 `OVERSIZE_FILES` 解析）。**
- [ ] **Step 4: Run verification (Green)**
  Run: `cargo test --locked --workspace --test crate_file_layout --test frontend_crate_layout && python3 -m unittest discover -s scripts -p 'test_*posttool*.py'`
  Expected: PASS（exit 0）。
- [ ] **Step 5: Commit**
  `git commit -m "chore(layout): repeal 300-line guillotine, drop scripts/refactor, enforce architecture boundaries"`

### Task 0.3：清理违宪资产（MCP / `llms*.txt` / 22 万行入库源码 / 原始日志）

**Files:**
- Delete: `tools/utiny-mcp/`（`-587` 行）、`llms.txt`、`llms-full.txt`、`tests/llms_txt_sync.rs`（`-225` 行）、`acceptance/boundary/` 与 `acceptance/lang-fixtures/`（`-220,743` 行 / 471 文件）、`docs/acceptance/evidence/*.{info,log,txt}` 等原始构建产物（`-35,445` 行）
- Create: `scripts/corpus/fetch-corpus.sh`（按锁定 commit SHA 将外部开源项目浅克隆至 `${TMPDIR:-/tmp}/utiny-corpus`，绝不写入主仓库）
- Modify: `scripts/self-check.sh`（移除 `llms_txt_sync` 调用，修复无预构建依赖问题）、`.github/workflows/ci.yml`（同步移除 `llms_txt_sync` 并核验所有 `--test` 目标真实存在）

- [ ] **Step 1: 清理违宪与噪音目录，创建 `scripts/corpus/fetch-corpus.sh` 并更新 `self-check.sh` / `ci.yml`。**
- [ ] **Step 2: 校验 Wave 0 出口门**
  Run: `bash scripts/self-check.sh && cargo test --locked --workspace --test schema_self_check && test ! -d tools/utiny-mcp && test ! -d acceptance/lang-fixtures && test ! -f llms.txt`
  Expected: 输出 `PASS: self-check`，`schema_self_check` 4/4 PASS，exit 0。
- [ ] **Step 3: Commit**
  `git commit -m "chore(cleanup): remove constitutional violations (utiny-mcp, vendored OSS, raw logs, llms*.txt)"`

---

## Wave 1：VM 全线退场与死胡同切除（`crates/*/src/`：`201,262 → ~160,500 LOC`，净减 `~40,700` src LOC）

### Task 1.1：删除 IR v1 + VM #1 + `c0-safe/0.1` + `go0/0.1` + `lift_v1`（`-5,833` src LOC）

**Files:**
- Delete: `crates/utiny-ir/src/{artifact.rs,verify.rs,verify/,vm.rs,vm/,v2/lift_v1/}`、`crates/utiny-frontend-c/src/c0/`、`crates/utiny-frontend-go/src/go0/`、`crates/utiny-driver/src/diagnostics/{c0,go0}.rs`、`tests/{c0,go0,lift_v1_to_lir}.rs`、`crates/utiny-ir/tests/lift_v1_v2.rs`
- Modify: `crates/utiny-ir/src/lib.rs`、`crates/utiny-frontend-spi/src/{spi,lib,facts}.rs`（去除 `WholeProjectV1`、`FrontendProgram::V1`、`BodyCache` V1、`EntityKind` V1 分支）、`crates/utiny-frontend-c/src/adapters/`、`crates/utiny-frontend-go/src/adapters/`、`crates/utiny-core/src/project/c0_profile.rs`、`crates/utiny-driver/src/{analyze,outcomes,semantic_index}.rs`

**Interfaces:**
- Removes: `ProgramIr`、`VerifiedIr`、`utiny_ir::vm`、`CompilationMode::WholeProjectV1`、`C0Frontend`、`Go0Frontend`、`lift_v1_to_v2`

- [ ] **Step 1: 删除上述 V1 文件与测试，清理所有 `WholeProjectV1` / `FrontendProgram::V1` 枚举分支。**
- [ ] **Step 2: Run verification**
  Run: `cargo check --locked --workspace --all-targets && rg -n 'WholeProjectV1|utiny_ir::vm|c0-safe/0\.1|go0/0\.1' crates/ || true`
  Expected: `cargo check` 通过（或在与 Task 1.2/1.5 联动前仅存预期测试待迁），`rg` 无生产代码命中。
- [ ] **Step 3: Commit**
  `git commit -m "refactor!: drop IR v1, VM #1, lift_v1, c0-safe/0.1 and go0/0.1"`

### Task 1.2：删除 IR v2 VM #2、`.utir`/`.lazy`、`ub_lifetime`、`--explore-concurrency` 与 VM #3 `LirInterp`（`-13,681` src LOC + `-1,071` VM #3）

**Files:**
- Delete:
  - `crates/utiny-ir/src/v2/{vm.rs,vm/,dyn_runtime.rs,dyn_runtime/,memory.rs,memory/,bigint.rs,bigint/,artifact.rs,artifact/,materialize.rs,verify/ub_lifetime/}`
  - `crates/utiny-frontend-python/src/lower/lazy_partition_fn.rs`
  - `crates/utiny-driver/src/artifact_io/{explore_run,miri_run,side_table_fn}.rs`、`crates/utiny-driver/src/diagnostics/{vm,miri,expl,ub,artifact}.rs`
  - `tests/common/lir_interp.rs`、`tests/common/lir_interp/iface.rs`
  - 14 个纯 VM/Miri/Explore/Artifact 测试：`tests/{ir_vm,m6_parity_compat,artifact,p51d_ub_lifecycle}.rs`、`crates/utiny-driver/tests/{p51a_miri_mode,p51b_explore_concurrency,p51d_check_miri,artifact_lazy_side_table}.rs`、`crates/utiny-cli/tests/{p51a_miri_cli,p51b_explore_cli,p51d_check_miri_cli}.rs` 等
- Modify: `crates/utiny-frontend-python/src/lexer/lex_punct.rs:112-120`（3 行改调 `utiny_core::numerics::BigInt`）、`crates/utiny-core/src/numerics/`（删 10 个无调用者的 VM-only 评估函数，`-220` 行）、`crates/utiny-driver/src/session.rs`（移除 `check_miri`）、`crates/utiny-driver/src/artifact_io/{publish_build_fn,temp_sequence}.rs`、`crates/utiny-cli/src/{run_commands,options,check_build,command_line}.rs`、`crates/utiny-ir/src/v2/inst/program.rs`（移除 `lazy_functions`）

- [ ] **Step 1: 迁移 `lex_punct.rs` 3 行至 `utiny_core::numerics::BigInt`。**
- [ ] **Step 2: 整块切除 VM #2、VM #3、`.utir`/`.lazy`、`ub_lifetime`、`--miri` 与 `--explore-concurrency` 及其测试。**
- [ ] **Step 3: Run verification**
  Run: `cargo check --locked --workspace --lib --bins && rg -n 'DetBigInt|execute_v2|LirInterp|lazy_functions|check_miri|explore_concurrency' crates/ || true`
  Expected: 核心库与二进制编过，`rg` 0 生产命中。
- [ ] **Step 4: Commit**
  `git commit -m "refactor!: remove VM #2, VM #3 (LirInterp), .utir/.lazy, and miri/explore paths"`

### Task 1.3：删除死胡同 `utiny-lir` + `c11-emit`（`-13,141` src LOC + `-3,309` test LOC）

**Files:**
- Delete: `crates/utiny-lir/`（`-10,356`）、`crates/utiny-backend/src/c11/`（`-2,706`）、`crates/utiny-driver/src/lower_to_lir.rs`（`-79`）、`tests/lir_*.rs`、`tests/backend_c11_*.rs`、`tests/backend_p2_4_c11_differential.rs`
- Modify: `Cargo.toml`（移除 `utiny-lir` 成员）、`crates/utiny-backend/Cargo.toml`、`crates/utiny-backend/src/{lib,registry,spi,pipeline}.rs`（暂由 `llvm-ir` 直接承接 `VerifiedIrV2` 直到 Wave 2 切入 SSA IR v3）、`crates/utiny-driver/Cargo.toml`

- [ ] **Step 1: 删除上述 crate/目录/测试并从 workspace 摘除。**
- [ ] **Step 2: Run verification**
  Run: `cargo build --locked --workspace && cargo test --locked --workspace --test backend_spi_contract`
  Expected: PASS（exit 0）。
- [ ] **Step 3: Commit**
  `git commit -m "refactor!: remove bypassed utiny-lir and subset-only c11-emit backend"`

### Task 1.4：删除 `minilang`、合并 13 profile、清退 `utiny-query` 剧院并止血 3 处 P0/P1 现存 Bug（`-7,578` src LOC）

**Files:**
- Delete: `crates/utiny-frontend-minilang/`（`-5,408`）、`crates/utiny-query/`（`-230`）、`crates/utiny-driver/src/{query_layers,query_runner,semantic_index}.rs`（`-646`）、`crates/utiny-cli/src/{query_commands,info_commands}.rs`（`-194`）、`crates/utiny-driver/tests/p42*.rs`、`crates/utiny-cli/tests/query_cli.rs`
- Modify:
  - `Cargo.toml`（移除 `utiny-frontend-minilang`、`utiny-query`）
  - `crates/utiny-frontends/src/registry.rs`（13 个历史 profile 收敛为 `c`、`cpp`、`go`、`rust`、`python` 5 个洁净语言 + `--std` 选项）
  - `crates/utiny-driver/src/artifact_io/temp_sequence.rs`（**Bugfix**：将 `W-NATIVE-SAFETY-DISABLED` 提前至终审前，使 `--deny-warnings` 正确拦截）
  - `crates/utiny-backend/src/codegen/{int_bits,go_int_min_const_fn}.rs`、`crates/utiny-backend/src/driver/link.rs`（**Bugfix**：消灭宿主 `#[cfg(target_os)]`，改为严格读取 `TargetSpec`/triple）
  - `crates/utiny-backend/resources/rt_go.c:436-452,565-575`（**Bugfix**：修复 x86_64 8 字节栈顶越界写与 ARM64 漏保存 `d8..d15`；Wave 3B.2 前暂保正确性）
- Test: 新增 `TEST-V2-TARGET-01`（在 `tests/platform_cross_matrix.rs` 验证 Linux/Darwin/Wasm32 交叉生成文本零宿主符号泄漏）与 `TEST-V2-DENY-WARN-01`（`--safety-checks off --deny-warnings` 必失败）。

- [ ] **Step 1: 先写 `TEST-V2-TARGET-01` 与 `TEST-V2-DENY-WARN-01` 并运行确认红态。**
- [ ] **Step 2: 执行删除、profile 合并与 3 处止血修复。**
- [ ] **Step 3: 重跑新增测试确认绿态。**
  Run: `cargo test --locked --workspace --test platform_cross_matrix --test compiler_cli`
  Expected: PASS。
- [ ] **Step 4: Commit**
  `git commit -m "refactor!: drop minilang/utiny-query/13-profile sprawl and fix target/deny-warnings/rt_go bugs"`

### Task 1.5：默认原生构建、`--sanitize` 与全量测试套件迁移至上游差分 Oracle

**Files:**
- Create: `tests/common/native_oracle.rs`（统一辅助：`compile_and_run_utiny(src, opt, sanitize)` 与 `compile_and_run_ref(clang/gcc/go/rustc/python3)`，逐字节比对 stdout/stderr/exit_code）
- Modify: `src/lib.rs`（删除 `pub use utiny_ir::vm`、`c0`、`go0`、`RunOutcome` 等 VM 导出）、`crates/utiny-cli/src/{check_build,command_line,run_commands}.rs`（`utiny build` 默认 `--target native --emit exe`，新增 `--sanitize=address,undefined,thread`）、85 个原纯 VM 测试与 23 个双跑测试（切至 `native_oracle` 并合并重复版本矩阵，删减过时用例）

- [ ] **Step 1: 实现 `native_oracle.rs` 并更新 CLI 默认行为与 `--sanitize` 参数透传。**
- [ ] **Step 2: 逐套件将保留下来的 C/Go/C++/Rust/Python 前端与 ABI 测试迁移至 `native_oracle`（删掉双跑测试的 VM 半边）。**
- [ ] **Step 3: 核验 Wave 1 出口门**
  Run: `cargo build --locked --workspace && cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets -- -D warnings && cargo test --locked --workspace --all-targets && cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`
  Expected: 全绿，且 `crates/*/src/` 总 LOC `≤ 165,000`、`rg -n 'utiny-vm|LirInterp|\.utir|minilang' crates/ tests/` 返回 0 命中。
- [ ] **Step 4: Commit**
  `git commit -m "feat!: default native builds with --sanitize and migrate oracle tests off VM"`

---

## Wave 2：狭腰重建（Clean Arch + DDD + 单一 SSA IR + 碎片合并，`~160,500 → ~85,000–92,000 LOC`，文件数 `≤ 150`）

> 若用户在 R5 预审卡批准了对应依赖（`clap`/`blake3`/`salsa`/`object`），在本波次对应 Task 一次性写入 `Cargo.toml` 并附带批准记录至 `docs/project/INSTANCE.md`。

### Task 2.1：DDD 限界上下文拆分——`utiny-base` + `utiny-abi` + `utiny-db`

**Files:**
- Create / Rename: `crates/utiny-base/`（自 `utiny-core` 剥离纯零 IO 核心）、`crates/utiny-abi/`（统一 TargetSpec/DataLayout/SysV+AAPCS64+Wasm32 聚合强转/`utiny_abi.h`）、`crates/utiny-db/`（真按需红绿增量引擎，完全替换 `driver/cache/`）
- Modify: `crates/utiny-driver/`（`SourceStore` / `ArtifactSink` / `WorkspaceDiscoverer` Ports + Adapters 下沉至此，从 `utiny-base` 彻底剥离 `std::fs` 与构建系统解析器）

**Interfaces:**
- Produces (`utiny-base`): `SourceId`, `Span`, `Severity`, `Stage`, `Diagnostic`, `DiagnosticBag`, `InternedStr`, `BigInt`, `levenshtein_distance`（全仓唯一）
- Produces (`utiny-abi`): `TargetSpec`, `AbiClass`, `classify_aggregate(&TargetSpec, &TypeLayout) -> Result<AbiPlan, AbiError>`, `emit_c_header(&AbiManifest) -> String`
- Produces (`utiny-db`): `CompilationDb`（输入：`set_source`, `set_header`, `set_defines`, `set_flags`, `set_toolchain_fp`；查询：`parse_unit`, `compile_unit_ir`, `emit_object`，均返回 `(T, Vec<Diagnostic>)`）

- [ ] **Step 1: 先写失败测试 `TEST-V2-DB-01`（改 `.h` / `-D` / `-I` 必失效重算）、`TEST-V2-DB-02`（暖缓存命中仍重放 `warning` 并令 `--deny-warnings` 失败）、`TEST-V2-ABI-01`（SysV/AAPCS64 浮点 HFA 结构体值传递与超对齐与 `clang` 差分一致）及 `TEST-ARCH-01`（`utiny-base` 零 `std::fs`、零 `serde_json` 公开泄露、零语言常量）。**
- [ ] **Step 2: Run verification (Red)** — 确认新测试失败。
- [ ] **Step 3: 实施 `utiny-base`、`utiny-abi`、`utiny-db`（若批准 `blake3`+`salsa`，直接使用；否则按回退方案使用 `sha2` + 最小红绿引擎）并接入 `utiny-driver`。**
- [ ] **Step 4: Run verification (Green)**
  Run: `cargo test --locked --workspace --test db_incremental_parity --test abi_layout_conformance --test crate_file_layout`
  Expected: PASS（exit 0）。
- [ ] **Step 5: Commit**
  `git commit -m "refactor(arch): split pure utiny-base, utiny-abi and real red-green utiny-db"`

### Task 2.2：单一正交 SSA 寄存器 IR v3（Typestate + Arena Idx + 统一 Visitor）

**Files:**
- Create / Rewrite: `crates/utiny-ir/src/{types.rs,module.rs,inst.rs,arena.rs,visitor.rs,verify.rs,builder.rs,linker.rs,text.rs}`（共 ~9 个高内聚文件替代旧 172 个微文件）

**Interfaces:**
- Produces:
  - `pub struct ValueId(u32); pub struct BlockId(u32); pub struct TypeId(u32); pub struct FuncId(u32); pub struct GlobalId(u32);`
  - `pub enum Inst`（≤35 变体：`Const*`, `IAdd/ISub/...`, `FAdd/...`, `ICmp/FCmp`, `Trunc/ZExt/SExt/FpCast/BitCast/PtrToInt/IntToPtr`, `Alloca`, `Load { atomic, volatile }`, `Store { atomic, volatile }`, `Gep`, `Memcpy/Memset`, `Call`, `CallIndirect`, `Phi`, `InlineAsm`）
  - `pub enum Term { Br(BlockId), CondBr { cond, then_bb, else_bb }, Switch { .. }, CallBr { asm, normal, indirect: Vec<BlockId> }, Ret(Option<ValueId>), Unreachable, Trap(TrapCode) }`
  - `pub struct SsaModule<State>`（`Unverified` / `Verified` Typestate）
  - `pub trait IrVisitor` & `pub trait IrRewriter`（集中遍历所有操作数、类型与块目标）
  - `pub fn verify_ssa(m: SsaModule<Unverified>) -> Result<SsaModule<Verified>, DiagnosticBag>`

- [ ] **Step 1: 先写对抗负例测试 `TEST-V2-IR-VERIFY-01..04`（终结符未定义寄存器、Phi 非前驱/非块首/未支配、`CallBr` 悬垂块、`InlineAsm` 操作数类型不符）与 `TEST-V2-IR-VISITOR-01`（多模块重定位涵盖 `InlineAsm` 与 `GlobalData` `TypeId`）。**
- [ ] **Step 2: Run verification (Red)** — 确认失败。
- [ ] **Step 3: 实现 `utiny-ir` v3 并由 `IrVisitor`/`IrRewriter` 统一驱动校验、重定位与 Span 抽取。**
- [ ] **Step 4: Run verification (Green)**
  Run: `cargo test --locked -p utiny-ir`
  Expected: PASS（exit 0）。
- [ ] **Step 5: Commit**
  `git commit -m "feat(ir)!: replace 110-op stack IR v2 with ~30-op orthogonal SSA IR v3, Typestate and Visitor"`

### Task 2.3：净化后端 SPI、直发射 LLVM IR（含 `InlineAsm`/`CallBr`/DWARF5）并清零假标准库

**Files:**
- Rewrite: `crates/utiny-backend/` → `crates/utiny-backend-llvm/src/{spi.rs,emit.rs,dwarf.rs,toolchain.rs,archive.rs}`（显式 DI `ToolchainPort`，删除 ADR-021 `/usr/bin/env` 包装与所有硬编码语言逻辑）
- Delete: `crates/utiny-stdlib/`（`-6,664` src LOC + `-3,814` 资源行；不再向原生构建注入任何假头文件或字节码库）
- Modify: `crates/utiny-driver/`（默认透传真实目标 `--sysroot` / 系统 include 搜索路径与系统 `-lc`/`-lm`/`-lpthread`）

**Interfaces:**
- Produces: `pub trait NativeEmitter: Send + Sync { fn emit(&self, module: &SsaModule<Verified>, opts: &EmitOpts) -> Result<EmittedUnit, DiagnosticBag>; }`；`pub trait ToolchainPort: Send + Sync { fn run(&self, cmd: &ToolchainCmd) -> Result<ToolchainOutput, Diagnostic>; }`

- [ ] **Step 1: 先写 `TEST-V2-LINK-01`（双 TU `static` 全局隔离）、`TEST-V2-ASM-GOTO-01`（`InlineAsm` + `CallBr`）、`TEST-V2-LIB-01`（`staticlib` 带符号表可被外部 `clang` 链接、`cdylib` 启用 `-fPIC`）、`TEST-V2-DWARF-01`（真实 `!DISubprogram` 行号与 `!DILocalVariable` 存在）。**
- [ ] **Step 2: 实现 `utiny-backend-llvm`（对接 `SsaModule<Verified>`）、使用 `object`（或 `ar rcs`）生成合规静态归档、删除 `crates/utiny-stdlib/`。**
- [ ] **Step 3: 校验测试转绿**
  Run: `cargo test --locked -p utiny-backend-llvm --test backend_spi_contract --test abi_sym06_codegen`
  Expected: PASS（exit 0）。
- [ ] **Step 4: Commit**
  `git commit -m "refactor(backend)!: emit LLVM IR from SSA v3 with DWARF5/InlineAsm/CallBr and drop fake utiny-stdlib"`

### Task 2.4：合并 1,248 微文件、重构无 `unreachable!()` SPI、宏化 `ExplainRegistry` 与重构 CLI

**Files:**
- Modify: 全仓所有保留 crate（合并全部 `*_fn.rs` / `*_2.rs` / 碎片 `impl`，文件数降至 **`≤ 150`**，消除 `use super::*;` 至 `< 5%` 与无意义 `pub(super)`）；拆分 `utiny-frontend-spi` 为 `FrontendMetadata`、`WorkspaceDiscoverer`、`UnitCompiler`、`DiagnosticCatalog`；将 42 个分散 `explain` 文件合并为单一声明式 `define_diagnostics!` 宏（附单测 `TEST-V2-DIAG-UNIQUE-01` 断言零重复 ID）；`utiny-cli` 迁至 `clap`（或单一规范解析器）。

- [ ] **Step 1: 先写 `TEST-V2-DIAG-UNIQUE-01`（遍历全部诊断码断言无重复、无空 `summary`/`rule`/`bad`/`good`）并确认现状有 8 个重复 ID（红态）。**
- [ ] **Step 2: 执行微文件内聚合并、SPI 拆分、声明式诊断表与 CLI 重构。**
- [ ] **Step 3: 校验测试转绿**
  Run: `cargo test --locked --workspace --test rustc_diagnostics_parity --test pure_compiler_cli_contract --test frontend_spi_contract`
  Expected: PASS（exit 0）。
- [ ] **Step 4: Commit**
  `git commit -m "refactor: consolidate micro-files, split clean SPI, deduplicate ExplainRegistry and unify CLI"`

### Task 2.5：建设强壮 `utiny-frontend-kit` 与前端去重（达成总 LOC ≤ 95,000）

**Files:**
- Expand: `crates/utiny-frontend-kit/src/{cursor.rs,token_stream.rs,pratt.rs,ssa_builder.rs,scope.rs,layout.rs,diag.rs,depth.rs}`
- Modify: 各保留前端统一复用 `utiny-frontend-kit`，彻底删除重复的 `FnBuilder`、词法扫描、恢复预算、结构体偏移计算与重复 `levenshtein`；将 `utiny-frontend-c` 与 `utiny-frontend-cpp` 共享底座抽离。

- [ ] **Step 1: 迁移共性基础设施并为 `utiny-frontend-kit` 补齐单元测试。**
- [ ] **Step 2: 校验 Wave 2 出口门**
  Run: `cargo build --locked --workspace && cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets -- -D warnings && cargo test --locked --workspace --all-targets && cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`
  Expected: 全部绿态；`crates/*/src/` 总 LOC `≤ 95,000`、`find crates -path '*/src/*.rs' | wc -l ≤ 150`、`use super::*; < 5%`、Review Focus 全部 5 组回归测试绿态。
- [ ] **Step 3: Commit**
  `git commit -m "refactor(frontends): build utiny-frontend-kit and hit <=95K LOC Wave 2 target"`

---

## Wave 3：路线 A——6 大标杆工程递进攻坚

### Track 3A：唯一自研工业级 C11/C23/GNU11 前端（四阶段架构：PP-Token 流 → AST → Typed HIR → SSA IR v3）

#### Task 3A.1：工业级 PP-Token 流预处理器
- **Files:** `crates/utiny-frontend-c/src/preproc/{mod.rs,lexer.rs,macro_expand.rs,if_eval.rs,directives.rs,predefined.rs,search.rs}`
- **交付**：Prosser token hide-set 宏展开（完整 rescan/arity/`#`/`##`）；有符号/无符号 64 位短路 `#if`（含八/十六/二进制与字符转义）；`__has_include`/`__has_include_next`/`__has_builtin`/`__has_attribute`；宏操作数 `#include`、`#include_next`、`#pragma pack`/`_Pragma`、`#line`、保真续行 `__LINE__`；按 `TargetSpec` 发射完整预定义宏（`__GNUC__`、`__x86_64__`/`__aarch64__`、`__linux__`/`__ELF__`/`__LP64__` 等）与真实 sysroot 搜索路径。
- **验收测试**：`TEST-V2-PP-01..06`（`#if -1 < 0`、`#if 0 && (1/0)`、`#if __has_builtin(x) || 1`、宏 `#include`、`#include_next`、续行 `__LINE__`）全绿。

#### Task 3A.2（P0 里程碑）：攻克 **`libuv`**
- **Files:** `crates/utiny-frontend-c/src/{ast.rs,parser.rs,sema.rs,attrs.rs,lower.rs}`、`crates/utiny-backend-llvm/src/emit.rs`
- **交付**：完整 `va_list`/变参 ABI（对接真 `<stdarg.h>`）；`_Atomic` 与 `__atomic_*`/`__sync_*` 映射 LLVM 原子指令；完整 `sizeof(expr)`（含全局/表达式类型）；跨 TU `static`/`extern`/`inline`/`weak`/`visibility` 正确链接属性；完整 `__attribute__((aligned/packed/section/weak/alias/cleanup/constructor/destructor/noreturn/format/visibility))`；SysV/AAPCS64 HFA 浮点结构体值传递。
- **出口门**：运行 `bash scripts/corpus/fetch-corpus.sh libuv` → `utiny build` 编译全部 C TU + 链接系统 `libc`/`libpthread` → 运行 `libuv` 核心测试套与 `clang` 结果一致且 `ASan`/`UBSan` 零报错。

#### Task 3A.3（P1 里程碑）：攻克 **`TinyCore` 用户态（`musl` + `BusyBox`）**
- **交付**：真 `i128`/`__int128`；`long double`（x87 80-bit / IEEE binary128）；`__typeof__`/`__typeof`/`__auto_type`；嵌套与范围指定初始化 `[0 ... 3] = v`；语句表达式 `({...})`；多维 VLA 与 `llvm.stacksave`/`stackrestore`；packed 位域精确 SysV ABI；文件级 `asm(".symver ...")`、`register ... asm("reg")`；全套 `__builtin_{clz,ctz,ffs,popcount,bswap,parity,overflow,constant_p,expect,unreachable,alloca,memcpy,memset,memmove}`。
- **出口门**：仓外锁定 SHA `musl` libc 与 `BusyBox` 经 `utiny` 编译链接成功，基础命令输出与上游 `gcc`/`clang` 构建差分一致。

#### Task 3A.4（P2 里程碑）：攻克 **`Linux kernel`（`x86_64 tinyconfig` 可启动镜像）**
- **交付**：`utiny-backend-llvm` 完整发射 GNU 扩展内联汇编与 `asm goto`（LLVM `callbr`）；`utiny-driver` 支持 `-ffreestanding`、`-nostdlib`、`-mcmodel=kernel`、`-mno-red-zone`、`-mgeneral-regs-only`、`-T <script>.ld` 链接脚本与多段节区（`.init.text`/`.altinstructions`/`__jump_table`）；优化预处理器与解析器单趟性能至 **`≥ 50 TU/s`**。
- **出口门**：仓外准备 `linux` `x86_64 tinyconfig`，100% 所需 C TU 过 `utiny` 前端/SSA IR/LLVM 后端并链接出 `vmlinux`/`bzImage`，QEMU 启动到达内核初始化锚点。

---

### Track 3B：Scheme Alpha 三层正交狭腰 + 双轨 Rust（2026-12-28 用户签核，验收通过即按 C11 退役旧残缺 IR v2 玩具前端）

- **Tier 1（SSA IR 狭腰）**：
  - C11/C23/GNU11（Track 3A 已完结）直通 `SsaModule<Verified>`。
  - Python 强类型热路径 AOT（`utiny-bridge-python`）：Python AST → `SsaModule<Verified>` → `.cpython-312-*.so`，对接宿主 CPython 运行真实 `FastAPI` / `Starlette` / `Pydantic v2` / `Uvicorn`。
  - 独立 nightly 插件 `plugins/rustc_codegen_utiny`（实现 `rustc_codegen_ssa::CodegenBackend`，将 MIR 降级至 `SsaModule<Verified>` → `utiny-backend-llvm`；分阶段验收 `no_std` → `core` → `serde`；置于根 workspace `members` 之外以保持主 workspace 稳定工具链 Rust 1.85）。
- **Tier 2（LLVM-18 IR / 跨语言 LTO 狭腰（文本 .ll 经 llvm-link + opt））**：
  - `utiny-backend-llvm` 支持 `--lto`（`llvm-link` + `opt`），打通 C（SSA v3）↔ C++20（`clang++ 18.1.3`）↔ Python-AOT（SSA v3）跨语言内联、常量折叠与死代码消除。
- **Tier 3（统一增量图 + 强 ABI 狭腰）**：
  - 同行 `ModularSsaV3` 单元使用 `utiny-db` 增量缓存；`NativeBridge` 单元按各桥接里程碑逐步接入缓存。跨语言边界统一经 `utiny.abi.v1` 签名/符号/可见性校验 + `utiny_abi.h` + `rustc` 级结构化诊断映射，经 `utiny-bridge-{rust,python,cpp,go}`（`CompilationMode::NativeBridge` + `UpstreamBridge`）接入。
- **里程碑与退役顺序（退役全部 66 个旧 IR v2 前端文件 / ~128K LOC）**：
  - **3B.0（当前）**：桥接 SPI（`CompilationMode::NativeBridge` / `UpstreamBridge`）、跨语言 `--lto`、对象/静态库狭腰链接（`LinkInput`）、跨边界 ABI 契约校验。
  - **3B.1（Rust）**：`utiny-bridge-rust`（stable `rustc`）+ `plugins/rustc_codegen_utiny`（nightly MIR → SSA v3 双轨）。
  - **3B.4（Python）**：`utiny-bridge-python`（强类型热路径 AOT + CPython C-API `.so` + 真实 `FastAPI`/`Starlette`/`Pydantic v2`/`Uvicorn`）。
  - **3B.3（C++）**：`utiny-bridge-cpp`（`clang++ 18.1.3` LLVM-18 IR 桥接 + LTO，验收 `libstdc++`/`nlohmann/json`/`fmt`）。
  - **3B.2（Go）**：`utiny-bridge-go`（官方 `go` 工具链 / `go/types` + cgo 归档桥接，对接真实 Go runtime）。
  - **3B.5（退役收尾）**：按 C11 集中退役旧残缺 IR v2 前端、虚假 stdlib 与 `utiny-backend` 遗留路径。

---

## Self-Review Checklist（`writing-plans` 5 点自查）

1. **Spec coverage（规格覆盖）**：宪法 v2.0 全部条文 `C1–C11` 与用户裁决 `A1–A5` 均已逐条映射至具体 Task（C3 零 VM/MCP/假 stdlib → 0.3/1.1–1.4/2.3；C4 双模式/零宿主泄漏 → 1.4/2.3；C5 Typestate/真红绿/警告保留 → 2.1/2.2；C6/R5 → 预审卡；C7 废 300 行/禁入库第三方 → 0.2/0.3；C10 五道门 → 1.5/2.1/3A/3B；C11 减半 → 2.4/2.5/3B 退役）。无遗漏。
2. **Step scan（步骤可验证性）**：Wave 0–2 的每个 Task 均含精确文件范围、公共接口签名/类型、失败先行测试 ID 与可执行验证命令；Wave 3 按里程碑给出明确交付特性与仓外真实语料出口门。无 "TBD" 或空泛措辞。
3. **Type consistency（类型一致）**：`utiny-base`、`utiny-abi`、`utiny-db`、`SsaModule<Unverified>` / `SsaModule<Verified>`、`NativeEmitter`、`ToolchainPort`、`utiny-frontend-kit`、`utiny-backend-llvm` 名称在架构、接口与各 Task 之间完全一致。
4. **Review Focus coverage（高危故障面覆盖）**：5 类最易致命故障（头文件闭包与丢警告、交叉编译宿主泄漏、SysV/AAPCS64 ABI、跨 TU `static`/`inline`、畸形 SSA IR）均已在 `Review Focus` 登记并锚定到对应 Task 的 `TEST-V2-*` 测试 ID。
5. **Proportion（篇幅克制）**：未将代码实现正文粘贴进计划，聚焦文件边界、契约签名、关键不变量、红绿断言与出口验证命令，适合直接派发执行。

---

## Execution Handoff

本规格书与 [宪法 v2.0 草案](./constitution.md) 已编写完成。**请审阅确认以下三项后即可动工：**

1. **是否签核宪法 v2.0 草案与本实施规格书？**
2. **R5 候选依赖评审卡**：请对 `clap`、`blake3`、`salsa`、`object`、`cranelift-object` 逐项勾选批准（默认建议：批准前 4 项，`cranelift-object` 暂缓至 Wave 3）。
3. **执行模式选择**：
   - **Subagent-driven（推荐）**：每完成一个 Task 派发独立 subagent 实施并由独立 Reviewer 审查过门，最后做全分支复审；因为 Wave 0–3 横跨 15+ 个高风险破坏性多 crate 重构任务，跨 Task 接口契约严格，逐步独立审查可最大程度防止语义漂移与死代码回流。
   - **Native**：在当前主会话串行完成全部 Task，收尾由 1 名独立 Reviewer 整分支复审（上下文最省、速度最快）。
