# ADR-018 合规审查（2026-12-06）

## 审查基线

- 仓库：`/Users/rs/Desktop/project/UTinyCompiler`
- 分支：`refactor/split-utiny-frontends`
- HEAD：`95dcd7c`（在 `45ae4db` 之上只有 3 个 splitter 提交 `239f1db`、`951bdb5`、`95dcd7c`，编译器代码与 `45ae4db` 相同）
- 工具链：`rustc 1.99.1`、`cargo 1.99.1`、`Apple clang 21.0.0`；工作区 `rust-version = 1.85`、edition 2024
- 被审文档：[ADR-018 原生编译器基础设施与六大支柱](../design/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)
- 范围：原生编译路径与 ADR-018 的分阶段验收。按本轮指示，VM 不展开审查；VM 只作为差分 oracle 和离线执行基线出现在证据里。
- 方法：读 ADR、路线图、INSTANCE 门记录、相关 crate 与测试；在本机重跑 110 个相关测试。没有修改任何编译器源码。

## 结论

**当前项目不能宣称“已完整满足 ADR-018”，但架构方向是合规的，Phase 1 是真实落地的。**

ADR-018 不是单版本功能清单，而是 0.8–1.0 的五阶段蓝图。按阶段判定：

| 阶段 | 状态 | 判定依据 |
| --- | --- | --- |
| Phase 1 · 原生后端基础设施 | ✅ 达成（1 项证据以 DWARF 断言替代） | CodegenBackend / ToolchainDriver / llvm-ir / DWARF / runtime 均在；`native_m4_cli_target` 12/12 重跑通过；INSTANCE 第 33 节记录 6 个锁定 SHA 仓库 tri-diff PASS |
| Phase 2 · HIR→LIR 与 SSA 中端 | ⚠️ 部分达成，**未过门** | `utiny-lir`、`verify_lir_ssa`、8 pass、c11-emit、backend SPI、24 程序差分都在；但 lowering 只覆盖 C-family 核心标量，12 个 profile 未统一到 HIR→LIR |
| Phase 3 · `utiny.abi.v1` 与混编 | ❌ 未开始 | 无 ABI 规范、无布局校验、无混编验收；只有 `-L/-l` 与 extern 调用 |
| Phase 4 · `utiny-query` 与 frontends/common | ❌ 未开始 | 无 `utiny-query` crate、无 `common` 层；现有增量引擎是模块级缓存，不是红绿查询引擎 |
| Phase 5 · 过程间分析 / Miri / Loom / wasm32 | ❌ 未开始 | 无 `--miri`、无 `--explore-concurrency`、无 wasm32/wasm-ld、无直接 `.o` 输入、无过程间分析 |

六大支柱对应关系：

| # | 支柱 | 状态 | 说明 |
| --- | --- | --- | --- |
| 1 | HIR/LIR 分离与 SSA verify | ⚠️ 部分 | `verify_lir_ssa` 存在；LIR 类型只覆盖标量，聚合/字符串/Go 类型仍在 IR v2 |
| 2 | 8 pass 优化与三方差分 | ⚠️ 部分 | 8 个 pass + 每 pass 前后 verify 存在；差分语料只有 24 个 C-core 程序 |
| 3 | CodegenBackend SPI / llvm-ir / c11-emit / runtime / DWARF | ✅ 范围内的实现均已存在 | 两个后端、ToolchainDriver、modular runtime、DWARF、纯 C11 零运行时均有；有已登记边界 |
| 4 | `utiny.abi.v1` 跨语言 ABI | ❌ 缺失 | 无规范、无布局校验、无真实混编工程验收 |
| 5 | 过程间分析与 `--miri`/`--explore-concurrency` | ❌ 缺失 | 无相应 CLI、无分析框架、无 DPOR |
| 6 | `utiny-query` 与 frontends/common | ❌ 缺失 | ADR-019 的前端拆分不等于 Phase 4 的公共层重构 |

**最高优先级阻塞项只有一个：Phase 2 出口条件未达成。** 在 12 个 profile 统一进入 HIR→LIR 之前，Phase 3 的 ABI 布局校验没有可依赖的类型载体，Phase 5 的 UB 检测也无法覆盖聚合值。

## 逐阶段证据

### Phase 1：达成

