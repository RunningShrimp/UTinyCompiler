<!-- SuperProject template v0.1.0 -->
# SPEC-NATIVE-001：Phase 1 原生代码生成基础设施（`CodegenBackend` SPI、`ToolchainDriver` 与 `llvm-ir` 后端）规格

| 字段 | 值 |
|---|---|
| 需求 ID | P8-NATIVE-P1（0.8 Phase 1，M0–M4） |
| 状态 | **M0 已批准（2026-12-03，待 0.7 合流后启动 M1 编码）** |
| 验收人 | 用户与首席编译器架构师 |
| 来源 | 0.8+ 原生编译器基础设施六支柱蓝图（2026-12-03）、[ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)、[ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md)、[SPEC-SPI-001](./SPEC-SPI-001.md) |
| 发布门 | Compiler Oracle + Diagnostics Quality Oracle + Incremental/Parallel Parity + Frontend SPI Contract + **Native Backend Oracle** |
| 技术约束 | Rust 2024（≥ 1.85）、纯编译器边界（零 Harness/Loop/Agent 控制信封）、零新增第三方 Rust crate（R5）、不破坏 0.1–0.6 既有测试与开发中 0.7 基线、独立新 crate `crates/utiny-backend` 隔离演进 |

---

## 1. 目标与边界绑定

- **新增工作区 Crate**：`crates/utiny-backend`（依赖 `utiny-core`、`utiny-ir`；被 `utiny-driver` 消费；**不依赖** `utiny-frontends`，保证上游前端与下游后端严格解耦）。
- **新增目标与后端标识**：
  - 构建目标：`--target utiny-vm64-v2`（既有默认，100% 向后兼容）与 `--target native`（宿主原生目标，可配合 `--target-triple TRIPLE`）；
  - 下游后端注册 ID：`llvm-ir`（Phase 1 主力后端，发射现代不透明指针 `ptr` LLVM IR `.ll` 并经 `ToolchainDriver` 调用本机 `clang`/`ld`/`ar`）；预留 `c11-emit`（Phase 2）、`wasm32`（Phase 5）经同一 `CodegenBackend` SPI 零侵入注册。
- **支持产出物形态（`--emit`）**：
  - `utir`（默认当 `--target` 为 VM 目标时，保持 100% 旧行为零回归）；
  - `exe`（默认当 `--target native` 时：独立原生可执行文件）；
  - `obj`（单个或每模块原生目标文件 `.o`）：程序存在入口符号（任一模块导出 `main`）时为整程序单个 `.o`（既有行为逐字节不变）；无入口符号时跳过 IR 链接，对单个经校验模块直接发射 `.o`，多模块无入口项目报确定性 usage 错（`E-NATIVE-OBJ-MULTI-MODULE`，exit 2）（N-01，2026-12-18）；
  - `staticlib`（静态库归档 `.a`）；
  - `cdylib`（动态共享库 `.dylib` / `.so`）；
  - `llvm-ir`（可读、经校验、确定性排序的文本 `.ll` 模块文件，便于离线检查与审计）：无入口符号时按模块发射经 `verify_module_ir_v2` 校验的 `.ll`（N-01，2026-12-18）。
- **兼容的前端输入**：消费任意经 `verify_ir_v2` / `verify_module_ir_v2` 校验的 `VerifiedIrV2` / `VerifiedModuleIrV2`，天然覆盖既有 `c11/0.2`、`go1/0.2`、`c11/0.3`、`go1/0.3`、`c23/0.4`、`go1.27/0.4`、`minilang/0.1`，并对开发中 `0.7`（`ADR-017` 的 `py3/0.1`、`cpp20/0.1`、`rust2024/0.1`）预留原语降级钩子与静态运行时分档。

---

## 2. EARS 验收需求

