# SPEC-V2-WAVE4 · UTinyCompiler Wave 4 主计划规格（`4A → 4D → 4B → 4C`）

- **状态**：已批准（2026-12-28，用户签核 Wave 4 顺序与 R5 授权）
- **基线提交**：`main` @ `d2b72f13cffb3627943a8af46472b8f9d0674de2`（工作分支：`feat/v2-wave4`）
- **上游规格**：[SPEC-V2-REBUILD](./SPEC-V2-REBUILD.md)、[SPEC-ABI-001](./SPEC-ABI-001-utiny-abi-v1.md)、[constitution.md](./constitution.md)
- **执行原则**：宪法 **C11「每一行代码都是负担」**（subtraction-first）、严格 TDD（R2，红态先于实现）、零虚假标准库/零入库第三方源码、零未经批准的第三方依赖变更（R5）。

## 1. 背景与实测基线（2026-12-28）

Wave 0–3（Track 3A C 语料 + Track 3B 方案 Alpha 四语言薄桥接 + `plugins/rustc_codegen_utiny`）已合入 `main`：

- `crates/*/src/*.rs`：`94` 个文件（棘轮上限 `≤ 150`），`84,805` LOC，`0` 个源文件含 `use super::*;`。
- 巨型热点文件（`wc -l`，2026-12-28 实测）：
  - `crates/utiny-frontend-c/src/c_v2/lower.rs`：`13,118` 行
  - `crates/utiny-frontend-c/src/c_v2/sema.rs`：`8,968` 行
  - `crates/utiny-bridge-python/src/ssa_lower.rs`：`4,560` 行
  - `crates/utiny-driver/src/workspace.rs`：`3,191` 行
- 待清债项：
  - 本机 `cargo-llvm-cov` 尚未实测（CI 受账户账单锁定阻塞，详见 `docs/project/INSTANCE.md:76`）。
  - `crates/utiny-driver/src/diagnostics/catalog.rs:150`：`E-ABI-UNWIND-UNSUPPORTED` 提示保留 `unmatched catch rethrows stay on the runtime-guard TODO`。
  - `scripts/acceptance/` 仍留存 4 个 v0.x VM 时代验收脚本（`github-real-projects.sh`、`native-real-projects.sh`、`polyglot-real-projects.sh`、`real-language-binaries.sh`）。
  - `scripts/corpus/fetch-corpus.sh` 中 `libuv`/`musl`/`busybox` 未锁定 SHA，`xxhash`/`lz4`/`expat` 仅为 tag，且未包含 `linux`。
  - `crates/utiny-db/src/inputs.rs:39` 与 `crates/utiny-db/src/queries.rs:142` 中的 `safety_checks` 缓存键需与实际编译路径核对并清理无效键。

## 2. R5 依赖与工具授权记录（2026-12-28）

| 授权项 | 范围 | 第三方 `Cargo.lock` 影响 | 状态 |
|---|---|---|---|
| `crates/utiny-bridge-kit` | Track 4D 纯内部工作区 crate，收敛 4 座薄桥接共性 | `0` 新增第三方依赖 | **已批准** |
| `llvm-tools-preview` + pinned `cargo-llvm-cov v0.9.2` | Track 4A 本机覆盖率工具链（GitHub Release API `digest=sha256:8d863ab2df1fb53d4f41052b3fa4627ac003d00c46a6388ce037d17472c504ef`；注：`.github/workflows/ci.yml:93` 现存旧值 `31e815bd1a08a4b9fcd1e8fa58a9439db9953fb2e40e50ec5d4d5c147f2026ae` 与上游不符，待 Track 4A 修正） | `0`（仅本机开发工具，不改 `Cargo.toml`/`Cargo.lock`） | **已批准** |
| `cranelift-codegen` / `cranelift-object` | Track 4B `-O0` 决策测速后再评估 | 当前 `0` | **暂缓（待测速报告）** |
| 远端 `origin` 分支保护 | 既有远端分支保持原状，不强推、不删历史分支 | N/A | **硬约束** |