- 原生构建入口：`utiny build --target native` 已在 `crates/utiny-cli/src/main.rs:442-455` 组装 `NativeBuildRequest`，`split_native_flags` 在 `main.rs:459-550` 解析 backend/emit/opt-level/cc/linker/-L/-l。
- 后端 SPI：`crates/utiny-backend/src/spi.rs` 与 `tests/backend_spi_contract.rs` 9/9 通过。
- llvm-ir 与 DWARF：`tests/native_m4_cli_target.rs` 12/12 重跑通过，覆盖 `!llvm.dbg.cu`、`DICompileUnit`、`DISubprogram`、`DILocation`、`--safety-checks off` 与 `--emit llvm-ir|obj|staticlib|cdylib`。
- 运行时：`crates/utiny-backend/src/runtime.rs:16` `RuntimeComponent`、`:28` `archive_name`、`:40` `RT_CORE_C_SOURCE`，模块化 `libutiny_rt_{core,go,poly}.a` 已存在。
- 确定性：`crates/utiny-backend/src/driver.rs:127-129、231-233、341-343、438-440、633-635、697-699` 注入 `LC_ALL=C`、`TZ=UTC`、`SOURCE_DATE_EPOCH=0`；`tests/native_m3e_modular_obj_cache.rs:8` 断言 `--jobs 1` 与 `--jobs 4` 产物字节一致。
- 真实仓库验收：INSTANCE 第 33 节记录 6 个锁定 SHA 的 GitHub C11/Go 仓库 `pass=6 fail=0 gap=1`；唯一 gap 是交互式 lldb 会话，已用 DWARF IR 断言覆盖。本次审查**未重新联网跑这 6 个仓库**，只复用了记录。

### Phase 2：机制基本齐备，出口未过

已具备：

- 12 个 profile 均已注册：`crates/utiny-frontends/src/registry.rs:93-117` 的 `FrontendRegistry::builtin()` 注册 C0/Go0/C11-v2/Go1-v2/C11-v3/Go1-v3/C23-v4/Go1.27-v4/MiniLang/Py3/C++20/Rust2024；这不是注册缺口，缺口在 lowering。
- `utiny-lir` 与 `verify_lir_ssa`：`lir_p2_1_ssa_verify` 6/6、`lir_p2_2_hir_lower` 3/3。
- C-family 核心 lowering：`lir_p2_2b_c_core` 12/12。
- PassManager 与 8 个 pass：`crates/utiny-lir/src/passes/mod.rs:38` `STANDARD_PASSES: [&str; 9]`（8 个不同 pass，DCE 出现两次）；`lir_p2_3_pass_manager` 9/9、`lir_p2_3_passes_c_core` 9/9。
- c11-emit 第二后端：`backend_c11_emit` 2/2、`backend_p2_4_c11_differential` 4/4。
- 三方差分：24 个 C-core 程序（17 个返回值用例 + 7 个 trap 用例），`-O0`/`-O2` 对比。
- backend SPI 契约：9/9。

未具备（关键）：

- `crates/utiny-lir/src/lower.rs:1-15` 自述 `Model (P2-2b, C-family core)`。
- `lower.rs:1301-1307` 的 `unsupported_type` 明确拒绝 string、slice、map、interface、channel、closure、dynamic、Rc/RefCell、tagged-enum、complex 等类型；`lower.rs:1309-1314` 的 `unsupported_inst` 拒绝 slice/string/map/closure/interface/channel/goroutine/defer/panic/exception/dynamic 指令。
- `crates/utiny-lir/src/lib.rs:26` 的 `LirType` 是标量子集。
- 因此 12 个 profile 没有统一到 HIR→LIR；INSTANCE 第 36 节（`docs/INSTANCE.md:773`）也明确记录 Phase 2 整体未完成。
- c11-emit 只覆盖 C-core lowering 子集，且输出自包含 C、不链接 `libutiny_rt` 归档；`--debug` 只传 `-g`，没有 `#line`，调试信息指向生成的 C 而非用户源码。

### Phase 3–5：未开始

- Phase 3：`utiny.abi.v1` 规范、ABI 布局校验、C+Go / Rust+C / C+++C 三个真实混编工程验收均不存在；当前只有 `-L/-l` 与 extern 调用，属于 Phase 1 的工具链透传。
- Phase 4：`utiny-query` crate 不存在；`utiny-frontends` 只有 `lib.rs`、`registry.rs`、`stdlib.rs`，没有 `common` 模块。ADR-019 的九 crate 前端拆分是依赖边界整理，不能替代红绿查询引擎。
- Phase 5：`--miri`、`--explore-concurrency` 未实现（CLI 落到 usage）；无 wasm32/wasm-ld、无直接 `.o` 输入、无过程间/调用图/指向分析。

## 非功能性观察