- **AC-NATIVE-01（对称下游 `CodegenBackend` SPI 与 `BackendRegistry`）**：WHEN 任意原生或中间代码生成后端接入 `UTinyCompiler`，THEN 该后端只需实现 `utiny_backend::spi::CodegenBackend` Trait（`descriptor()`、`supported_emits()`、`compile_module_ir()`、`compile_program_ir()`、`required_runtime_components()`、`explain_rules()`）并注册至 `BackendRegistry`，`utiny-driver` 与 `utiny-cli` SHALL 仅通过 SPI 与 `ToolchainDriver` 调度，严禁向 `utiny-driver`/`utiny-cli` 写入特定后端的指令降级逻辑；重复注册同一 `backend_id` 返回确定性错误 `E-NATIVE-DUPLICATE-BACKEND`，未知后端返回 `E-NATIVE-BACKEND-UNKNOWN`。
- **AC-NATIVE-02（可审计的 `ToolchainDriver` 原生工具链探测与调用）**：WHEN 执行 `--target native` 且未显式指定 `--emit llvm-ir`，THEN `ToolchainDriver` SHALL 按优先级（CLI `--cc`/`--linker` 参数 → 环境变量 `UTINY_CC`/`CC` → 系统 `PATH` 中的 `clang`）探测本机原生编译器与归档/链接工具，采集工具绝对路径、版本签名、宿主目标三元组（`clang -dumpmachine`）与标准数据布局，计算稳定 `toolchain_fingerprint`（自 FEAT-F-02（2026-12-16）起，该指纹还覆盖 `--cc-arg` 参数集合摘要，逐条且顺序敏感；未传 `--cc-arg` 时指纹材料与既有算法逐字节一致）；所有外部进程调用 SHALL 在净化的确定性环境（`LC_ALL=C`、`TZ=UTC`、`SOURCE_DATE_EPOCH=0`）中执行，绝不依赖 `opt`/`llc`/`lld`；缺失可用工具时确定性返回 `E-NATIVE-TOOLCHAIN-NOT-FOUND`，工具调用非零退出时捕获 stderr 并返回结构化 `E-NATIVE-TOOLCHAIN-FAILED` / `E-NATIVE-LINKER-FAILED`（零 panic，且绝不发布残缺产物）。
- **AC-NATIVE-03（仅编译经校验 IR 与拒绝发布错误产物）**：WHEN 源码存在任意静态 `error`（或 `--deny-warnings` 下存在 `warning`）或 IR 校验失败，THEN 系统 SHALL 在进入 `CodegenBackend` 与 `ToolchainDriver` 前立即阻断，绝不启动外部 `clang`/`cc`/`ld` 进程，且绝不在 `--out PATH` 创建或覆盖任何产物文件。
- **AC-NATIVE-04（现代不透明指针 LLVM IR `.ll` 发射与完整 `utiny.ir.v2` 覆盖）**：WHEN `llvm-ir` 后端接收经校验的 `VerifiedIrV2`（涵盖 `c11/0.3`、`c23/0.4`、`go1/0.3`、`go1.27/0.4`、`minilang/0.1`），THEN 后端 SHALL 发射严格符合 LLVM 15+ 不透明指针（`ptr`）语法的规范 `.ll`：
  - 完整覆盖基础标量（`i8`/`i16`/`i32`/`i64`/`u*`/`f32`/`f64`/`complex64`/`complex128`/`bool`）、精确有符号/无符号溢出语义（C11 溢出陷阱 vs Go 补码回绕）、聚合类型（定长数组、结构体布局/对齐/位域/FAM、联合体、枚举）、指针算术、函数指针、闭包、切片、`string`、`map`、接口 `ITable` 动态派发、`chan`/`select`/协作式协程、`defer`/`panic`/`recover` 以及 `StdlibBuiltinOp`；
  - 对 `ADR-017`（0.7）扩展原语（`TaggedEnum`、`Rc`、`RefCell`、`CleanupPush`/`TryPush`/`ThrowAt`、`DynValue`/`DetBigInt`）在核心 IR 结构体就绪后提供对齐的 `.ll` 降级路径（未支持的边缘指令显式返回 `E-NATIVE-UNSUPPORTED-OP`，绝不静默生成损坏 IR）；
  - 对外符号与入口契约严格遵循目标平台 C ABI（`EntrySignaturePolicy::I32Return` 映射到标准 `i32 @main()`；`EntrySignaturePolicy::UnitReturn` 包装为执行 `utiny_user_main()` 后返回 `i32 0`）。
