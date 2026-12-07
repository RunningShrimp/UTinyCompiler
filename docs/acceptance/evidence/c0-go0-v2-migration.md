# C0 / Go0 从 IR v1 迁移到 IR v2 的可行性证据

- 任务：task-3（P0.4，DAG 交付物 `docs/acceptance/evidence/c0-go0-v2-migration.md`，见 `docs/design/adr-018-work-dag.md:25-26,53`）
- 基线：`main` @ `b9b9546`（工作树干净，未运行构建/测试；本报告为只读静态分析）
- 分析对象：`C0Frontend`（`crates/utiny-frontend-c/src/adapters/c11_header_map_fn.rs:146-210`，`WholeProjectV1`）与 `Go0Frontend`（`crates/utiny-frontend-go/src/adapters/extract_go1_dependencies_fn.rs:118-212`，`WholeProjectV1`）
- 方法：读源码、规格/ADR 与测试，按 `文件:行号` 取证；证据不足处标 `UNKNOWN`。未改动任何源码、测试、Cargo 文件或 `docs/INSTANCE.md`。

## 0. 结论摘要

| 问题 | 结论 |
|---|---|
| v1 与 v2 在 C0/Go0 上的能力差 | v1 是 3 值类型、12 指令、3 终结符、单诊断、`utiny.ir.v1` 产物的封闭子集；v2 是带 `TypeTable`、聚合/指针/字符串/map/chan 等类型与指令、`DiagnosticBag`、`utiny.ir.v2` 产物的超集。C0/Go0 所需子集在 v2 中有逐条对应。 |
| 能否用现有 V2 前端 + 受限 profile 子集替代 | **不能**。`ProfileDescriptor` 没有 subset/语法开关；`C11V2Frontend`/`Go1V2Frontend` 的编译入口不接收 profile/subset；C11/Go1 管线硬编码各自语法与语义；诊断码、C0 checked 溢出、Go0 单包约束均不同。 |
| 是否必须新写 V1→V2 lowering | **必须**。仓库无任何现成转换器；v1 指令集是 v2 的真子集，lowering 机械可行，但需新模块与等价性测试。 |
| 对 `CompiledProgram::V1/V2`、VM v1、tests 的影响 | `CompiledProgram` 无需新增变体；V1 路径与 VM v1 dispatcher 必须原样保留；0.1 测试不动。新增 0.2 测试即可，若原地改 0.1 则需重写 34+27 处 profile 断言、49 行 vm32 目标、84 行诊断码断言等，不可接受。 |
| 是否建议迁移 | **建议迁移：是，但仅以“新增 c0-safe/0.2、go0/0.2（V2 + utiny-vm64-v2）并存”的方式**；反对原地迁移 0.1，反对复用 c11/0.2 或 go1/0.2 作为受限子集。 |

一句话：**P0.4 的可行性结论是“可迁移，但必须新增版本并存，不能原地切换”**。这与冻结契约（`docs/design/12-c11-go-type-system-and-capabilities.md:10-11`、`docs/specs/SPEC-TYPE-002.md:15`）一致。

---

## 1. 现状基线

### 1.1 两个 0.1 前端

```
crates/utiny-frontend-c/src/adapters/c11_header_map_fn.rs:146-210
  descriptor: c0-safe/0.1, language_family "c", target utiny-vm32-v1,
              IrVersion::V1, source_extensions [".c0",".c"],
              entry_policy I32Return, supports_stdlib=false,
              supports_parallel_modules=false, supports_multi_error_recovery=false
  compilation_mode: CompilationMode::WholeProjectV1 (166-168)
  compile_project: c0::compile_with_cache(...) -> FrontendProgram::V1(ProgramIr) (177-210)
```

```
crates/utiny-frontend-go/src/adapters/extract_go1_dependencies_fn.rs:118-212
  descriptor: go0/0.1, target utiny-vm32-v1, IrVersion::V1,
              source_extensions [".go0",".go"], entry_policy UnitReturn,
              supports_stdlib=false, supports_parallel_modules=false,
              supports_multi_error_recovery=false (allow_inserted_lex_spans=true)
  compilation_mode: CompilationMode::WholeProjectV1 (138-140)
  compile_project: go0::compile_with_cache(...) -> FrontendProgram::V1(ProgramIr) (149-182)
```

两个前端都只使用 v1 IR 符号，没有引用任何 `utiny_ir::v2` 类型：

- `crates/utiny-frontend-c/src/c0/mod.rs:7-9`：`utiny_ir::{CompareOp, I32Op, ProgramIr, ValueType}`
- `crates/utiny-frontend-go/src/go0/mod.rs:11-13`：`utiny_ir::{BlockIr, CompareOp, FunctionIr, I32Op, Instruction, Overflow, ProgramIr, Terminator, ValueType}`

### 1.2 C0/Go0 的编译入口与 body cache

- C0：`crates/utiny-frontend-c/src/c0/c0_result.rs:33-41` `compile_with_cache(..., Option<&mut dyn LexCache>, Option<&mut dyn BodyCache>) -> C0Result<Option<ProgramIr>>`；`149-175` 逐函数调用 `lower_cached` 并组装 `ProgramIr{target,snapshot_id,functions}`；`178-219` 用 `cache.load_body` / `store_body` 存取 `CachedBody{ir: Option<FunctionIr>, facts}`。
- Go0：`crates/utiny-frontend-go/src/go0/lower_main_fn.rs:25-33` 同样接收 `Option<&mut dyn BodyCache>`；`155-185` 存取 `CachedBody`；`crates/utiny-frontend-go/src/go0/mod.rs:10` 引入 `BodyCache, CachedBody`。