1. **CLI 可发现性落后于实现。** `crates/utiny-cli/src/main.rs:15-27` 的 `USAGE` 仍只列 `check/build/run/graph/--explain`，原生参数一个都没有；但解析器已经全部支持。用户从 `--help` 看不到 Phase 1 能力，文档验收时容易误判“未实现”。建议把 native 参数补进 USAGE，并在 `docs/tasks.md` 登记 Phase 2 出口条件。
2. **官方覆盖率命令不可用。** 当前环境没有 `cargo llvm-cov`，INSTANCE 用的是等价插桩流程（Phase 2 80.58%，前端拆分后 80.52%）。这满足团队记录，但不满足 AGENTS.md 里写死的官方命令；属于工具链环境差异，不是代码失败。
3. **平台与旧工具链仍是 UNKNOWN。** Linux x86_64/aarch64（U19）与 Rust 1.85 构建（U24）没有实测；当前所有原生证据来自 macOS arm64 + rustc 1.99.1。ADR 的跨平台承诺不能据此判定。
4. **c11-emit 的调试与运行时边界要显式标注。** 它适合零运行时、纯 C11、可复现产物；不适合把 DWARF 源级调试或 runtime 归档能力直接归到它名下。ADR 的 DWARF 能力目前由 llvm-ir 后端承担。
5. **`docs/INSTANCE.md` 的 R3/R8 目标名曾引起误判。** `compiler_oracle`、`compiler_cli`、`pure_compiler_cli_contract` 实际都在 `crates/utiny-cli/tests/`，本次分别重跑 33/33、2/2、2/2 通过。不是缺失目标。
6. **默认离线模式仍然保留 VM。** `utiny build` 默认产出 `.utir`、`utiny run` 走 VM，原生构建需显式 `--target native`。这与 ADR 第 3 节的双模式设计一致（离线模式无外部进程；原生模式显式 opt-in），不算违规；但“VM 仅作为按需验证引擎”的叙事要等 Phase 5 的 `--miri`/`--explore-concurrency` 落地后才完整。

## 建议顺序

1. **先补 Phase 2 出口测试**：每个 profile 至少一个代表性程序，走 `lower → verify_lir_ssa → c11-emit → native`，并与 VM oracle 差分；先让 12 个 profile 的缺口变成失败测试，再扩 LIR 类型。
2. **扩 LIR 类型系统**：聚合、字符串、slice、map、interface、闭包、goroutine/defer 的 lowering 与布局；这是 Phase 2 和 Phase 3 的共同前置。
3. **再写 `utiny.abi.v1`**：类型布局、调用约定、符号修饰、跨语言边界检查；没有 LIR 聚合类型就不可能有可信的 ABI 校验。
4. **Phase 4/5 按 ADR 顺序推进**：先 `utiny-query`/common，再 `--miri`/DPOR/wasm32；不要在 LIR 尚未覆盖聚合值时提前做 UB 检测，否则只能检测标量越界。
5. **平台矩阵补齐**：Linux 与 Rust 1.85 至少各跑一次 Phase 1/2 门禁，把 U19/U24 从 UNKNOWN 变成有证据的结论。

## 本次重跑证据（2026-12-06）

全部 exit 0：

| 测试目标 | 结果 |
| --- | --- |
| `native_m4_cli_target` | 12 passed |
| `compiler_cli` | 2 passed |
| `compiler_oracle` | 33 passed |
| `pure_compiler_cli_contract` | 2 passed |
| `rustc_diagnostics_parity` | 7 passed |
| `backend_spi_contract` | 9 passed |
| `backend_p2_4_c11_differential` | 4 passed |
| `backend_c11_emit` | 2 passed |
| `lir_p2_1_ssa_verify` | 6 passed |
| `lir_p2_2_hir_lower` | 3 passed |
| `lir_p2_2b_c_core` | 12 passed |
| `lir_p2_3_pass_manager` | 9 passed |
| `lir_p2_3_passes_c_core` | 9 passed |

合计 110 个测试通过。本次**没有**重跑全工作区 563 项测试；最近一次全量记录是 `45ae4db` 的 563 passed / 0 failed。也没有重新执行 6 个 GitHub 仓库的联网 tri-diff，Phase 1 的真实仓库结论引用 INSTANCE 第 33 节的记录。

## 判定

- **方向合规**：上游 frontend SPI、分层 HIR/LIR、中端 SSA pass、下游 CodegenBackend + 本机 clang/cc/ld、VM 退为 oracle，这些结构性选择与 ADR-018 一致。
- **Phase 1 合规**：可构建、可差分、可复现、有 DWARF 与模块化 runtime 的证据。
- **Phase 2 未过门**：不是“缺少骨架”，而是“骨架只覆盖 C-core 标量”；12 profile 统一是硬出口条件。
- **Phase 3–5 未开始**：不能把 ADR 的未来阶段当成现状，也不应据此宣称完整合规。
- 因此，面向 0.8 的 Phase 1 目标可以视为达成；面向 ADR-018 全量承诺，当前结论是 **部分满足，Phase 2 是下一道必须过的门**。