工具链锁定：保持 `rustup default` 为 `stable 1.100.0`（`rustc 1.100.0 (0ef1bc386 2026-11-09)`）。严禁在 git 仓库内遗留 `lcov.info` 或 `.profraw`。

## 3. 波次路线图与任务分解（`4A → 4D → 4B → 4C`）

### Track 4A：质量闭环、覆盖率真值与红绿增量统一

- **覆盖率基线与达标**：安装本机 `llvm-tools-preview` 与 pinned `cargo-llvm-cov v0.9.2`，以 `--output-path /tmp/utiny-w4a-baseline-lcov.info` 实测工作区行覆盖率并按短板补测至 `>= 80%`（最终以 `cargo llvm-cov --fail-under-lines 80` 验证）。
- **桥接增量统一**：`NativeBridge` 全面接入 `utiny-db` 跨进程红绿增量与警告重放，保证 `--jobs N` / 增量与 `--full --jobs 1` 产物和诊断严格等价（R4）。
- **无效缓存键清理**：审计并清理 `utiny-db` 中未真正影响语义/产物的无效 `safety_checks` 缓存键（或将未接线语义收口，确保缓存键与产物字节 1:1 对应）。
- **产物写盘与 Sanitizer 回归**：补齐 `E-NATIVE-WRITE` 失败路径回归与 ASan/UBSan 自动化回归测试。
- **验收脚本与语料清单重置**：清理 `scripts/acceptance/` 下 4 个过时 v0.x VM 验收脚本，新增 `scripts/acceptance/v2-native-corpus.sh`；更新 `scripts/corpus/fetch-corpus.sh` 锁定 7 个已验证 SHA（`libuv`、`musl`、`busybox`、`cjson`、`xxhash`、`lz4`、`expat`）并新增 `linux`。

### Track 4D：C11 极致减法与模块化精雕

- **新建内部共性 crate `crates/utiny-bridge-kit`**：零第三方 `Cargo.lock` 新增，同步更新 `tests/crate_file_layout.rs` 依赖白名单；抽离 4 座桥接（`utiny-bridge-{rust,python,cpp,go}`）的共性组件：
  - `TempDirGuard`（RAII 临时目录清理）
  - 净化环境变量的子进程执行器（sanitized process runner）
  - Span 映射辅助
  - 诊断结构转换辅助
  - `utiny.abi.v1` 清单/签名辅助
- **巨型热点按领域边界治理**：拆分/精简下列热点，禁止 `*_fn.rs` / `*_2.rs` 机械拆文件，禁止 `use super::*;`：
  - `crates/utiny-frontend-c/src/c_v2/lower.rs`（`13,118` 行）
  - `crates/utiny-frontend-c/src/c_v2/sema.rs`（`8,968` 行）
  - `crates/utiny-bridge-python/src/ssa_lower.rs`（`4,560` 行）
  - `crates/utiny-driver/src/workspace.rs`（`3,191` 行）
- **收敛目标**：保持 `SRC_FILES <= 150`，向 `~60K–65K` LOC 收敛（较 `84,805` 基线继续做实质性 C11 减法）。

### Track 4B：C 前端深水区与吞吐攻坚

- **复杂嵌套聚合体 ABI 展平**：解决 Track 3A.4 遗留 `P1 #5`（SysV AMD64 / AAPCS64 复杂嵌套聚合体分类与展平），与宿主 `clang` 保持字节级 ABI 一致。
- **2D+ 多维 VLA**：支持二维及以上变长数组，正确生成 `llvm.stacksave` / `llvm.stackrestore` 生命周期边界，防栈泄漏。
- **`AC-V2-10` 吞吐基准与 Cranelift 决策**：实测并记录 C 编译吞吐基准（目标 `>= 50 TU/s`）及 `-O0` 路径耗时分解，产出 Cranelift 决策测速报告；**完成实测前不引入 Cranelift 依赖**。
- **Linux 子系统与 `aarch64-unknown-linux-gnu`**：扩大 Linux 内核子系统覆盖面，并补齐 `aarch64-unknown-linux-gnu` 目标文件校验；若本机无 `qemu-aarch64`，运行期结果诚实标 `UNKNOWN`（R6）。