- **AC-NATIVE-05（按需模块化静态运行时与“纯 C 零运行时”承诺）**：WHEN `ToolchainDriver` 链接最终原生可执行文件，THEN 系统 SHALL 根据 IR 静态原语使用扫描结果按需链接最小静态归档集合：
  - 纯 C11/C23（或纯标量程序）且 `--safety-checks off` 时：**链接 0 个 `libutiny_rt_*.a` 归档**，直接链接系统 `libc`；
  - `--safety-checks on`（默认）或使用陷阱/基础内建时：仅按需编译并缓存链接 `libutiny_rt_core.a`；
  - 使用 Go 容器/接口/通道/协程/defer-panic 时：按需链接 `libutiny_rt_go.a`；
  - 使用 `ADR-017` 多语言扩展原语时：按需链接 `libutiny_rt_poly.a`；
  - 运行时归档按 `(runtime_src_digest, cc_fingerprint, target_triple, opt_level)` 缓存在 `<cache-dir>/v4/rt/`，跨进程复用且使用原子重命名写入防并发损坏。
- **AC-NATIVE-06（源码级 DWARF 调试映射）**：WHEN 用户传入 `--debug`（`-g`）执行 `utiny build --target native --debug`，THEN `llvm-ir` 后端 SHALL 为每个编译单元、函数及带 `SourceSpan` 的指令发射有效 DWARF 元数据（`!DICompileUnit`、`!DIFile`、`!DISubprogram`、`!DILocation` 与 `!llvm.dbg.cu`），确保生成的可执行文件可被本机 `lldb` 加载并按原始 C/Go 源码文件路径与行号命中真实断点。
- **AC-NATIVE-07（优化档位、安全开关与外部库透传）**：WHEN 用户传入 `--opt-level 0|1|2|3`、`--safety-checks on|off`、`-L DIR`、`-l LIB`，THEN `utiny build --target native` SHALL 正确传递优化级别与链接搜索路径/库名；当 `--safety-checks off` 时允许发射可抑制提示 `W-NATIVE-SAFETY-DISABLED`（仅当显式开启警告检查或按默认级别定义），且生成的原生产物在 `--opt-level 0` 与 `--opt-level 2` 下计算语义完全一致。WHEN 用户传入 `--cc-arg FLAG`（可重复，FEAT-F-02），THEN `utiny build --target native` SHALL 将每个 FLAG 按命令行顺序**原样**追加到每一次下游**编译**命令的末尾（固定参数与 `-target` 之后，含模块编译与按需运行时归档编译），SHALL NOT 将其传给任何链接命令；该旗标仅与编译型 emit（`exe|obj|staticlib|cdylib`）兼容，与 `--emit utir|llvm-ir|c11` 或无 `--target native` 同用报 Usage 错（exit 2）；构建结束的身份报告 SHALL 逐条回显实际下发的 `--cc-arg` 集合；下游因某参数失败时沿用既有 `E-NATIVE-TOOLCHAIN-FAILED`（stderr 片段含该参数），不新增诊断码。
- **AC-NATIVE-08（原生构建并行与跨进程增量等价）**：WHEN 多模块工程以 `--target native --jobs 1/2/4/8`、冷全量 `--full` 与跨进程暖缓存（`--cache-dir`）编译，THEN：
  - 各模块 `.ll` 内容与模块顺序在 `--jobs 1/2/4/8` 下**逐字节一致**；
  - Per-module `.o` 缓存于 `<cache-dir>/v4/obj/`，键绑定 `(module_ir_digest, backend_id, target_triple, opt_level, debug, safety_checks, toolchain_fingerprint)`（自 FEAT-F-02（2026-12-16）起该指纹含 `--cc-arg` 参数集合摘要，逐条、顺序敏感：不同集合或不同顺序互不复用产物，相同集合命中缓存），单模块私有改动触发 Early Cutoff 仅重编受影响 `.o` 并重新链接；
  - 生成的原生二进制在 `--jobs 1`、`--jobs 4`、`--full` 与暖增量下的运行 stdout/stderr 与退出码完全一致。