结论：0.1 的增量编译缓存是 **v1 函数 IR** 的缓存（`BodyCache`/`CachedBody`），与 v2 的 `BodyCacheV2`/`CachedBodyV2` 不是同一套键/值类型（SPI 定义见 `crates/utiny-frontend-spi/src/lib.rs:42-79`）。

### 1.3 Driver 的分派与穷尽性

- `crates/utiny-driver/src/analyze.rs:76-108` `WholeProjectV1`：只给 `ctx.body_cache_v1=Some(...)`、`body_cache_v2=None`；`103-106` 只有 `FrontendProgram::V1(p)` 被接受，其他分支返回 `AnalyzedProgram::V1(None)`（**静默丢弃**）。
- `crates/utiny-driver/src/analyze.rs:109-143` `WholeProjectV2`：只给 `body_cache_v2=Some(...)`、`body_cache_v1=None`；`138-141` 只有 `FrontendProgram::V2(p)` 被接受，其他分支返回 `AnalyzedProgram::V2(None)`。
- `crates/utiny-driver/src/compile.rs:32-65`：`AnalyzedProgram::V1` 分支 `expect(Some)`（34）后 `verify_v1_program(policy)`（40）→ `CompiledProgram::V1`（41）；`AnalyzedProgram::V2` 分支 `expect(Some)`（53）后 `verify_ir_v2(program, profile)`（54）→ `CompiledProgram::V2`（55）。`None` 会直接 panic。

这两处决定了：**descriptor 的 `ir_version`、`compilation_mode`、前端实际返回的 `FrontendProgram` 变体、profile 注册必须原子切换**，否则先静默降级再 panic。

### 1.4 Profile 注册、目标与快照

- `crates/utiny-core/src/project/c0_profile.rs:25,27`：`TARGET="utiny-vm32-v1"`、`TARGET_VM64_V2="utiny-vm64-v2"`；`29-34` `IrVersion{V1,V2}`；`44-58` `ProfileDescriptor` 字段（无 subset 字段）；`71-100` 内置 `c0-safe/0.1`（V1、vm32）与 `go0/0.1`（V1、vm32）；`101-128` `c11/0.2`、`go1/0.2`（V2、vm64）；`129-184` 0.3/0.4 profile（workspace、stdlib、parallel 等能力递增）。
- `crates/utiny-core/src/project/project_input.rs:223-245`：target 只允许 vm32/vm64；`validate_profile_target_pair` 要求 `lookup_profile(profile).target == target`，否则 `E-TARGET-PROFILE-MISMATCH`。
- `crates/utiny-core/src/source.rs:19-58`：`snapshot_id` 的哈希材料包含 `"utiny.snapshot.v1"` + `language_profile` + `target` + 每文件 `logical_path`/`digest`。**profile 或 target 一变，同一份源码的 snapshot_id 就变**。

### 1.5 产物与运行路径

- v1 artifact：`crates/utiny-ir/src/artifact.rs:8` `FORMAT="utiny.ir.v1"`；`10-16` `validate_v1_profile` 只接受 `c0-safe/0.1`/`go0/0.1`，否则 `E-ARTIFACT-PROFILE`；`46-80` 构造/校验；`129-160` 解码时再校验 format 与 profile。
- v2 artifact：`crates/utiny-ir/src/v2/artifact/artifact_format_v2.rs:3` `ARTIFACT_FORMAT_V2="utiny.ir.v2"`；`6-22` envelope 额外带 data-model/type-rules/numeric-semantics 版本与 `type_table_digest`/`aggregate_layout_digest`；`37-50` `from_build` 要求注册 profile 的 `ir_version == V2`，否则 `E-ARTIFACT-PROFILE "unsupported IR v2 artifact profile"`；`221-258` `AnyVerifiedArtifact` 按 format 字符串分派 v1/v2。
- `crates/utiny-driver/src/artifact_io/publish_build_fn.rs:3-112`：`publish_build` 对 `CompiledProgram::V1/V2` 双分派；`run` 只支持 v1 artifact，`run_any_with_frame_limit` 才双分派。
- `crates/utiny-cli/src/run_commands.rs:98-134`：CLI `run` 已使用 `run_any_with_frame_limit`，同时匹配 `RunOutput::V1` 与 `RunOutput::V2`。

---

## 2. Q1：v1 与 v2 在 C0/Go0 上的能力差异

### 2.1 类型系统

| 维度 | v1（C0/Go0 当前） | v2（c11/0.2、go1/0.2） | 迁移影响 |
|---|---|---|---|
| 值类型 | `ValueType{I32,Bool,Unit}`（`crates/utiny-ir/src/lib.rs:15-21`） | `TypeId + TypeTable`，`TypeKind` 覆盖 Unit/Bool/各宽度整型/Float/Complex/String/Array/Slice/Struct/Union/Enum/Pointer/Func/Map/Interface/Chan/Named/TaggedEnum/DynValue/Rc/RefCell（`crates/utiny-ir/src/v2/types.rs:122-207`） | C0/Go0 只需 Unit/Bool/I32；`I32` 有符号对应 `TypeId(6)`（`crates/utiny-ir/src/v2/types/ids.rs:4-57`） |
| 函数签名 | `params: Vec<ValueType>`，`return_type: ValueType`（`lib.rs:30-37`） | `params: Vec<TypeId>`，`results: Vec<TypeId>`（`crates/utiny-ir/src/v2/inst.rs:175-182`） | 机械映射：`I32→6`、`Bool→1`、`Unit→0`（0 为 unit_id，`ids.rs:59`） |
| 数值语义 | 由 v1 VM + profile 固定：C0 `Overflow::Checked`、Go0 `Overflow::Wrapping`（`crates/utiny-ir/src/lib.rs:88-92`；`crates/utiny-frontend-c/src/c0/body/checked.rs:7`） | `IntOp` + `OverflowMode{Checked,UnsignedWrap,Wrapping}`（`inst.rs:606-619,646-650`），语义由 profile/类型规则决定 | lowering 可保留 C0 Checked / Go0 Wrapping；但需新 profile 明确声明 |
| 局部槽 | `Instruction::Local(usize, ValueType)`（`lib.rs:45-68`） | `InstructionV2::Local(usize, TypeId)`（`inst.rs:215`） | 一一对应；槽上限/初始化校验需实现时确认（见 §7 UNKNOWN） |