### Track 4C：多语言桥接与 `rustc_codegen_utiny` 进阶

- **`plugins/rustc_codegen_utiny` MIR 补缺与多 crate 构建**：补齐 `Reborrow`、`size_of_val` / `align_of_val`、关键 float/SIMD intrinsics，打通多 crate workspace 构建。
- **五语言混合工作区 Cross-LTO 基准**：构建 C / Rust / C++ / Go / Python 五语言混合工作区 Cross-LTO 集成基准并记录实测数据。
- **`utiny.abi.v1` `ABI-CC-10` 运行时防线**：实现跨边界异常 / unwind 运行时守卫（含 unmatched catch rethrow 拦截），清零 `crates/utiny-driver/src/diagnostics/catalog.rs:150` 的 TODO。
- **`utiny-bridge-python` 热路径 SSA 覆盖扩展**：扩大 Python 热路径向正交 SSA IR 的直接降级覆盖面。

## 4. EARS 验收准则（`AC-W4-01..12`）

| ID | 归属 | EARS 准则 | 对应测试 ID / 证据 |
|---|---|---|---|
| `AC-W4-01` | 4A | WHEN 运行 `CARGO_INCREMENTAL=0 cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w4a-lcov.info --fail-under-lines 80`, THEN 总行覆盖率 SHALL `>= 80%` 且仓库内零 `lcov.info`/`.profraw` 残留。 | 命令输出 + `git status --short` |
| `AC-W4-02` | 4A | WHEN 任意 `NativeBridge` 单元在 `utiny-db` 下执行冷编/增量/警告重放, THEN `--jobs N` 增量结果 SHALL 与 `--full --jobs 1` 在产物字节与全部警告/错误诊断上严格等价。 | `TEST-V2-W4-DB-BRIDGE-01`, `TEST-V2-W4-DB-BRIDGE-02` |
| `AC-W4-03` | 4A | WHEN 核对 `utiny-db` 输入键并执行原生写盘故障注入, THEN 无效 `safety_checks` 缓存键 SHALL 被清理且只读/不可写输出路径 SHALL 触发 `E-NATIVE-WRITE` 并阻断残缺产物发布。 | `TEST-V2-W4-READBACK-01` |
| `AC-W4-04` | 4A | WHEN 运行 Sanitizer 与原生语料验收脚本, THEN ASan/UBSan 回归 SHALL 零报错，4 个 v0.x VM 脚本 SHALL 退场，且 `scripts/acceptance/v2-native-corpus.sh` 与锁定 7+`linux` 的 `scripts/corpus/fetch-corpus.sh` SHALL 可复现执行。 | `TEST-V2-W4-SANITIZE-01`, `scripts/acceptance/v2-native-corpus.sh` |
| `AC-W4-05` | 4D | WHEN 引入 `crates/utiny-bridge-kit`, THEN `Cargo.lock` SHALL 零新增第三方依赖，`tests/crate_file_layout.rs` SHALL 放行且仅放行批准的内部依赖边，4 座桥接 SHALL 复用共性辅助。 | `cargo test --locked --workspace --test crate_file_layout` |
| `AC-W4-06` | 4D | WHEN 治理 `lower.rs`/`sema.rs`/`ssa_lower.rs`/`workspace.rs`, THEN `SRC_FILES` SHALL `<= 150`，零 `*_fn.rs`/`*_2.rs` 命名，零 `use super::*;`，且 `crates/*/src/` 总 LOC SHALL 朝 `~60K–65K` 收敛。 | `crate_file_layout` + `wc -l` 统计 |
| `AC-W4-07` | 4B | WHEN 编译含复杂嵌套聚合体参数与返回值的 C 函数并链接宿主 `clang` 调用方, THEN SysV AMD64 与 AAPCS64 布局及调用约定分类 SHALL 与 `clang` 字节级一致。 | `TEST-V2-W4-ABI-FLATTEN-01` |
| `AC-W4-08` | 4B | WHEN 编译并运行含 2D+ 多维 VLA 与循环作用域的 C 函数, THEN 生成的 LLVM IR SHALL 成对发出 `llvm.stacksave`/`llvm.stackrestore` 且 ASan/运行期无栈泄漏或越界。 | `TEST-V2-W4-VLA-2D-01` |
| `AC-W4-09` | 4B | WHEN 运行 `AC-V2-10` 吞吐基准与 `aarch64-unknown-linux-gnu` 目标校验, THEN SHALL 产出实测 TU/s（目标 `>= 50 TU/s`）与 Cranelift `-O0` 决策报告，并通过目标文件格式检查；无 `qemu-aarch64` 时运行期明确标 `UNKNOWN`。 | 基准报告 + `object`/readelf 校验日志 |
| `AC-W4-10` | 4C | WHEN 使用 `plugins/rustc_codegen_utiny` 编译含 `Reborrow`、`size_of_val`/`align_of_val` 与关键 float/SIMD intrinsics 的多 crate workspace, THEN 全部测试用例 SHALL 通过且产物可原生运行。 | 插件测试套日志 |
| `AC-W4-11` | 4C | WHEN 执行五语言混合工作区 Cross-LTO 集成基准, THEN C/Rust/C++/Go/Python 跨边界调用 SHALL 通过 `utiny.abi.v1` 校验并产出实测性能与体积记录。 | 混合工作区基准日志 |
| `AC-W4-12` | 4C | WHEN C++ `extern "C"` 导出发生 unmatched catch rethrow 等跨边界 unwind, THEN `ABI-CC-10` 运行时防线 SHALL 拦截并中止跨越 C ABI 边界，`catalog.rs:150` TODO SHALL 清零，且 `utiny-bridge-python` 热路径 SSA 覆盖率较基线可验证提升。 | `TEST-V2-W4-UNWIND-01`, `utiny-bridge-python` SSA 统计 |

