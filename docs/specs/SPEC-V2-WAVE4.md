# SPEC-V2-WAVE4 · UTinyCompiler Wave 4 主计划规格（`4A → 4D → 4B → 4C`）

- **状态**：已批准；Wave 4 四轨（`4A / 4D / 4B / 4C` + P2 收尾）均已完成（已 fast-forward 合入 `main` @ `01a9e35`），2026-12-29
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

## 7. Track 4B 实测吞吐与 Cranelift `-O0` 评估数据（2026-12-29）

- **测试环境**：`nproc=4`（`Intel(R) Xeon(R) CPU @ 2.30GHz`）、`rustc 1.100.0 (0ef1bc386 2026-11-09)`、`Ubuntu clang version 18.1.3 (1ubuntu1)`、`utiny` release（基线 `919436931038bf058cb98b806396dd3604b9589b`）、本机无 `qemu-aarch64`（`aarch64-unknown-linux-gnu` 运行期诚实标 `UNKNOWN`，ELF64 `.o` 与 AAPCS64 HFA 校验由 `test_v2_w4_aarch64_01_aapcs64_hfa_and_elf64_object` 覆盖）。原始日志：`/tmp/utiny-w4b2-bench.log`、`/tmp/utiny-w4b2-linux.log`、`/tmp/utiny-w4b2-corpus.log`。
- **本轮已落地热路径优化（零第三方依赖变更、零 `inst.rs` 变更、产物字节完全一致）**：
  1. `crates/utiny-driver/src/workspace/capture.rs` & `discovery.rs`：移除每次构建递归扫描整棵源码树的 `walk_headers_by_ext`（Linux `init/calibrate.c` 总 syscall `128,078 → 13,092`，`statx` `93,278 → 2,859`，`getdents64` `10,959 → 28`，内核 syscall 耗时 `2.967s → 0.279s`，无 strace 墙钟 `2.534s → 1.793s`）。
  2. `crates/utiny-frontend-c/src/adapters.rs`：为 `WorkspaceHeaderProvider` 接入共享 `memory_lexed_cache`，并修复 `opt_level > 0` 下 `inlined_cache`/`preproc_cache` 硬编码 `opt_level=0` 导致的 $O(N^2)$ 重复预处理（`musl_multi -O2` 从 `TIMEOUT >90s` 降至 `5.566s`）。
  3. `crates/utiny-ir/src/ssa/types.rs` & `crates/utiny-frontend-c/src/c_v2/lower/mod.rs`：新增单遍 $O(F)$ `SsaTypeTable::natural_struct_matches`，消除 `can_lower_natural_struct` 中整张 `type_cache.clone()` 与 $O(F^2)$ `field_offset` 循环。

### 7.1 `musl v1.2.5` 单 manifest 多 TU（`N=250` clean-merge `src/` TUs，共享头文件缓存、单次 `clang-18`）

| 配置 | 优化前墙钟 / TU/s | 优化后墙钟 / TU/s | 加速比 | 产物大小 |
|---|---:|---:|---:|---:|
| `llvm-ir -O0 --jobs 1` | `6.003s` / `41.65` | `4.488s` / `55.71` | `1.34x` | `2,313,630 B` |
| `llvm-ir -O0 --jobs 4` | `2.339s` / `106.88` | `1.680s` / `148.82` | `1.39x` | `2,313,630 B` |
| `obj -O0 --jobs 1` | `6.574s` / `38.03` | `4.910s` / `50.92` | `1.34x` | `477,776 B` |
| `obj -O0 --jobs 4` | `2.819s` / `88.68` | `1.996s` / `125.23` | `1.41x` | `477,776 B` |
| `obj -O2 --jobs 1` | `TIMEOUT >90.127s` | `8.104s` / `30.85` | `>11.1x` | `352,624 B` |
| `obj -O2 --jobs 4` | `TIMEOUT >90.170s` | `5.566s` / `44.91` | `>16.2x` | `352,624 B` |

直接 `clang-18 -x ir` 编译同一份 `2,313,630 B` 合并 `.ll`：`-O0` `0.481s → 0.475s`（占优化后 `obj -O0 j=1` 约 `9.7%`、`j=4` 约 `23.8%`），`-O2` `2.771s → 2.717s`。**单进程多 TU 模式下已达到 `AC-V2-10`（`>= 50 TU/s`）**：`obj -O0` `--jobs 1` 达 `50.92 TU/s`，`--jobs 4` 达 `125.23 TU/s`。

### 7.2 `musl v1.2.5` 逐 TU 独立进程（`N=250`，均匀抽样自 `1,315` `src/` TUs，全部 `250/250 PASS`）