### 2.2 指令集：v1 是 v2 的真子集

v1 全部 12 条指令（`crates/utiny-ir/src/lib.rs:45-68`）与 3 条终结符（`72-76`）均有 v2 直接对应：

| v1 指令/终结符 | v2 对应 | 证据 |
|---|---|---|
| `ConstI32(i32)` | `ConstInt{ty: TypeId, bits: u64}` | `inst.rs:195-198` |
| `ConstBool(bool)` | `ConstBool(bool)` | `inst.rs:194` |
| （v1 无 unit 常量） | `ConstUnit` | `inst.rs:193`（lowering 可选） |
| `Local(usize, ValueType)` | `Local(usize, TypeId)` | `inst.rs:215` |
| `LoadLocal(usize)` / `StoreLocal(usize)` | `LoadLocal` / `StoreLocal` | `inst.rs:216-217` |
| `I32Op{op,overflow}` | `IntOpAt{ty,op,overflow,source}` | `inst.rs:349-354`（v2 算术指令要求 `SourceSpan`） |
| `I32OpAt{op,overflow,source}` | 同上 | `inst.rs:349-354` |
| `Compare(CompareOp)` | `CompareAt{ty,op: CompareOpV2,source}` | `inst.rs:365-369` |
| `Not` | `Not` | `inst.rs:370` |
| `Call{function: usize}` | `CallDirect{function}` | `inst.rs:377-379` |
| `Drop` | `Drop` | `inst.rs:593` |
| `Terminator::Return` | `TerminatorV2::Return{count}` | `inst.rs:598-602` |
| `Terminator::Jump{target}` | `Jump{target}` | `inst.rs:598-602` |
| `Terminator::Branch{if_true,if_false}` | `Branch{if_true,if_false}` | `inst.rs:598-602` |

两点必须显式处理，不能“照抄”：

1. **SourceSpan**：v1 的 `Compare` 与普通 `I32Op` 没有 span；v2 的 `IntOpAt`/`CompareAt` 要求 `source: SourceSpan`。lowering 必须为这些指令合成 span（取函数入口/零长度 span 需在实现时定标准），否则无法构造 v2 指令。
2. **ConstInt 的 bits 编码**：v2 verifier 只校验 `ty` 是整型（`crates/utiny-ir/src/v2/verify/block_constants.rs:19-21`），没有在 verifier 层强制符号扩展方式；lowering 必须与 v2 VM 的读取方式一致（i32 负数如何放入 u64）。本报告未逐行读 VM 的 `ConstInt` 解码，标 **UNKNOWN，实现前必须确认**。

### 2.3 诊断

| 维度 | v1（C0/Go0） | v2（c11/go1 0.2） |
|---|---|---|
| 返回形态 | `C0Result<Option<ProgramIr>>` / `DiagnosticResult<Option<ProgramIr>>`，首个错误即返回（`c0_result.rs:33-41`；`lower_main_fn.rs:25-33`） | `(Option<ProgramIrV2>, DiagnosticBag)` + `DiagnosticLimits`（`crates/utiny-frontend-c/src/adapters/c11_v2_frontend.rs:32-54`；`crates/utiny-frontend-go/src/go1/compile_with_cache_bag_inner_fn.rs:9-20`） |
| 恢复能力 | descriptor `supports_multi_error_recovery=false`（C0 149-163；Go0 121-136） | C11/Go1 0.2 descriptor 为 `true`（`c0_profile.rs:101-128`） |
| 诊断码 | `E-C0-*` / `E-GO0-*`（`c11_header_map_fn.rs:212+`；`extract_go1_dependencies_fn.rs:184-211`），测试中按行计 84 处断言 | v2 类型/语义错误使用 `E-TYPE-*` 等（`crates/utiny-ir/src/v2/verify/ir.rs` 等），与 0.1 码表不同 |

迁移要点：lowering 只搬运已生成的 v1 `ProgramIr`，**不新增/改写诊断**，因此新适配器可以把 c0/go0 的 `DiagnosticBag` 原样返回，码与首错顺序不变；新 profile 的 `supports_multi_error_recovery` 应继续为 `false`，不能继承 c11/go1 的 `true`。

### 2.4 快照与产物

- `snapshot_id`：两代共用同一 `Snapshot` 结构（`crates/utiny-core/src/source.rs:12-17`），但 id 哈希包含 profile+target（`19-58`），所以 **同一份源码从 0.1 切到 0.2 必然得到新 id**。这不是 bug，是 provenance 的正确行为；但缓存、黄金向量和测试中硬编码的 id 必须预期更新。
- v1 产物：`utiny.ir.v1`，profile 白名单只有 c0/go0（`artifact.rs:8-16`）。
- v2 产物：`utiny.ir.v2`，要求注册为 V2 的 profile + 类型表/聚合布局 digest（`artifact_format_v2.rs:3-50`）。