- **AC-NATIVE-09（6 个真实 GitHub 项目原生二进制三方差分验收）**：WHEN 独立验收脚本对既有 6 个锁定 SHA GitHub 真实项目（C11：`jibsen/tinf`、`kokke/tiny-AES-c`、`DaveGamble/cJSON`；Go：`TheAlgorithms/Go`、`tidwall/match`、`emirpasic/gods`）执行 `utiny build --target native --out <bin>` 并脱离 `utiny` 直接运行 `<bin>`，THEN 6/6 原生可执行文件的 stdout/stderr 与退出码 SHALL 同时与 `utiny-vm64-v2` 及上游原生编译器（`clang -std=c11` / `go build`）逐字节一致，且 `-O0` 与 `-O2` 一致。
- **AC-NATIVE-10（纯编译器 CLI/JSON 红线零破坏）**：WHEN 使用新增 `--target native` 相关参数执行 `utiny build` 或 `utiny --explain CODE`，THEN 所有错误/警告均严格遵守 `diagnostic-json.schema.json`（零 Agent/Harness 控制信封字段），所有 `E-NATIVE-*`/`W-NATIVE-*` 诊断码 100% 接入 `ExplainRegistry`（含正反例），且不传 `--target` 时既有全部测试套件（`compiler_cli`、`compiler_oracle`、`pure_compiler_cli_contract`、`rustc_diagnostics_parity`、`frontend_spi_contract`、`incremental_parity`、`v03_m1..m6`、`v06_*`、`strict_static_checks`）100% 零回归。
- **AC-NATIVE-11（`asm-emit` 下游汇编后端，FEAT-F-04，2026-12-16 用户裁决）**：WHEN `asm-cpp/0.1` 程序（仅含 `AsmUnitV2` 预处理汇编单元、零函数）经 `verify_ir_v2` 校验后交 `--backend asm-emit`，THEN 后端 SHALL 把单元文本按序拼接并在头部加两阶段审计注释（`/* utiny asm-cpp/0.1 stage-1 output: … */`，GNU as 注释、零汇编语义）作为 `--emit asm` 审计文本，或经 `ToolchainDriver` 以固定参数 `-target <triple> -x assembler -c -O<N> [-g] -o - -`（stdin 喂入文本）汇编为 `--emit obj` 的可链接 `.o`；`--cc-arg FLAG`（FEAT-F-02）SHALL 按命令行顺序追加到该汇编命令末尾（与其他编译命令一致）；后端 SHALL NOT 解析、降级或"解释"汇编文本，文本逐字节来自前端预处理输出（`text_digest` 校验绑定）；VM 执行类操作复用 `E-VM-ASM` 结构化拒绝，`llvm-ir`/`c11-emit` 遇 asm-cpp 程序报 `E-NATIVE-ASM-MODULE`，构建结束报告携带 `W-ASM-STAGES` 两阶段审计警告。
- **AC-NATIVE-12（无入口程序的非链接发射形态，N-01，2026-12-18）**：WHEN `--target native` 且 `--emit obj|llvm-ir|c11` 且无任何模块导出入口符号，THEN 编译器 SHALL 跳过 IR 链接与入口校验（不产生 `E-LINK-ENTRY`），对单个经 `verify_module_ir_v2` 校验的模块独立发射产物：导出符号保持 C ABI 外部名（`nm` 可见、无模块前缀），未解析导入保留为产物的未定义外部符号，`--safety-checks on`（默认）下产物引用确定性运行时符号，freestanding 用法须显式 `--safety-checks off`；多模块无入口项目 SHALL 返回确定性 usage 错误 `E-NATIVE-OBJ-MULTI-MODULE`（exit 2，接入 `ExplainRegistry`）；`--cc-arg` 与 `--target-triple` SHALL 照常生效并进入工具链指纹与缓存键。WHEN `--emit exe|staticlib|cdylib|utir` 或程序存在入口符号，THEN 既有链接行为 SHALL 逐字节不变。批准状态：编排者依据规格原文裁定（`E-LINK-ENTRY` 属链接期校验，本规格 §1 本就承诺 `obj` 为"单个或每模块"），用户裁决待确认（2026-12-18 对话框未答）。
- **AC-NATIVE-13（无入口发射路径的并行与缓存等价，N-01，2026-12-18）**：WHEN 无入口程序以 `--emit obj` 编译，THEN 产物在 `--jobs 1` 与 `--jobs 4` 下逐字节一致；per-module `.o` 缓存沿用 AC-NATIVE-08 的键材料 `(module_ir_digest, backend_id, target_triple, opt_level, debug, safety_checks, toolchain_fingerprint)`（含 `--cc-arg` 集合摘要）缓存于 `<cache-dir>/v4/obj/`，与模块化可执行构建共享同一缓存且互不投毒；跨进程暖缓存重建命中缓存时产物逐字节不变。校验链：模块经 `verify_module_ir_v2` 校验（上游强制）、`c11-emit` 路径的 LIR 经中端优化后 `verify_lir_module` 再校验，`verify_ir_v2`（整程序校验）在无链接路径不运行——整程序校验绑定于链接产物与 `.utir` 发布（AC-LINK-03 第 4 条）。批准状态同 AC-NATIVE-12。