## 5. 稳定测试 ID 登记（`TEST-V2-W4-*`）

- `TEST-V2-W4-DB-BRIDGE-01`：`NativeBridge` 接入 `utiny-db` 跨进程红绿增量冷编/命中/失效测试
- `TEST-V2-W4-DB-BRIDGE-02`：`NativeBridge` 增量命中下警告重放及 `--jobs N` vs `--full --jobs 1` 等价性测试
- `TEST-V2-W4-READBACK-01`：`E-NATIVE-WRITE` 不可写/回读失败阻断产物发布与缓存键一致性测试
- `TEST-V2-W4-SANITIZE-01`：ASan/UBSan 自动化回归测试
- `TEST-V2-W4-ABI-FLATTEN-01`：复杂嵌套聚合体 SysV/AAPCS64 ABI 展平与 `clang` 差分测试
- `TEST-V2-W4-VLA-2D-01`：2D+ 多维 VLA 与 `llvm.stacksave`/`llvm.stackrestore` 回归测试
- `TEST-V2-W4-UNWIND-01`：`ABI-CC-10` 跨边界异常/unmatched catch rethrow 运行时防线测试

## 6. 各 Track 出口门禁（Exit Gates）

每一 Track（4A / 4D / 4B / 4C）收口前均须逐项通过并留存真实命令输出：

1. **严格 TDD**：新增行为具备先红后绿的 `TEST-V2-W4-*` 记录。
2. **格式与 Lint**：`cargo fmt --all -- --check` 与 `cargo clippy --locked --workspace --all-targets -- -D warnings`。
3. **全量测试**：`cargo test --locked --workspace --all-targets`。
4. **覆盖率**：`CARGO_INCREMENTAL=0 cargo llvm-cov --locked --all-features --workspace --lcov --output-path /tmp/utiny-w4-lcov.info --fail-under-lines 80`（产物写 `/tmp`，仓内零残留）。
5. **自检**：`bash scripts/self-check.sh`。
6. **独立只读终审**：达成 `0 P0 / 0 P1` 后方可进入下一 Track 或合入 `main`。