### 2.5 stdlib

- C0 与 Go0 的 descriptor 都是 `supports_stdlib=false`（`c11_header_map_fn.rs:160`；`extract_go1_dependencies_fn.rs:132`）。
- `c11/0.2`、`go1/0.2` 的 descriptor 同样 `supports_stdlib=false`（`c0_profile.rs:101-128`）；stdlib 档案能力在 0.3 profile 才启用（`c0_profile.rs:129-156`；`crates/utiny-frontend-c/src/adapters/c11_v3_frontend.rs:15,68-70,174-176`）。
- Go0 不接入虚拟 stdlib/多包机制；Go1 侧的 `virtual_go_stdlib` 与多包准备逻辑（`extract_go1_dependencies_fn.rs:32-44`；`crates/utiny-frontend-go/src/go1/packages/prepare_multi_package_go1_bag_fn.rs:16-26,71-94`）属于 Go1 路径，不是 Go0。

**结论**：本次 0.1→0.2 迁移不涉及 stdlib 能力变化；stdlib 是 0.3/0.4 的增量，不是本任务的阻塞项。

### 2.6 VM 执行路径

| 维度 | v1 | v2 |
|---|---|---|
| 入口 | `crates/utiny-ir/src/vm/default_max_frames.rs:58-72` `execute` → `execute_with_frame_limit(..., DEFAULT_MAX_FRAMES=256)`；`74-109` `execute_function` | `crates/utiny-ir/src/v2/vm/entry.rs:11-20` `execute_v2` / `execute_v2_with_output` → `VmExecResult{values,stdout,stderr}`；`22-64` `execute_v2_function` |
| 预算 | `RunLimits{max_steps}`，帧数固定 256、上限 1024（`default_max_frames.rs:3-12`） | `RunLimitsV2`（含 `max_steps`、`max_frames` 等），由 driver 原样传入（`outcomes.rs:86-96`） |
| 输出 | `RunOutcome::I32/Unit` | `RunOutput::V2`（values/stdout/stderr） |
| 指令分派 | 仅 v1 指令，`default_max_frames.rs:161-212` | v2 VM 独立实现（`crates/utiny-ir/src/v2/vm/`） |

迁移要点：C0/Go0 没有 I/O，v2 的 stdout/stderr 应为空；真正变化的是 **预算语义**。为了让 0.2 的 C0/Go0 行为与 0.1 对齐，新 profile 必须把 `max_frames` 固定为 256（或至少在驱动层 pin），否则“同样程序在不同帧上限下报错/不报错”的差异会泄漏到可观察行为。

---

## 3. Q2：能否用现有 V2 前端 + 受限 profile 子集替代？

### 3.1 候选方案

| 方案 | 描述 | 结论 |
|---|---|---|
| A. 给 `c11/0.2` 加“C0 子集”开关，复用 `C11V2Frontend` | 新增 profile 字段/参数，让 C11 前端只接受 C0 子集 | **不可行**（语义/诊断/解析器不是子集关系） |
| B. 给 `go1/0.2` 加“Go0 子集”开关，复用 `Go1V2Frontend` | 同上 | **不可行**（多包/导入/stdlib/诊断不同） |
| C. 新写 V1→V2 lowering，新 profile 复用 c0/go0 编译器 | 0.1 编译器产出 `ProgramIr`，再 lift 成 `ProgramIrV2` | **可行，推荐** |
| D. 把 c0/go0 编译器直接改成产出 `ProgramIrV2` | 不经 v1 中间层 | 可行但改动最大，且会把 0.1 与 0.2 绑死；不建议作为第一步 |

### 3.2 为什么 A/B 不可行（证据）

1. **没有 subset 元数据**：`ProfileDescriptor` 只有 `language_family/target/ir_version/...` 等字段（`c0_profile.rs:44-58`），没有语法子集/特性开关；加字段等于改 profile schema 与 12 个内置 profile 的构造，且仍解决不了解析器问题。
2. **编译入口不接收 profile**：`C11V2Frontend::compile_project` 调 `c11::compile_with_cache_bag(files,target,snapshot_id,require_entry,facts,lex_cache,body_cache_v2,limits)`（`c11_v2_frontend.rs:32-54`），签名里没有 profile/subset；Go1 的 `compile_with_cache_bag_inner` 同理（`compile_with_cache_bag_inner_fn.rs:9-20`）。要“按 profile 限子集”，必须给整个前端加过滤层。
3. **语法/语义不同**：C11 管线包含 typedef、C11 类型环境、隐式转换等（`crates/utiny-frontend-c/src/c11/compile_with_cache_bag_fn.rs:4-13,53-100+`）；C0 明确无 typedef、无隐式声明、仅 int/void。Go1 接受包/导入/多包/stdlib 机制；Go0 是单包、无导入、无 stdlib。让 C11/Go1 拒绝这些构造，得到的是“另一个前端”，不是复用。
4. **诊断码不同**：0.1 使用 `E-C0-*`/`E-GO0-*`（`c11_header_map_fn.rs:212+`；`extract_go1_dependencies_fn.rs:184-211`），v2 类型系统使用 `E-TYPE-*` 等；测试按行计 84 处断言锁定了 0.1 码表。复用 V2 前端无法在不改测试的情况下产出原码。
5. **语义不同**：C0 是 checked 溢出（`c0/body/checked.rs:7`），C11 的整数转换/提升语义不同；Go0 是 wrapping 且单包（`crates/utiny-ir/src/lib.rs:88-92`，`docs/design/10-type-system-extension.md:11-19`），Go1 的常量/包语义不同。受限 profile 只限“接受什么”，改不了“算出来是什么”。