---

## 3. CLI 接口增量契约（严格延续 `ADR-015` 纯编译器风格）

```text
utiny build (--manifest PATH | --root DIR | --compile-commands PATH) --out PATH
            [--target utiny-vm64-v2|native]
            [--backend llvm-ir|c11-emit|asm-emit]
            [--emit utir|exe|obj|staticlib|cdylib|llvm-ir|c11|asm]
            [--opt-level 0|1|2|3]
            [--debug]
            [--safety-checks on|off]
            [--cc PATH] [--linker PATH] [--sysroot PATH] [--target-triple TRIPLE]
            [-L DIR]... [-l LIB]...
            [--cc-arg FLAG]...
            [--full] [--jobs N] [--cache-dir PATH] [--cache-max-bytes N]
            [--error-format short|human|json|json-compact] [--max-errors N] [--deny-warnings]
```

默认兼容性规则：
- 未指定 `--target` 且未指定 `--backend`：维持 profile 原默认目标（`utiny-vm32-v1` / `utiny-vm64-v2`）与 `--emit utir`，100% 零破坏；
- 指定 `--target native` 时：默认 `--backend llvm-ir`、`--emit exe`、`--opt-level 0`、`--safety-checks on`；
- 指定 `--emit llvm-ir` 时：仅发射经校验 `.ll` 文本文件，**完全离线、无需调用外部 `clang`/`ld`**；
- `--cc-arg FLAG`（可重复，FEAT-F-02，2026-12-16 用户裁决）：按命令行顺序**原样**追加到每一次下游**编译**命令的末尾（固定参数与 `-target` 之后，含模块编译与按需运行时归档编译），**不**传给任何链接命令（链接参数透传不在范围内）；仅当 `--target native` 且 `--emit exe|obj|staticlib|cdylib` 时有效，与 `--emit utir|llvm-ir|c11` 或未指定 `--target native` 同用报 Usage 错（exit 2，不静默丢弃）；参数集合（逐条、顺序敏感）并入 `toolchain_fingerprint`，并因此进入全部下游编译缓存键（per-module `.o` 与运行时归档），不同集合互不复用产物、相同集合复用。

---

## 4. 严格诊断码表（100% 接入 `utiny --explain CODE`）