| 配置 | 优化前墙钟 / TU/s | 优化后墙钟 / TU/s | 加速比 | 产物总字节 |
|---|---:|---:|---:|---:|
| `llvm-ir -O0 w=1` | `19.702s` / `12.69` | `11.157s` / `22.41` | `1.77x` | `2,795,379 B` |
| `llvm-ir -O0 w=4` | `6.417s` / `38.96` | `3.030s` / `82.50` | `2.12x` | `2,795,379 B` |
| `obj -O0 w=1` | `42.979s` / `5.82` | `35.783s` / `6.99` | `1.20x` | `483,752 B` |
| `obj -O0 w=4` | `14.121s` / `17.70` | `8.742s` / `28.60` | `1.62x` | `483,752 B` |
| `obj -O2 w=1` | `45.946s` / `5.44` | `39.208s` / `6.38` | `1.17x` | `375,752 B` |
| `obj -O2 w=4` | `15.377s` / `16.26` | `9.878s` / `25.31` | `1.56x` | `375,752 B` |

优化后 `-O0` 耗时拆解（直接 `clang-18 -x ir -O0`：`w=1` `14.620s` / `17.10 TU/s`，`w=4` `3.559s` / `70.25 TU/s`；`-O2`：`w=1` `17.024s`、`w=4` `4.331s`）：
- `w=1`：`emit_ll = 11.157s (31.2%)` | `clang_O0 = 14.620s (40.9%)` | `diff = +10.005s (28.0%)` | `obj_O0 = 35.783s`
- `w=4`：`emit_ll = 3.030s (34.7%)` | `clang_O0 = 3.559s (40.7%)` | `diff = +2.153s (24.6%)` | `obj_O0 = 8.742s`

（注：独立测得宿主 `clang --version` 平均 `45.6ms/次`，故冷进程逐 TU 模式下 `clang-18` 启动与版本探测合计占 `obj -O0` 总墙钟 `65.3%–68.8%`；前端本身在 `w=4` 下已达 `82.50 TU/s`。）

### 7.3 `Linux v6.6.70` `tinyconfig` 逐 TU（`N=24`，覆盖 `init/kernel/mm/lib/fs/arch/x86` 各 4 个 TU）

| 配置 | 优化前墙钟 / TU/s（通过） | 优化后墙钟 / TU/s（通过） | 加速比 |
|---|---:|---:|---:|
| `llvm-ir -O0 w=1` | `118.808s` / `0.18`（`21/24`） | `96.854s` / `0.22`（`21/24`） | `1.23x` |
| `llvm-ir -O0 w=4` | `31.397s` / `0.67`（`21/24`） | `27.523s` / `0.76`（`21/24`） | `1.14x` |
| `obj -O0 w=1` | `119.057s` / `0.16`（`19/24`） | `98.421s` / `0.19`（`19/24`） | `1.21x` |
| `obj -O0 w=4` | `33.741s` / `0.56`（`19/24`） | `27.293s` / `0.70`（`19/24`） | `1.24x` |
| `obj -O2 w=1` | `131.035s` / `0.18`（`24/24`） | `110.101s` / `0.22`（`24/24`） | `1.19x` |
| `obj -O2 w=4` | `35.338s` / `0.68`（`24/24`） | `31.701s` / `0.76`（`24/24`） | `1.12x` |

（`-O0` 下 `kernel/sysctl.c` 等 3 TU 因未定义 `__OPTIMIZE__` 在 `include/linux/hugetlb.h:331` 触发 `E-CHECK-MISSING-RETURN`，2 TU 在无 `-O2` 折叠时触发内联汇编宽操作数错误；`-O2` 下 **`24/24 PASS`**。）直接 `clang-18 -x ir -O0`（`N=21` 份 `.ll`）：`w=1` `1.700s`（占 `obj -O0` `1.7%`）、`w=4` `0.499s`（`1.8%`）；`-O2` `21/21`：`w=1` `2.466s`、`w=4` `0.710s`。
- **子系统 ELF64 校验与 Wave 3A 回归**：优化后 release `utiny --emit obj -O2` 复跑 `24/24`（`wall=33.26s`），`readelf -h` 全数确认 `ELF64 REL x86-64`、`llvm-nm` 符号正常；`bash scripts/acceptance/v2-native-corpus.sh cjson lz4 xxhash expat` **`4/4 PASS`**。

### 7.4 Cranelift `-O0` 决策结论（严格基于实测数据）