因此，**“V2 前端 + 受限 profile 子集”只能得到新的 C0-like/Go0-like 语言，不是已验收的 c0-safe/0.1、go0/0.1 行为**；若目标只是把 0.1 程序搬到 v2，必须保留原前端并做 lowering。

### 3.3 为什么 lowering 可行

- **指令覆盖完整**：§2.2 已逐条列出 12 指令 + 3 终结符的 v2 对应；没有“v1 有、v2 无”的指令。
- **类型映射封闭**：C0/Go0 只用 Unit/Bool/I32，对应 `TypeId(0/1/6)`（`crates/utiny-ir/src/v2/types/ids.rs:4-57`）；`TypeTable::new_v2()` 已包含这些固定槽位（`crates/utiny-ir/src/v2/types/ids.rs:4-57`；示例构造见 `crates/utiny-ir/src/v2/linker/entry.rs:92,131-145`）。
- **envelope 可构造**：`ProgramIrV2` 需要三个版本串与两个 digest（`crates/utiny-ir/src/v2/inst.rs:154-173`）；仓库已有构造样板（`v2/linker/entry.rs:131-152`），且 `verify_ir_v2` 会校验（`crates/utiny-ir/src/v2/verify/ir.rs:32-49`）。
- **无现成转换器**：在 `crates/` 全量检索 `from_v1|v1_to_v2|lower_v1|ProgramIrV2::from|impl From<ProgramIr` 为 **0 命中**，所以这是新代码，不是“接线”。
- **验证目标明确**：lift 后调用 `verify_ir_v2(&program, "c0-safe/0.2")` 必须通过；再用同一批程序对比 v1 VM 与 v2 VM 的结果/错误，作为等价性门禁。

### 3.4 lowering 的两种落点

| 落点 | 做法 | 优点 | 风险 |
|---|---|---|---|
| 整程序后置 pass | c0/go0 仍用 `WholeProjectV1` 产出 `ProgramIr`，在适配器/驱动层整体 lift 成 `ProgramIrV2` | 改动集中、易测试、0.1 代码零改 | `WholeProjectV2` 不提供 `BodyCache`（`analyze.rs:76-143`），会丢 body cache；需过渡 `CompilationMode` 或临时禁用缓存 |
| 逐函数 lift（推荐长期） | 在 c0/go0 的编译循环里对每个 `FunctionIr` lift，并写入 `CachedBodyV2` | 与 V2 缓存/增量模型一致 | 要改 c0/go0 的缓存接口与 driver 分派，改动面较大 |

建议：**P1 先做独立、无副作用的整程序 lifter 与等价性测试；P2 集成时优先改为逐函数 lift + `BodyCacheV2`，若排期不允许，再用“过渡 CompilationMode 同时提供两种 cache”保 parity**，并把“禁用 body cache”仅作为最后手段（会影响增量性能与 parity 证据）。

---

## 4. Q3：对 outcomes.rs、VM v1 dispatcher、tests 的影响

### 4.1 `CompiledProgram::V1/V2`（`crates/utiny-driver/src/outcomes.rs:57-62`）

- **不需要新增变体**。新 profile 走 `verify_ir_v2` 后自然产生 `CompiledProgram::V2`（`compile.rs:52-65`）；0.1 继续 `CompiledProgram::V1`。
- `artifact_format()` 已双分派（`outcomes.rs:64-84`）：V1→`utiny.ir.v1`、V2→`utiny.ir.v2`。
- `execute_entry` 已双分派（`86-96`）；`execute_v1_function`/`execute_v2_function` 已做交叉格式拒绝（`98-130`）。
- `artifact_io` 已双分派（`publish_build_fn.rs:3-112`）；CLI `run` 已用 `run_any_with_frame_limit`（`run_commands.rs:98-134`）。
- 唯一需要改的是 **调用方如何选择 V1/V2**：由 profile 的 `ir_version` 与 `compilation_mode` 驱动，不应在 `CompiledProgram` 上开新分支。

### 4.2 VM v1 dispatcher

- **必须原样保留**：0.1 产物、0.1 测试与兼容承诺都依赖它（`docs/design/adr/ADR-005-type-table-and-ir-v2.md:41`；`docs/design/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md:20`）。
- 代表测试：`tests/ir_vm.rs:8-35` 构造 vm32 `ProgramIr`、`verify_ir`、`execute(RunLimits{max_steps:2})` 断言 `I32(42)`；`tests/c0.rs` / `tests/go0.rs` 通过 `Session::build` + `execute_entry` 走 V1 路径（`tests/c0.rs:97-104`；`tests/go0.rs:105-113`）。
- 迁移只新增 v2 路径，不替换 v1 dispatcher。`outcomes.rs:86-96` 的 V1 分支仍要把 `RunLimitsV2.max_steps` 转成 `RunLimits{max_steps}`，这段不能删。

### 4.3 tests 影响

**如果采用“新增 0.2、0.1 不动”的方案**：