| 诊断码 | 默认级别 | `--deny-warnings` | 阶段 | 触发条件 |
|---|---|---|---|---|
| `E-NATIVE-BACKEND-UNKNOWN` | `error` | N/A | `project_config` | `--backend` 指定了未在 `BackendRegistry` 注册的后端标识 |
| `E-NATIVE-DUPLICATE-BACKEND` | `error` | N/A | `project_config` | 重复向 `BackendRegistry` 注册同一后端标识 |
| `E-NATIVE-EMIT-UNSUPPORTED` | `error` | N/A | `project_config` | 请求的 `--emit` 形态不被当前目标或后端支持（如 VM 目标请求 `exe`） |
| `E-NATIVE-TARGET-MISMATCH` | `error` | N/A | `project_config` | V1 Profile（`c0-safe/0.1`、`go0/0.1`）或非法组合请求 `--target native`（或明确转换边界违背） |
| `E-NATIVE-TOOLCHAIN-NOT-FOUND` | `error` | N/A | `codegen` | 未找到可用的本机 `clang`/`cc`/`ar` 或用户 `--cc`/`--linker` 路径不存在/不可执行 |
| `E-NATIVE-TOOLCHAIN-FAILED` | `error` | N/A | `codegen` | 外部 `clang`/`cc` 编译 `.ll` 或运行时归档失败（附截断后稳定工具 stderr 与调用摘要） |
| `E-NATIVE-LINKER-FAILED` | `error` | N/A | `link` | 外部 `ld`/`clang` 链接最终原生二进制/静态库/动态库失败（如缺失外部 `-l` 库或符号冲突） |
| `E-NATIVE-UNSUPPORTED-OP` | `error` | N/A | `codegen` | 当前后端版本暂不支持某特定 IR 指令或特性（显式 `recognized_unsupported`，严禁静默降级出错） |
| `E-NATIVE-IR-UNVERIFIED` | `error` | N/A | `codegen` | 内部防御不变量：拒绝编译任何未经 `verify_ir_v2` 校验的 IR |
| `E-NATIVE-ASM-MODULE` | `error` | N/A | `codegen` | asm-cpp 预处理汇编模块交给 `llvm-ir`/`c11-emit`（不可降为 IR/LIR），或 `asm-emit` 收到不含汇编单元的程序 |
| `W-NATIVE-NONREPRODUCIBLE-FLAG` | `warning` | `error` | `project_config` | 当前宿主工具链不支持路径重映射或确定性归档标志，原生产物字节级可复现性降级提示 |
| `W-ASM-STAGES` | `warning` | `error` | `codegen` | asm-cpp 两阶段审计提示：stage 1 = utiny 预处理（`--emit asm` 文本），stage 2 = 下游汇编器（`.o` 字节，经 `ToolchainDriver`） |

---

## 5. 显式排除边界（Phase 1 不做项，`recognized_unsupported`）

- 本阶段（Phase 1）**不做**跨编译（Cross-compilation，例如在 macOS arm64 上无 sysroot 生成 Linux x86_64 ELF）：若 `--target-triple` 与本机工具链不匹配且无有效 `--sysroot`，确定性报错并指引配置；
- 本阶段**不做**中端自研 SSA 优化 Pass（`utiny-lir` + `PassManager` 归 Phase 2）与 `c11-emit` 后端（归 Phase 2）；
- 本阶段**不做**跨语言混编 ABI（归 Phase 3）与 Query 微粒度缓存（归 Phase 4）；
- 本阶段**不引入**任何第三方 Cargo 依赖（如 `llvm-sys`/`inkwell`/`cranelift`/`object`），严格遵守 R5。

---

## 6. Given-When-Then 核心验收场景

### NATIVE-01：纯 C23 零运行时原生可执行文件与退出码等价
- Given 多文件 `c23/0.4` 工程（含 `_BitInt`、`constexpr`、结构体、多 TU 链接与标准 `<stdio.h>` 输出）
- When 执行 `utiny build --root <dir> --target native --safety-checks off --out <bin>`
- Then `ToolchainDriver` 仅调用 `clang` 编译模块 `.ll` 并直链系统 `libc`（链接 `0` 个 `libutiny_rt_*.a`）；脱离 `utiny` 直接运行 `<bin>`，其 stdout 与退出码与 `utiny-vm64-v2` 及 `clang -std=c23` 逐字节一致。