- **结论：暂不引入 `cranelift-codegen` / `cranelift-object`（维持 R5 默认暂缓）。**
- **依据**：
  1. 在单进程多 TU 模式下（`musl N=250`），`obj -O0` 已达 **`50.92 TU/s`（`j=1`）/ `125.23 TU/s`（`j=4`）**，`clang-18 -O0` 仅占 `9.7%–23.8%`（`0.475s`），未构成瓶颈。
  2. 在大型内核 TU 上（`Linux v6.6.70`），`clang-18 -O0` 仅占 `1.7%–1.8%`，`98%+` 耗时仍在前端解析/降级。
  3. 仅在冷启动逐 TU 独立进程 `musl` 构建下，`clang-18` 启动（`40.9%`）与 `HostToolchain::discover` 的 `clang --version` 探测（`28.0%`，`45.6ms/次`）占 `65.3%–68.8%`；对此优先应消除逐 TU 进程启动与重复版本探测（如批处理/常驻模式或工具链指纹缓存），再考虑引入 Cranelift 带来的编译体积、维护面（C11）及跨架构 ABI 对齐成本。

> 注（`P2-2` 口径澄清）：`AC-V2-10`（`>= 50 TU/s`）仅在 `musl v1.2.5` 单 manifest 多 TU `obj -O0` 下达成（`50.92 TU/s` `j=1`、`125.23 TU/s` `j=4`）；`Linux v6.6.70` `tinyconfig` 逐 TU 实测仍为 `0.19–0.76 TU/s`（`-O2` `24/24 PASS`）。

## 8. Track 4C 完成记录（2026-12-29，`feat/v2-wave4`，尚未合入 `main`）

- **4C.1（`2b6cc62` / `6259d8e`）**：`plugins/rustc_codegen_utiny` 补齐 `Reborrow`、DST ADT `size_of_val` / `align_of_val`、多 crate Cargo workspace 与 `min/max_number_nsz`（`llvm.minnum`/`maxnum` sNaN 对齐，固定 `nightly-2026-12-28`），插件端到端测试 `15/15 PASS`。
- **4C.2（`ABI-CC-10` 运行时防线 + Python SSA 扩展 + 五语言混编）**：
  - `ABI-CC-10`：`utiny-bridge-cpp/src/compiler.rs` 为非 `nounwind` 且非隐藏的公共 `extern "C"` 导出（含同 TU 别名与 `byval`/`sret`/`signext`/`zeroext`/`void` 签名转发）注入 Itanium ABI terminate guard（`invoke` + `landingpad` + `__cxa_begin_catch` + `_ZSt9terminatev`），并在 IR 与对象输出路径均生效；`utiny-bridge-rust/src/abi.rs` 拒绝 `extern "C-unwind"` / `extern "system-unwind"` 导出（`E-ABI-UNWIND-UNSUPPORTED`）；`crates/utiny-driver/src/diagnostics/catalog.rs:150` 已清零 TODO；`parallel.rs` 桥接缓存键域名升至 `utiny.bridge.v2`。验证：`test_v2_w4_unwind_01`（含外层 C++ `try/catch(...)` 拦截测试与 `test_abi_cc10_01..04` `5/5 PASS`）。
  - `utiny-bridge-python`：支持未遮蔽的 `math.{sqrt,floor,ceil,fabs,sin,cos}`（`sqrt(x < 0)` 抛 `ValueError`，`floor`/`ceil` 返回 `int`）与 2 参数内置 `pow(x, y)` 直降 Tier-1 SSA IR v3 与 libm；参数/局部/顶层遮蔽及缺失 `import math` 均 fail-closed。验证：`test_v2_w4_py_ssa_01`（`py3_frontend` `13/13 PASS`）。
  - 五语言统一工作区与 Tier-2 Cross-LTO（`tests/abi_mixed_polyglot_5lang.rs`）：单 `schema_version: 2` 工作区含 `c11/0.3`、`cpp20/0.1`、`rust2024/0.1`、`go1/0.3`、`py3/0.1` 通过非 LTO 链接运行、`abi dump`/`abi header` 确定性覆盖全部 5 模块、暖缓存命中 `hits >= 4 && misses == 0`；因宿主 `rustc 1.100.0` 内嵌 LLVM 23.1.5 且 Go 产 `c-archive`，5 语言整体 `--lto` 按 `E-NATIVE-TOOLCHAIN-FAILED` fail-closed，全 LLVM-18 路径（`c11/0.3` + `cpp20/0.1` + `py3/0.1`）实测 Cross-LTO 链接运行通过。
- **收口指标**：`SRC_FILES=111≤150`、`LOC=87,966`、`use super::*; = 0`、`*_fn.rs = 0`、`127` suites / `971` passed / `0` failed / `0` ignored、`cargo-llvm-cov 0.9.2` **83.02%**（LH/LF `53,539/64,493`，DA `83.55%` `53,100/63,553`，`/tmp/utiny-w4c2-lcov.info`）。