| 测试面 | 影响 |
|---|---|
| 0.1 profile/target/产物 | 不动；`c0-safe/0.1` 34 行、`go0/0.1` 27 行、`utiny-vm32-v1` 49 行保持原断言 |
| 0.1 诊断码 | 不动；`E-C0-*`/`E-GO0-*` 共 84 行断言保持 |
| 0.1 parity | `tests/incremental_parity.rs:11-20` 的 `("c0-safe/0.1","c")`、`("go0/0.1","go")` 基线保留；新增 0.2 变体 |
| SPI 迁移测试 | `tests/v04_frontend_recovery.rs:219-291`（TEST-SPI-MIGRATE-01）当前显式断言 `FrontendProgram::V1`，保留；新增 `FrontendProgram::V2` 的 0.2 对应用例 |
| artifact | `tests/artifact.rs:27-40` 的 v1 mint/roundtrip 保留；新增 v2 artifact mint/roundtrip 与 `AnyVerifiedArtifact` 分派测试 |
| VM | `tests/ir_vm.rs` 保留；新增 v2 VM 等价性/预算测试 |

**如果原地改 0.1（不推荐）**，静态影响至少包括：

- 34 行 `c0-safe/0.1` + 27 行 `go0/0.1` 断言；
- 49 行 `utiny-vm32-v1` 断言；
- 84 行 `E-C0-*`/`E-GO0-*` 诊断码断言；
- `tests/artifact.rs` 的 v1 产物/目标断言（12,35 等）；
- `tests/incremental_parity.rs` 与 `tests/m6_parity_compat.rs` 的 0.1 兼容基线（`incremental_parity.rs:11-20`；`m6_parity_compat.rs:164-166`）；
- `TEST-SPI-MIGRATE-01` 的 `FrontendProgram::V1` 语义（`v04_frontend_recovery.rs:247-249,283-285`）。

这会直接违反“现有 v1 测试必须保留”（`ADR-005:41`）与“0.1 永久冻结、零回归”（`docs/design/12:10-11`），因此不应作为候选。

---

## 5. Q4：分阶段迁移计划与风险

### 5.1 分阶段计划（建议）

| 阶段 | 内容 | 退出条件（验证） |
|---|---|---|
| P0（本报告） | 静态可行性、能力差、测试锁定、方案取舍 | 本文件评审通过；P0.4 状态可更新 |
| P1：独立 lifter | 新增无副作用的 `lower_program_v1_to_v2(&ProgramIr, &ProfileDescriptor) -> Result<ProgramIrV2, LowerError>`（建议放 `crates/utiny-ir/src/v2/lower_v1/`，具体路径由实现任务定）；覆盖 12 指令 + 3 终结符 + 标量映射 + span 合成 + `ConstInt` 编码 | 单元测试逐指令通过；lift 后 `verify_ir_v2` 通过；0.1 代码与测试零改动 |
| P2：新 profile + 适配器 | 注册 `c0-safe/0.2`、`go0/0.2`（vm64、V2、`supports_multi_error_recovery=false`）；新增/扩展前端适配器：仍调用 c0/go0 编译，产出 `ProgramIr` 后 lift；解决 `BodyCache` 与 `WholeProjectV2` 的缓存矛盾 | 新 profile 的 check/build/run 可用；0.1 全部测试不改且通过；新 profile 的 0.1 等价程序输出一致（I32/Unit、错误码、首错顺序） |
| P3：driver/artifact/CLI/parity | 让新 profile 走 V2 artifact（metadata/digests）；pin `max_frames=256`；新增 0.2 的 incremental parity、diagnostics、artifact、VM 测试；更新覆盖 | `cargo test --locked --workspace --all-targets` 全绿；覆盖率 ≥80%（AGENTS.md）；0.1 证据不变 |
| P4：收口 | 将整程序 lift 改为逐函数 lift + `CachedBodyV2`（若 P2 用了过渡模式）；评估进入 HIR/LIR 统一主干（DAG P2.2） | 增量 parity 与全量字节等价保持；0.1 永久冻结；再决定是否扩展 0.3/0.4 |

排序理由：**先做与集成解耦的 lifter（P1）**，可以最早验证“v1 子集能否无损映射”并暴露 span/bits/预算问题；再做 profile/适配器（P2），此时才触碰 `analyze.rs`/`compile.rs` 的原子切换；最后做 parity/产物（P3）。不要先改 profile 再补 lowering——那会经历一个 `FrontendProgram` 与 descriptor 不匹配的窗口，`analyze.rs:103-106` + `compile.rs:34` 会先静默降级再 panic。

### 5.2 风险清单

| # | 风险 | 证据 | 严重度 | 缓解 |
|---|---|---|---|---|
| R1 | 原地迁移 0.1 破坏冻结契约与兼容性 | `docs/design/12:10-11`；`SPEC-TYPE-002:15`；`ADR-005:41`；`ADR-018:20` | 高 | 只新增 0.2，0.1 零改动 |
| R2 | mode/kind 不一致导致静默降级 + panic | `analyze.rs:103-106`（非 V1→V1(None)）；`compile.rs:34`（expect） | 高 | descriptor/compilation_mode/FrontendProgram/registry 原子切换；加一条断言“descriptor.ir_version 与返回变体一致”的集成测试 |
| R3 | body cache 类型不匹配，丢失增量复用/parity | `analyze.rs:76-143`（V1/V2 二选一）；`c0_result.rs:33-41,178-219`；`lower_main_fn.rs:25-33`；`spi/lib.rs:42-79` | 高 | P2 优先逐函数 lift + `BodyCacheV2`；过渡期用双 cache 模式；最后才考虑禁用缓存 |
| R4 | 运行预算语义漂移（帧数/步数） | `outcomes.rs:86-96`；`default_max_frames.rs:3-12` | 中高 | 新 profile pin `max_frames=256`；新增预算边界测试 |
| R5 | snapshot_id 变化导致缓存/黄金向量失配 | `source.rs:19-58`（profile+target 入哈希） | 中 | 文档化预期；测试按新 profile 生成 id；不要复用 0.1 的 id 常量 |
| R6 | span/ConstInt 编码实现偏差导致运行时差异 | `inst.rs:349-354,365-369`（SourceSpan）；`block_constants.rs:19-21`（只校验 ty） | 中 | P1 明确 span 合成规则与 bits 编码；用负 i32、比较、溢出边界用例锁死 |
| R7 | 诊断码/首错顺序漂移 | `c11_header_map_fn.rs:212+`；`extract_go1_dependencies_fn.rs:184-211`；测试 84 行断言 | 中 | lowering 不改诊断；新适配器原样返回 c0/go0 的 bag；新增 0.2 诊断快照测试 |
| R8 | artifact 元数据/digest 不满足 v2 校验 | `artifact_format_v2.rs:37-50`；`v2/verify/ir.rs:32-49` | 中 | 复用 `v2/linker/entry.rs:131-152` 的构造样板；新增 roundtrip/篡改测试 |
| R9 | 测试矩阵与覆盖率工作量被低估 | 34+27+49+84 行 0.1 锁定；AGENTS.md 覆盖率 ≥80% | 中 | 0.1 测试不动；只加 0.2；把等价性测试纳入 P1/P2 退出条件 |
| R10 | 删除/替换 VM v1 dispatcher | `ADR-005:41`；`ADR-018:20`；`tests/ir_vm.rs` | 低（只要不删） | 明确“只增不减”；V1 分支保留 |