### NATIVE-02：Go 1.27 复合类型与并发协程原生编译运行
- Given 多包 `go1.27/0.4` 工程（含 `slice`、`map`、接口动态派发、`defer`/`panic`/`recover`、协程与 `chan`/`select`）
- When 执行 `utiny build --root <dir> --target native --opt-level 2 --out <bin>`
- Then `ToolchainDriver` 自动按需编译并缓存 `libutiny_rt_core.a` + `libutiny_rt_go.a`，产出独立原生可执行文件；脱离 `utiny` 运行 `<bin>`，输出与 `utiny-vm64-v2` 及原生 `go build` 逐字节一致。

### NATIVE-03：纯离线 `--emit llvm-ir` 与并行/增量等价
- Given 50 模块多文件工程与已清空的 `--cache-dir`
- When 分别以 `--target native --emit llvm-ir --jobs 1`、`--jobs 4` 及私有函数修改后的暖缓存执行编译
- Then 零外部进程被启动，`.ll` 产出在 `--jobs 1` 与 `--jobs 4` 下 SHA-256 字节级一致；全链路 `--emit exe` 下单模块私改仅重编译 1 个 `.o`（其余 `.o` 命中 `<cache-dir>/v4/obj/`）。

### NATIVE-04：`--debug` DWARF 源码行号断点可调试性
- Given 带多个函数调用的 C11 与 Go1 源码文件
- When 执行 `utiny build --target native --debug --out <bin>` 并以批处理 `lldb -b` 在指定原始源码 `file:line` 设置断点并运行
- Then `lldb` 成功解析源文件路径与行号并命中该断点，证明 DWARF 行表有效。

### NATIVE-05：错误源码绝不调用原生工具链、缺失工具链给出精准诊断
- Given 含类型错误的源码，以及模拟 `--cc /nonexistent/clang` 的合法源码
- When 分别执行 `utiny build --target native --error-format json --out <bin>`
- Then 前者在前端检查即阻断（零调用 `clang`，不创建 `<bin>`）；后者返回符合 `diagnostic-json.schema.json` 的 `E-NATIVE-TOOLCHAIN-NOT-FOUND` 且不创建 `<bin>`。

---

## 7. 五层规格

- **战略层**：完成 `UTinyCompiler` 从“VM 解释执行器”向“原生多语言编译器基础设施”的第一次结构性跃迁，使产物成为可脱离编译器独立运行的真实原生机器码。
- **范围层**：`crates/utiny-backend`（`CodegenBackend` SPI、`BackendRegistry`、`ToolchainDriver`、`llvm-ir` 后端、DWARF 行表、模块化静态运行时 `libutiny_rt_{core,go,poly}.a`）、`utiny-driver`/`utiny-cli` 原生参数接线、per-module `.o` 增量缓存、6 个真实 GitHub 仓库原生三方差分验证；不做跨编译、SSA 优化器、`c11-emit` 与跨语言混编。
- **结构层**：`LanguageFrontend -> VerifiedModuleIrV2 / VerifiedIrV2 -> CodegenBackend (llvm-ir) -> .ll (+ DWARF) -> ToolchainDriver (clang -x ir -c + modular libutiny_rt_*.a + ld/ar) -> Native exe / .o / .a / .dylib`。
- **框架层**：纯 Rust 2024 `std`（零未批新增第三方 crate），`Send + Sync` 线程安全 SPI 注册表，外部工具通过 `std::process::Command` 在净化环境中受控调用，产物通过临时文件原子重命名发布。
- **表现层**：纯编译器 CLI（`utiny build --target native ...`）与 `rustc` 风格 `short`/`human`/`json` 诊断（严格遵守 `diagnostic-json.schema.json`）。

---

## 8. 验收与追溯（TDD 里程碑与测试 ID）