### 5.3 不推荐路径

- **原地把 `c0-safe/0.1`、`go0/0.1` 改成 V2/vm64**：违反冻结契约，测试与产物基线大面积重写，且无法同时保留 0.1 产物解释路径。
- **复用 `c11/0.2`/`go1/0.2` 受限子集**：见 §3.2，语义/诊断/解析器都不是子集关系。
- **先改 descriptor 再补 lowering**：会落入 R2 的 panic 窗口。
- **删除或绕过 v1 VM/dispatcher**：破坏 0.1 兼容与 `ADR-005/018`。

---

## 6. Q5：证据索引（按结论汇总）

| 结论 | 证据（文件:行号） |
|---|---|
| C0Frontend = WholeProjectV1 + V1 | `crates/utiny-frontend-c/src/adapters/c11_header_map_fn.rs:146-210`（descriptor 149-163；mode 166-168；compile 177-210） |
| Go0Frontend = WholeProjectV1 + V1 | `crates/utiny-frontend-go/src/adapters/extract_go1_dependencies_fn.rs:118-212`（descriptor 121-136；mode 138-140；compile 149-182） |
| v1 类型/指令/终结符 | `crates/utiny-ir/src/lib.rs:13-117`（类型 15-21；ProgramIr 23-28；FunctionIr 30-37；Instruction 45-68；Terminator 72-76；I32Op/Overflow/CompareOp 78-102） |
| v2 envelope/类型/指令 | `crates/utiny-ir/src/v2/inst.rs:154-173,175-182,192-593,598-602`（映射指令 193-217,349-379,593；IntOp 606-619；OverflowMode 646-650；CompareOpV2 654-661） |
| TypeTable/固定 TypeId | `crates/utiny-ir/src/v2/types.rs:8,122-212`；`crates/utiny-ir/src/v2/types/ids.rs:4-59`；`types/store.rs:18-42`；`types/validate.rs:7` |
| v2 verifier 目标/profile/版本/digest | `crates/utiny-ir/src/v2/verify/ir.rs:13-108` |
| v2 构造样板 | `crates/utiny-ir/src/v2/linker/entry.rs:92,131-152` |
| v1 artifact | `crates/utiny-ir/src/artifact.rs:8-16,19-31,46-80,129-160` |
| v2 artifact | `crates/utiny-ir/src/v2/artifact/artifact_format_v2.rs:3-50,221-258` |
| profile 注册/字段/目标校验 | `crates/utiny-core/src/project/c0_profile.rs:25-34,44-58,71-128`；`project_input.rs:223-245`；`crates/utiny-driver/src/diagnostics/project_limits.rs:72-80` |
| 快照 id 含 profile+target | `crates/utiny-core/src/source.rs:12-58` |
| driver V1/V2 分派 | `crates/utiny-driver/src/analyze.rs:76-143`；`compile.rs:32-65`；`outcomes.rs:16,52-130,171-181` |
| artifact/CLI 双分派 | `crates/utiny-driver/src/artifact_io/publish_build_fn.rs:3-112`；`crates/utiny-cli/src/run_commands.rs:98-134` |
| v1 VM/dispatcher | `crates/utiny-ir/src/vm/default_max_frames.rs:3-12,58-109,111-232` |
| v2 VM | `crates/utiny-ir/src/v2/vm/entry.rs:11-64` |
| native backend 只吃 VerifiedIrV2 | `crates/utiny-backend/src/spi.rs:82-84`；`pipeline.rs:18`；`codegen.rs:26`；`llvm_ir.rs:8`；`c11/mod.rs:9` |
| 冻结/兼容承诺 | `docs/design/12-c11-go-type-system-and-capabilities.md:10-13,23-53,59`；`docs/design/10-type-system-extension.md:11-19,37`；`docs/specs/SPEC-TYPE-002.md:15,139`；`docs/design/adr/ADR-005-type-table-and-ir-v2.md:41`；`docs/design/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md:20,120` |
| DAG 依赖 | `docs/design/adr-018-work-dag.md:25-26,53,58-59,75` |
| 0.1 测试锁定（profile） | `tests/` 中 `c0-safe/0.1` 34 行、`go0/0.1` 27 行（代表：`tests/artifact.rs:31,37,46,71,76,114,118,132,191,233,250`；`tests/v04_frontend_recovery.rs:79,224,229,232,248,892,895`；`tests/incremental_parity.rs:13,192,261,304,370`；`tests/go0.rs:64,75,85,110`） |
| 0.1 测试锁定（target） | `tests/` 中 `utiny-vm32-v1` 49 行（代表：`tests/c0.rs:61,124,140,152,161,179,194,203,213,228,249,266,272,292,317,326,405,461,618,632`；`tests/go0.rs:65,111,154,685`；`tests/artifact.rs:12,35`；`tests/ir_vm.rs:10`） |
| 0.1 诊断码锁定 | `tests/` 中 `E-C0-*`/`E-GO0-*` 84 行（代表：`tests/v04_diagnostics_unit.rs:264-275,295-305`；`tests/c0.rs:142,154,195,214,229,250,273,281-285,311-313,327,407,443-457,518,675`；`tests/go0.rs:142,157,174,191,204,224,236,297,313,325,356,366,376,392,443,470,551,560,607,620,645,787,796,815,842`） |
| SPI 迁移测试 | `tests/v04_frontend_recovery.rs:219-291`（V1 247-249、283-285；I32(7) 250-254；Unit 286-290） |
| 0.1 端到端 | `tests/c0.rs:97-104`（V1、`utiny.ir.v1`、language_result 6）；`tests/go0.rs:105-113` |
| 增量 parity | `tests/incremental_parity.rs:11-20`；`tests/m6_parity_compat.rs:164-166` |
| v1 VM 测试 | `tests/ir_vm.rs:8-40` |

> 计数说明：34/27/49/84 均为 `tests/` 下 ripgrep 的**命中行数**，不是去重后的测试函数数；用于说明断言面积，不作为精确测试数。

**复现命令（只读）**：

```bash
rg -n 'c0-safe/0\.1' tests | wc -l   # 34
rg -n 'go0/0\.1' tests | wc -l      # 27
rg -n 'utiny-vm32-v1' tests | wc -l  # 49
rg -n 'E-C0-|E-GO0-' tests | wc -l   # 84
rg -n 'from_v1|v1_to_v2|lower_v1|ProgramIrV2::from|impl From<ProgramIr' crates  # 0
```

本报告未运行 `cargo build/test`：task-3 是只读分析，且写域禁止改源码；上述计数来自静态检索。最终落地前应在 P1/P2 用 `cargo test --locked --workspace --all-targets` 闭环。

---

## 7. 明确结论：是否建议迁移

**建议迁移：是。**

但必须同时满足以下四个条件，否则不应放行：

1. **并存，不原地改**：新增 `c0-safe/0.2`、`go0/0.2`（target `utiny-vm64-v2`、`IrVersion::V2`），0.1 profile、`utiny.ir.v1`、`utiny-vm32-v1` 与 VM v1 dispatcher **永久保留**。
2. **新写 V1→V2 lowering**：不能把 `c11/0.2`/`go1/0.2` 加个“子集开关”当替代；lifter 必须覆盖 §2.2 的全部指令，并显式处理 `SourceSpan` 与 `ConstInt` 位编码。
3. **先解缓存与原子切换**：优先逐函数 lift + `BodyCacheV2`；若用整程序后置 pass，必须先加过渡 `CompilationMode`（同时提供 `body_cache_v1`/`body_cache_v2`），否则增量复用与 parity 会退化。descriptor/compilation_mode/返回变体/profile 注册必须同一次变更内切换。
4. **保住运行语义**：新 profile 的 `max_frames` 固定 256（或等价 pin），C0 checked / Go0 wrapping 不变，诊断码与首错顺序不变；0.1 测试全部不改。

**反对项（明确否决）**：

- ❌ 把 `c0-safe/0.1`、`go0/0.1` 原地改为 V2/vm64（违反“永久冻结”，重写 34+27 处 profile 断言、49 行 vm32、84 行诊断码断言）。
- ❌ 用 `c11/0.2` 或 `go1/0.2` 加“受限 profile 子集”替代 C0/Go0 前端（没有 subset 机制；语法/语义/诊断均不同）。
- ❌ 删除/绕过 v1 VM 或 `CompiledProgram::V1` 分支（0.1 产物与测试仍依赖）。

**若组织的要求是“0.1 行为与产物零回归”**（当前文档已这样承诺），那么 P0.4 的结论应表述为：**迁移可行，但只能以新增 0.2 并存的方式落地；不支持原地迁移**。这可以直接作为 P2.2（LIR 类型/指令扩展）的前置输入（`docs/design/adr-018-work-dag.md:58-59`）。

**置信度**：指令/类型映射为高（逐条对照）；缓存集成与 mode/kind 切换为中高（代码路径已核对，但未运行测试）；工作量数值不做估计。

### UNKNOWN（证据不足，需实现时确认）

1. `ConstInt{bits: u64}` 对负 i32 的编码/解码约定：v2 verifier 只校验 `ty`（`block_constants.rs:19-21`），未逐行确认 VM 读取方式。
2. v2 verifier 对局部槽初始化/槽位声明的完整约束（v1 侧有 `MAX_LOCAL_SLOTS=1024` 与 `slot_words` 校验；v2 侧未逐条读）。
3. `SourceSpan` 的规范化取值（lowering 为无 span 的 v1 指令合成 span 时，取函数入口/零长度/其他）未在现有代码中找到统一约定。
4. 若“受限 profile 子集”被定义为给 V2 前端新增 subset 参数，其工作量与可行性未评估（本报告只论证它不是“复用”，而是“重写前端”）。