- **里程碑拆分**：
  - **M1**：`crates/utiny-backend` 骨架、`CodegenBackend` SPI、`BackendRegistry`、`ToolchainDriver`（探测/审计/净化环境/错误处理）与 `E-NATIVE-*` 100% `--explain` 接入（`tests/native_m1_spi_toolchain.rs`）；
  - **M2**：`llvm-ir` 核心代码生成器（全量标量/浮点/复数/聚合/位域/指针/函数/闭包 + DWARF 行表 + 零运行时纯 C 路径 + `libutiny_rt_core.a`）（`tests/native_m2_c_llvm_ir.rs`）；
  - **M3**：Go 复合/接口/通道/协程/defer-panic 原生降级（`libutiny_rt_go.a`）、`ADR-017` 0.7 扩展钩子（`libutiny_rt_poly.a`）、多模块波次并行 `.o` 缓存与 `--emit exe|obj|staticlib|cdylib|llvm-ir`（`tests/native_m3_go_poly_parallel.rs`）；
  - **M4**：CLI 接线、6 个锁定 SHA GitHub 真实项目原生二进制三方差分验收（`scripts/acceptance/native-real-projects.sh`）、`lldb` DWARF 断点实测、全套工作区门禁与 ≥ 80% 覆盖率封板（`tests/native_m4_e2e_oracle.rs`）。
- **验证命令**：
  - `cargo fmt --all -- --check`
  - `cargo build --locked --workspace`
  - `cargo clippy --locked --workspace --all-targets -- -D warnings`
  - `cargo test --locked --workspace --all-targets`
  - `cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`
  - `bash scripts/self-check.sh`
  - `bash scripts/acceptance/native-real-projects.sh`

- **AC-STD-NATIVE-02（GNU 属性布局语义：packed/aligned 保真）**：WHEN `c11-native/0.5` 的 record/成员/typedef 声明位出现 `__attribute__((packed))` 或 `__attribute__((aligned(N)))`（含内核宏展开后的拼写），THEN utiny 前端折叠的 sizeof/offsetof/对齐常量与 clang 对同一源程序的取值一致（x86_64、clang 21.1.8 实测 2026-12-18：packed 结构体 7 字节、对齐 1；成员 aligned(8) → 偏移 8、record 16 字节；typedef aligned(32) 只抬升 `_Alignof` 不改 `sizeof` 并传导成员布局，数组步长按元素对齐取整；packed union 对齐 1；成员级 packed（三种拼写 `packed`/`__packed__`/内核宏 `__packed`，声明器前位与声明器后位）只把该成员的布局对齐降为 1，聚合类型成员整体按对齐 1 放置，union 成员 packed 后 union 对齐仍由未 packed 成员决定：char/int/char → size 6、off 1/5、record 对齐 1；int packed+aligned(2) → 偏移 2、record 对齐 2；packed int 后随 int → 偏移 8、record 12（clang 21.1.8 x86_64 编译并运行实测 2026-12-18，W4-D））；影响类型而未实现的属性（`mode`、`address_space`、`transparent_union`、`copy`、`force`）与位域成员上的成员级 `packed` 发 `E-C11-ATTR-UNSUPPORTED`，不再静默丢弃；普通成员上的成员级 `packed` 已实现（W4-D 2026-12-18）。范围说明：c11-emit 的 LIR 仅含标量类型、再生成 C 中不存在用户 record/typedef 声明（按值聚合被 E-ABI-CC-UNSUPPORTED 拒绝），故不涉及向再生成 C 透传属性文本。证据：`tests/kernel_attr_layout_fidelity.rs`、`tests/c_gnu_member_packed.rs`（clang 当裁判、运行期实测期望值）；设计 `fix/k31/DESIGN.md`；W4-D 成员级 packed。UNKNOWN（2026-12-18）：枚举前缀位置的 packed（尾随已实现）、空 record 与 aligned 组合、位域成员上的 aligned；位域成员上的成员级 packed 维持显式拒绝（W4-D 2026-12-18）。
