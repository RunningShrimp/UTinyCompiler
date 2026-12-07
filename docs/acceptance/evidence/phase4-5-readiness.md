# Phase 4/5 就绪度与最小垂直切口（P0.8）

> 任务：task-5 · phase45-scout ｜ 日期：2026-12-07 ｜ 性质：**只读分析**（本轮唯一写入即本文件）
> 仓库：`/Users/rs/Desktop/project/UTinyCompiler` ｜ HEAD：`b9b9546` ｜ 当前分支：`refactor/driver-process-launcher`
> 结论依据：本轮 `grep`/`sed`/`wc` 只读取证（命令见 §9）。**未运行任何 cargo 测试/构建**，因此本文件不包含新代码的红态/绿态证据；§2–§6 的"可执行第一步"是待执行的提案。

## 0. 采样环境与证据边界

- 共享工作树，采样时存在他人未提交改动：`M crates/utiny-cli/src/command_line.rs`、`M crates/utiny-cli/tests/compiler_cli.rs`、`M tests/crate_file_oversize/mod.rs`；未跟踪 `.deja/`、`docs/design/adr-018-work-dag.md`、`docs/specs/SPEC-ABI-001-utiny-abi-v1.md`、`tests/phase2_exit_matrix.rs`。
- 因此：`command_line.rs` 的行号引用以 **HEAD b9b9546 + 当前工作树** 为准，若其他代理继续改该文件，行号可能漂移；语义结论（USAGE 未列 `--miri`/`--explore-concurrency`/`--target`）在采样时刻成立。
- 本机工具链：`rustc 1.99.1 (58cf8f9c3 2026-10-13)`，`clang` 位于 `/usr/bin/clang`，**`wasm-ld` 不存在**（`command -v wasm-ld` 无输出）。
- 架构判定基准：`docs/design/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md`（下称 ADR-018）、`docs/acceptance/adr-018-compliance-audit-2026-12-06.md`（下称审计）、`docs/design/04-architecture-overview.md`、`docs/design/adr-018-work-dag.md`（未跟踪，DAG 编号 P4.1/P5.1 等取自该文件）。
- 依赖方向（`docs/design/04-architecture-overview.md:30`）：`utiny-cli → utiny-driver → {utiny-frontends, utiny-backend, utiny-lir, utiny-query} → utiny-ir → utiny-core`；`:45` 明确 `utiny-query` 角色。新增 crate 不得反向依赖 driver/backend。

## 1. 总览

| # | 项 | DAG 节点 | 现状 | 最小垂直切片规模（估） | 名义前置 | 建议排位 |
|---|---|---|---|---|---|---|
| 1 | utiny-query 红绿查询引擎 | P4.1 | ❌ 无 crate；现有为 digest 键记忆化 + 手写 Early Cutoff | 1 新成员 + ~5 文件/≤600 行 + 4 条集成测试 | P0.8 | **R1** |
| 2 | utiny-frontends/common | P4.2 | ❌ 无 common 模块；scope/recovery/CFG/单态化四层各自为政 | 单语言试点 ~3 文件/≤600 行含测试 | P0.8 | R4 |
| 3 | `utiny check --miri` | P5.1 | ❌ CLI 无入口；VM 已有 UAF/双释放/越界/悬垂检查 | ~250 行（CLI 2 文件 + 测试） | P2.1（可绕开，见 §4.5） | **R2** |
| 4 | `--explore-concurrency` 有界 DPOR | P5.2 | ❌ 调度固定 FIFO；无 trace；无可重放证据格式 | trace+重放 ~500 行；真 DPOR 另计 | P4.1 | R6 |
| 5 | wasm32 / 直接 .o 输入 | P5.3 / P5.4 | ❌ 目标白名单只放行 vm32/vm64；无外部 .o 入参 | 5a .o ~120 行；5b wasm 受 wasm-ld 阻塞 | P2.3 / P0.8 | R3 / R5 |
| 6 | 依赖顺序与风险 | — | 见 §7 | — | — | — |

审计现状与之互证：Phase 4 ❌、Phase 5 ❌（`docs/acceptance/adr-018-compliance-audit-2026-12-06.md:24`、`:25`）；审计 `:36` 指出 Phase 2 未出口（LIR 仅 C 族标量、12 profile 未统一），`:91` 建议顺序为 Phase 2 exit → LIR 类型 → ABI → Phase 4/5 → 平台矩阵。

---

## 2. P4.1 utiny-query：红绿查询引擎

### 2.1 现状证据

**（a）crate 不存在。** `Cargo.toml:9-26` 的 `members` 列表无 `utiny-query`；`Cargo.toml:53` 的 `workspace.dependencies` 亦无。

**（b）现有增量是"键-摘要记忆化"，不是查询图。** 逐项映射：

| 现有机制 | 位置 | 实际行为 | 与查询图的关系 |
|---|---|---|---|
| 模块级 v3 缓存 | `crates/utiny-driver/src/cache/trim_disk_fn.rs:37-59`（键 `utiny.mod.v3`） | 同键命中直接复用 `ModuleArtifact`（`:61-125` 解码后 `decode_and_verify`） | 等价于 module 查询的 value；**无依赖边、无颜色** |
| 接口记录 | `trim_disk_fn.rs:127-197`（`utiny.iface.v3`）+ `default_max_cache_bytes.rs:43-49` | 记录 `{module_id, source_digest, interface_digest, digest}` | 可作 signature 级查询的输入，但未独立建模 |
| 函数体缓存 | `trim_disk_fn.rs:199-265`（`utiny.body.v3`）、`cache/body_access.rs:63-195` | 按 `BodyKey` 复用 body 分析，最多保留 2 代基线（`body_access.rs:90-119`） | 等价于 body 查询；**无失效传播** |
| Early Cutoff | `crates/utiny-driver/src/parallel/wave.rs:113-152` | `prev.source_digest != out.source_digest && prev.interface_digest == out.interface_digest` → `early_cutoffs += 1`、reason `early_cutoff_recompiled` | **红绿传播的手写特例**：接口未变即下游全绿 |
| 调度 | `crates/utiny-driver/src/parallel/compile.rs:35-108` | `extract_dependencies` → 单元调度（PerFile/PerModule）→ `run_waves`（rayon）→ 规范排序 | 查询图拓扑的外在形式，但依赖是显式传递的 |
| 前端自报键 | `crates/utiny-frontend-spi/src/spi.rs:139-150` `prepare_unit_key(&ws, &ModuleSnapshot, &BTreeMap<String,String> dep_interfaces)` | driver 把 `dep_interfaces` 手工喂给前端算 key（调用点 `crates/utiny-driver/src/parallel/unit.rs:50-134`） | 查询键的注入点；**依赖信息由 driver 外部提供** |

支撑数据结构：`Cache`（`cache/default_max_cache_bytes.rs:18-27`，`modules_v3: BTreeMap<String,(VerifiedModuleIrV2,Vec<Diagnostic>)>`、`ifaces_v3: BTreeMap<String,InterfaceRecord>`）、`CacheAccess`（`cache/cache_access.rs:3-24` 进程级 `AtomicU64` 代数；键材料 `:81-109` 含 `BUILD_ID`/`DATA_MODEL_VERSION`/`TYPE_RULES_VERSION`/`NUMERIC_SEMANTICS_VERSION`/profile/target/文件摘要）；`CacheMode`（`default_max_cache_bytes.rs:11-16`）；配额（`:3-9`：512MiB / 单条 32MiB / 总量 64MiB；`trim_v3_disk_fn.rs:3-38` 按 mtime+name 裁到 90%）。

**（c）等价性基线已存在**：`tests/incremental_parity.rs`（414 行）`test_inc_01`–`test_inc_05`（增量 vs `--full` 字节等价、body 命中序列、失败不发布基线、磁盘跨会话、损坏恢复）；`tests/v03_m5_parallel_incremental.rs`（378 行）jobs 1/2/4/8 产物字节一致、冷/暖命中、叶子编辑 3 命中/1 未命中且 `early_cutoffs>=1`、v3 截断后恢复、4KiB 配额有界。

**（d）审计定性**：`docs/acceptance/adr-018-compliance-audit-2026-12-06.md:24` 明确"现有增量是模块级 cache，不是红绿查询引擎"。

### 2.2 缺口

1. 无 crate / workspace 成员（`Cargo.toml:9-26`）。
2. 无查询数据结构：`Cache` 只有"键 → 值"映射，缺 `QueryId`、依赖边、`revision`、颜色（`default_max_cache_bytes.rs:18-27`）。
3. 无动态依赖捕获：依赖集由 `prepare_unit_key` 的参数手工传入（`spi.rs:139-150`），非查询执行时记录。
4. 无红/绿状态机：命中/未命中是布尔，无 `red → green` 验证循环，无 `validate_changed` 入口。
5. 无 signature 级独立查询：`unit_granularity` 仅 `PerModule`（`spi.rs:133-135`），"只解析签名"模式不存在。
6. 无公开 API：`crates/utiny-driver/src/cache.rs` 34 行仅 re-export，消费方在 driver 内部。
7. 无查询级测试（无 `tests/*query*`）。

### 2.3 最小垂直切片（P4.1a：内存红绿图，不碰磁盘格式、不碰前端）

**新成员** `crates/utiny-query`（只依赖 `utiny-core` 的 `Diagnostic`/span，禁止依赖 driver/ir）：

- `Cargo.toml`：`utiny-core.workspace = true` + dev 测试；不引新第三方。
- `src/lib.rs`（≤60 行）：`pub use key::{QueryKey, QueryKind}; pub use graph::{QueryDb, QueryId, QueryStats}; pub use color::Color;`
- `src/key.rs`：`QueryKind { Lex, Module, Interface, Body, Lir }`（先只实现 Module/Interface/Body，其余占位）；`QueryKey { kind, digest: String }`，`Ord` 以便 `BTreeMap`。
- `src/graph.rs`：`QueryId(u32)`；`QueryNode { key, deps: Vec<QueryId>, revision: u64, color: Color }`；`QueryDb { nodes: Vec<QueryNode>, by_key: BTreeMap<QueryKey, QueryId> }`；API：

```rust
pub fn intern(&mut self, key: QueryKey) -> QueryId;
pub fn record_deps(&mut self, id: QueryId, deps: &[QueryId]) -> Result<(), Box<Diagnostic>>; // 环 → E-QUERY-CYCLE
pub fn mark_changed(&mut self, keys: &[QueryKey]) -> usize;      // 递归标红，返回变红数
pub fn green(&self, id: QueryId) -> bool;
pub fn stats(&self) -> QueryStats;                                // {total, green, red}
```

- `src/color.rs`：`Color { Unknown, Red, Green }`；`mark_changed` 沿反向边传播，`recompute_ok(id)` 置绿并 `revision += 1`。
- `tests/query_rg.rs`（集成测试，4 条）：① 叶子变更只染红祖先，兄弟保持绿；② 无关变更 `stats().red == 0`；③ 依赖环返回 `E-QUERY-CYCLE`；④ 同 `QueryKey` 二次 intern 返回同一 `QueryId`。

**P4.1b（另一切片，不在本次范围）**：driver 侧适配层——`parallel/wave.rs:113-152` 的 Early Cutoff 判定改为查询颜色查询，磁盘 v3 格式不变（`QueryDb` 每次会话从磁盘命中重建）。这样 `incremental_parity` / `v03_m5_parallel_incremental` 两套既有字节等价测试直接充当回归门。

### 2.4 可执行第一步

```bash
# 先红：新增 crates/utiny-query 与 tests/query_rg.rs（4 条测试），在 Cargo.toml:9-26 加入成员
cargo test --locked --workspace --test query_rg
```

红态预期：`error: no test target named query_rg`（成员未加）→ 加成员后断言失败；绿态：4 条全过。随后必须重跑 `cargo test --locked --workspace --all-targets` 与 `cargo clippy --locked --workspace --all-targets -- -D warnings`（R2/R7）。

### 2.5 依赖与风险

- **R5**：新增成员本身不改 `Cargo.lock`（若无依赖新增）；一旦改动清单/锁文件，须走 `docs/INSTANCE.md` 人工批准记录（`AGENTS.md` R5）。
- **覆盖率门**：workspace 行覆盖 ≥80%（`AGENTS.md` 命令区）。新 crate 若进默认 members，其行覆盖会被计入测量；4 条集成测试只覆盖公开路径，需补 `src` 单测，或在首个切片就按 ≥80% 设计。
- **300 行约束**：`tests/crate_file_oversize/mod.rs` 对新文件生效，每个 `src/*.rs` ≤300 行。
- **语义重复**：P4.1b 完成后，`wave.rs` 的 `early_cutoffs` 计数与查询颜色会并存一段时间；必须在 ADR 中写明"谁是唯一判定者"，否则出现双份失效逻辑。
- 不可反向依赖 `utiny-driver`/`utiny-backend`（`docs/design/04-architecture-overview.md:30`）。

---

## 3. P4.2 utiny-frontends/common：共享层抽取

### 3.1 现状证据

- `crates/utiny-frontends/src` 总计 145 行：`lib.rs` 18 行（12 个前端 re-export + SPI，`:7-18`）、`stdlib.rs` 5 行、`registry.rs` 122 行（`FrontendRegistry::builtin` `registry.rs:93-117` 注册 12 profile）。**无 `common` 模块**，`lib.rs:17-18` 仅 `pub mod registry; pub mod stdlib;`。
- 前端体量（`wc -l` 汇总，按 crate 目录）：C 95 文件/15,601 行；Go 132/22,481；C++ 147/27,516；Python 109/18,814；Rust 153/30,763；MiniLang 41/5,397。
- 重复度只读扫描（`grep` 计数，仅作信号，不构成精确去重结论）：`struct *Scope|SymbolTable|Binding|resolve_symbol|lookup_symbol|declare_symbol` → C 0、Go 0、C++ 0、Python 2、Rust 1、MiniLang 0；`recover` → C 72、Go 89、C++ 17、Python 13、Rust 26、MiniLang 34；`monomorph|instantiate_template|instantiate_generic` → C 0、Go 13、C++ 8、Python 0、Rust 3、MiniLang 0；`struct *Cfg|ControlFlowGraph|BasicBlockV2` → **全部 0**。

### 3.2 四层共享层的现状与缺口

| 共享层 | 现状 | 缺口（最小契约） |
|---|---|---|
| **scope 表** | 无共享类型；各前端自建 AST 绑定（Python/Rust 各 1-2 处疑似符号结构） | `ScopeId` + 泛型 `ScopeTable<K>` + 声明/查找/遮蔽 + 重复声明诊断；先一家接入 |
| **错误恢复** | 每前端独立 recover 循环（C 72 / Go 89 处命中） | `RecoverySet`（同步 token 集合 + 最大跳过数 + 恢复计数），共享"何时放弃"的判定，**不共享语法** |
| **CFG/dataflow** | 前端层无 CFG；IR 有 `BlockIrV2`（`crates/utiny-ir/src/v2/inst.rs:185`，`FunctionIrV2` `:176`，`ProgramIrV2` `:154`） | 建议 dataflow 建在 **IR/LIR 之上**，而非前端：前端只产块，公共 pass 消费 `BlockIrV2`；避免 6 份 CFG 构造 |
| **单态化** | Go 13 / C++ 8 / Rust 3 处各自实例化 | 共享 worklist + 去重键 + 递归上限 + 实例化缓存；先抽"键与上限"契约，再抽流程 |

### 3.3 最小垂直切片（P4.2a：只抽 scope，一家试点）

**不改 12 个前端，只做"可接入 + 一家接入 + 契约测试"：**

- `crates/utiny-frontends/src/common/mod.rs`（≤40 行）、`common/scope.rs`（≤300 行）：

```rust
pub struct ScopeId(pub u32);
pub struct BindingId(pub u32);
pub enum BindingKind { Local, Param, Type, Function, Module }
pub struct Binding<K> { pub id: BindingId, pub name: K, pub kind: BindingKind, pub span: SourceSpan }
pub struct ScopeTable<K: Ord + Clone> { frames: Vec<ScopeFrame<K>> }
impl<K: Ord + Clone> ScopeTable<K> {
    pub fn push_scope(&mut self) -> ScopeId;
    pub fn pop_scope(&mut self) -> Option<ScopeId>;
    pub fn declare(&mut self, name: K, kind: BindingKind, span: SourceSpan) -> Result<BindingId, Box<Diagnostic>>; // E-SCOPE-REDECLARE
    pub fn lookup(&self, name: &K) -> Option<&Binding<K>>;                                       // 由内向外
    pub fn lookup_current(&self, name: &K) -> Option<&Binding<K>>;
}
```

- 试点语言选 **MiniLang**（41 文件/5,397 行，最小、独立 crate），仅替换其声明/查找路径，**诊断 code 与文案保持不变**。
- `tests/frontend_common_scope.rs`：① 遮蔽（内层同名可见）；② 重复声明诊断 code 与改造前一致；③ 出作用域后不可见；④ `cargo test --locked --workspace --test frontend_spi_contract` 仍绿（R8 回归门）。
- **明确不做**：不抽 CFG（应下沉到 IR pass）、不抽 monomorph（跨语言语义差异最大）、不动 parser 的错误恢复（第二阶段）。

### 3.4 可执行第一步

```bash
cargo test --locked --workspace --test frontend_common_scope
cargo test --locked --workspace --test frontend_spi_contract   # R8 回归门
```

### 3.5 依赖与风险

- 依赖 P0.8（本报告）即可开工，但**不属于可先做的项**：收益要等第二、三家语言接入才显现，而每接一家都要回归该语言全部快照测试（6 个前端合计 12 万行，回归面最大）。
- 300 行/文件约束（T11/T12 刚落地）：`common` 每个文件必须 ≤300 行，且 `tests/crate_file_oversize` 会自动抓超限。
- 风险：抽抽象时容易把"语言语义"塞进公共层（如 C 的 typedef 命名空间 vs Rust 的类型/值双命名空间）；最小切片必须先证明"同一 `ScopeTable` API 能表达两种命名空间"（用 `Namespace` 参数或双表），否则会在 P4.2b 返工。

---

## 4. P5.1 `utiny check --miri`

### 4.1 现状：CLI 完全无入口

- `crates/utiny-cli/src/command_line.rs:2-16` 的 USAGE 只列 `check`/`build`/`run`/`graph`/`--explain`/`--help`/`--version`；`dispatch` 的命令 match 无 `--miri`、无 `--explore-concurrency`、无 `--target`。
- `cmd_check`（`crates/utiny-cli/src/check_build.rs:105-148`）：`split_common_flags(args, "check")` 只放行 `--manifest`/`--root`/`--compile-commands`（`:112`），随后 `resolve_cli_project` → `compiler_session` → `session.check(&input)` → 仅渲染诊断；**从不执行程序**，无 entry 选择、无 VM 预算。
- `Session::check`（`crates/utiny-driver/src/session.rs:120`）与 `check_with_mode`（`:124-174`）只做 `analyze_workspace_bag`；`Session::build`（`:177`）才返回可执行 `BuildOutcome`。
- 但执行侧已就绪：`BuildOutcome { snapshot_id, artifact_format, target, program: CompiledProgram, warnings, sources, reuse }`（`crates/utiny-driver/src/outcomes.rs:173-181`）；`CompiledProgram::execute_v2_function`（`outcomes.rs:116`）/ `execute_entry`（`:86`）；VM 入口 `execute_v2_function(program, name, args, limits)`（`crates/utiny-ir/src/v2/vm/entry.rs:26`，未知函数 `E-VM-FUNCTION`，参数不匹配 `E-VM-ARGUMENTS`）；预算 `RunLimitsV2` 六项（`crates/utiny-ir/src/v2/vm/limits.rs:12-19`，默认 `max_steps=1_000_000` `:22-32`）。

### 4.2 UB 检查范围：已有 vs 缺口

VM 已有确定性内存模型：`Allocation { alloc_id, generation, kind, size, align, alive, bytes, provenance, ... }`（`crates/utiny-ir/src/v2/memory/allocation.rs:21-34`）；`alloc` 分配时 `bytes: vec![0; size]`（`memory/lifecycle.rs:36-55`）；`free`（`:61-92`）；检查器 `check_live`（`memory/access.rs:8-34`）、`check_access`（`:36-94`）、`ptr_add`（`:96-128`，允许 one-past-end）、`ptr_diff_bytes`（`:130-157`）。

| UB 类别 | 现状 | 错误码 | 缺口 |
|---|---|---|---|
| alloc → free → use（UAF） | ✅ 有 `alloc_id+generation+alive` 校验 | `E-VM-DANGLING-PTR`（`access.rs:8-34`） | 诊断只报"使用点"，**无 alloc→free→use 事件链** |
| 双重释放 / 非法释放 | ✅ `!alive` / 代数不符 / 非 Heap / 非零偏移均拒绝 | `E-VM-DOUBLE-FREE`（`lifecycle.rs:61-92`） | 已覆盖 Heap；栈/RC 等误 free 也报，语义可接受 |
| 越界 | ✅ 负偏移、`end > size`、size 溢出；允许 one-past-end | `E-VM-PTR-BOUNDS`（`access.rs:36-94`） | 仅对已建模指针；聚合内偏移依赖 `FieldPtr` 建模完整性 |
| 悬垂（生命周期结束） | ✅ generation 不匹配即报 | `E-VM-DANGLING-PTR` | **跨函数逃逸未建模** |
| 空指针 / 只读写 / 对齐 | ✅ | `E-VM-NULL-DEREF`、`E-VM-CONST-WRITE`、`E-VM-PTR-ALIGN` | 无 |
| 伪造指针 / 跨分配运算 | ✅ provenance 校验 | `E-VM-PTR-PROVENANCE`（`access.rs:130-157`） | 无 |
| **未初始化读** | ❌ 零初始化（`lifecycle.rs:47`），无 init 位图 | 无 | **缺**；需 init 位图 + 新码（如 `E-VM-UNINIT-READ`） |
| **泄漏** | ❌ 无退出时存活统计 | 无 | **缺**；可在 `run_function_v2` 结束处统计存活 Heap 分配 |
| **数据竞争** | — 协程是单线程协作式调度（`vm/state.rs:72-85` 只做队列切换） | 无 | **明确不在范围**（无并行内存模型）；须在文档写明 |

另：脏读/类型混淆由 IR 验证器兜底（`verify_ir_v2`），不属 VM 运行时 UB 检查范围。

### 4.3 最小垂直切片（P5.1a：CLI 接线 + 生命周期子集，纯 VM、零 clang）

**改动面仅 2 个文件 + 1 个测试：**

1. `crates/utiny-cli/src/command_line.rs`：USAGE 增 `check --miri [--entry NAME] [--miri-steps N]`；`cmd_check` 分支读取该 flag（或新 `cmd_check_miri`），语义为"静态检查通过后执行 VM"。
2. `crates/utiny-cli/src/check_build.rs`：新增 `run_miri(&self, input)`：
   - 先 `session.check(&input)`；有 error 诊断 → 正常渲染，**不执行**（与 check 一致，exit 1）。
   - 否则 `session.build(&input)`；`CompiledProgram::V2(verified)` 才执行，`V1` 返回明确诊断 `E-MIRI-UNSUPPORTED-V1`（不静默跳过）。
   - entry：`--entry` 优先；缺省取 `frontend.entry_symbol()`（`crates/utiny-frontend-spi/src/spi.rs:167-169`）；找不到 → `E-VM-FUNCTION` 原样上抛。
   - 预算：`RunLimitsV2 { max_steps: N.unwrap_or(DEFAULT), ..Default::default() }`；fault 诊断经现有 renderer 输出（`short|human|json` 三形态沿用）。
   - exit code：0 无 fault；1 有 fault/诊断；2 内部错误（沿用 `cmd_check` 的 1/2 约定）。
3. `tests/miri_cli.rs`：① `--miri` 未实现时红态（unknown option）；实现后 UAF 用例 exit 1 且输出含 `E-VM-DANGLING-PTR`；② 正常程序 exit 0；③ 静态错误时**不执行**（用一个会 deadlock 但静态有错的程序，断言无 `E-VM-DEADLOCK`）；④ `--entry` 选函数生效。

**第一版范围声明（写入 `--help` 与证据文件）**：alloc/free/use、双释放、越界、悬垂、空指针、只读写、对齐、provenance；**不含**未初始化、泄漏、data race、跨语言 ABI 级 UB。测试样例来源：C11V2 前端确实发出 `HeapAllocAt`/`HeapFreeAt`（`crates/utiny-frontend-c/src/c11/body/parse_local_decl_with_attrs/declare_cell.rs:23`、`crates/utiny-frontend-c/src/c11/body/lower_expr/literal.rs:49`、`sync_c11_top_level_fn.rs:89-90`），Go/Rust 亦有（`crates/utiny-frontend-go/src/go1/body/emit_expr/literal.rs:82`、`crates/utiny-frontend-rust/src/lower/drop_val_glue_for.rs:60`）；**最小可触发 malloc/free 的 C11V2 源码样例尚未逐一验证（UNKNOWN，实现时以红态测试锁定）**。

### 4.4 可执行第一步

```bash
cargo test --locked --workspace --test miri_cli
```

红态：`error: unexpected argument '--miri' found` 或 `E-VM-DANGLING-PTR` 断言失败；绿态：4 条全过。随后重跑 `tests/compiler_cli`、`tests/compiler_oracle`、`tests/rustc_diagnostics_parity`、`tests/pure_compiler_cli_contract`（R3 规定的诊断回归门）。

### 4.5 与 DAG 的关系（本报告的关键判断）

DAG 标 P5.1 依赖 P2.1（LIR 类型扩展）。但**本切片走 `VerifiedIrV2` + VM，不经过 LIR lowering**，因此可在 Phase 2 出口前独立完成；代价是"只能检查前端已能表达的构造"（聚合/切片受 LIR 限制，见 `crates/utiny-lir/src/lower/types.rs:31` 的 `unsupported_type`）。建议在 DAG 中把本切片记为 **P5.1a（无 LIR 依赖）**，P5.1b（覆盖聚合/ABI 级）仍挂 P2.1。此为对 DAG 名义依赖的有意偏离，需 lead 确认后回写 DAG。

### 4.6 风险

- `check` 语义扩大（从"永不执行"到"可选执行"）：必须在 `--help` 与 SPEC 写明 opt-in；默认行为字节级不变（R4）。
- 无限循环风险：`max_steps` 默认 1e6 可能让大程序误报 `E-VM-BUDGET`；需 `--miri-steps` 与明确文案。
- 仅支持 `utiny-vm64-v2`（`check` 目前无 `--target`，见 `crates/utiny-core/src/project/project_input.rs:223-233` 白名单）；wasm/native 目标不在本切片。

---

## 5. P5.2 `--explore-concurrency`：有界 DPOR 与可重放死锁证据

### 5.1 现状证据

- 调度器是**固定策略**：`VmState::switch_to_ready`（`crates/utiny-ir/src/v2/vm/state.rs:72-85`）把当前协程放回 `ready: VecDeque` 并 FIFO 弹出，重置 `quantum_left = limits.quantum_steps`；`find_blocked_receiver`/`find_blocked_sender`（`vm/goroutine.rs:56-96`、`:98-138`）按 `wait_order` 最早者唤醒。**单一路径，无选择点枚举。**
- 死锁诊断已可读：`build_deadlock_diag`（`vm/goroutine.rs:233-256`）产 `E-VM-DEADLOCK`（"all goroutines are asleep - deadlock detected deterministically"）+ 每个阻塞协程的 `related` span；现有测试断言错误码（`tests/m5_chan_generics.rs:74-205` 的 `trap_deadlock`、`:194-196`；`:626-670` 的 `multi_deadlock`）。
- 但**没有机器可读 trace**：`RunLimitsV2`（`limits.rs:12-19`）无 trace 字段；`VmState`（`state.rs:7-26`）无事件日志；`VmExecResult`（`vm/entry.rs:5-9`）只有 values/stdout/stderr；无 CLI。
- 状态克隆不可行：`MemoryStore` 仅 `Debug`、非 `Clone`（`memory/store.rs:3-9`），`Allocation.bytes` 为 `Vec<u8>`，全量克隆成本随堆线性增长。

### 5.2 最小状态模型（建议 schema）

```json
{
  "schema": "utiny.deadlock.v1",
  "program_digest": "sha256:...",
  "limits": { "max_steps": 1000000, "quantum_steps": 64, "max_goroutines": 256 },
  "schedule": [ { "step": 0, "gid": 0, "action": "spawn", "arg": 1 },
                { "step": 12, "gid": 0, "action": "send", "chan": 3 },
                { "step": 13, "gid": 1, "action": "switch" } ],
  "blocked": [ { "gid": 0, "wait": "send", "chan": 3, "span": "a.ut:12:5" },
               { "gid": 1, "wait": "recv", "chan": 4, "span": "a.ut:20:9" } ],
  "ready": 0
}
```

- 选择点 = 每次 `switch_to_ready` 调用（ready 队列非空时）；有界 = 总选择点上限 `K`、每点分支上限 `B`、状态哈希去重（`(gid, 通道缓冲摘要, 栈顶 pc)` 组合）。
- 第一版**不做搜索**：先记录单次执行的调度决策并支持**逐决策重放**（同一程序 + 同一 trace → 同一死锁证据的字节级稳定）。DPOR 在第二版叠加：对 `ready` 队列枚举前 `B` 个分支，深度 `K`，命中死锁即停并产出证据。

### 5.3 最小垂直切片（P5.2a：trace 记录 + 重放，纯 VM）

- `crates/utiny-ir/src/v2/vm/trace.rs`（新，≤300 行）：`TraceStep`、`DeadlockEvidence`（serde 已属 workspace 依赖，不新增）、`TraceSink`。
- `vm/state.rs`：`switch_to_ready` 与 `wake_*` 处上报事件（仅在 trace 存在时记录，默认零开销分支）。
- `vm/entry.rs`：新增 `execute_v2_with_trace(program, limits, sink) -> (VmExecResult, Option<DeadlockEvidence>)`，**不改现有 4 个入口签名**。
- `crates/utiny-cli/src/check_build.rs` + `command_line.rs`：`check --explore-concurrency [--trace-out PATH]`；死锁时写 JSON 到 `<cache>/evidence/deadlock-<digest>.json` 并以 1 退出。
- `tests/concurrency_trace.rs`：① 同一 `trap_deadlock` 程序两次运行 evidence JSON 除时间戳外字节一致；② 重放 trace 得到同一死锁（`blocked` 集合与 span 相同）；③ 正常程序无 evidence、exit 0。

### 5.4 可执行第一步

```bash
cargo test --locked --workspace --test concurrency_trace
```

### 5.5 风险

- 依赖 P4.1（DAG）：DPOR 需要查询层表达"调度决策的因果依赖"；trace 可先做，但**真正的 DPOR 必须在 P4.1a 之后**。
- 与"确定性字节等价"目标的关系：trace/探索必须 opt-in，默认执行路径不引入随机与额外分配；`E-VM-DEADLOCK` 现有文案与 span 不得变化（m5 测试是回归门）。
- `MemoryStore` 不可 Clone → 状态去重若用"全状态哈希"，需要增量内存摘要；第一版建议只哈希"调度相关投影"（gid + 通道摘要 + pc），并标注该投影非完备（漏报可能 UNKNOWN）。

---

## 6. P5.3 wasm32 / P5.4 直接 `.o` 输入

### 6.1 现状证据

- **目标白名单只放行 VM 目标**：`crates/utiny-core/src/project/c0_profile.rs:25` `TARGET = "utiny-vm32-v1"`、`:27` `TARGET_VM64_V2 = "utiny-vm64-v2"`；`ProfileDescriptor.target`（`:45-48`）在 12 个 profile 上全部固定为这两个值（`:76`–`:174`）；`crates/utiny-core/src/project/project_input.rs:223-233` `validate_target` 仅接受二者，否则 `E-TARGET-UNSUPPORTED`；`:235-248` `validate_profile_target_pair` 还要求 `descriptor.target == target`（`E-TARGET-PROFILE-MISMATCH`）。调用点：`crates/utiny-core/src/workspace/capture_workspace_fn.rs:31`、`crates/utiny-core/src/workspace/manifest_loader.rs:77`、`project_input.rs:68`、`crates/utiny-driver/src/analyze.rs:45`。**结论：`--target wasm32-*` 在到达后端前就被拒绝，wasm 不是"后端加一条链路"能解决的。**
- **ToolchainDriver 不向 clang 传 target**：`ToolchainOptions { cc_override, linker_override, sysroot, target_triple_override }`（`crates/utiny-backend/src/driver.rs:18-24`）；`ToolchainDriver { cc_path, cc_version, target_triple, fingerprint, offline_only }`（`:31-37`），`discover`（`:53-76`）探测 clang→cc→override，`target_triple` 仅来自 override 或查询，缺省 `"unknown-unknown-unknown"`；`compile_ll_text_to_object`（`:104-169`）参数只有 `-x ir -c -O*`、`-g`、`-o -`，**无 `--target`**；`link_executable`（`:379-475`）`Command::new(&self.cc_path)` 直接链，无 `-target`。三者均 `env_clear()` 后设 `LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=0`（ADR-018:84-96 确定性要求）。
- **Codegen SPI 无 target 维度**：`CodegenOptions { debug, safety_checks, opt_level, sources }`（`crates/utiny-backend/src/spi.rs:14-23`）；`EmitKind`（`:48-62`）无 wasm 变体；`BackendRegistry` 只注册 `LlvmIrBackend` 与 `C11EmitBackend`（`registry.rs:92-103`）。
- **`.o` 只能出、不能入**：`stage_object`（`driver.rs:485-518`）把中间对象写 `<cache>/v4/obj/{tag}_{digest}.o`；`link_executable` 只链"自己产物 + 内嵌 runtime 归档"（`:379-475`）；`NativeBuildRequest`（`crates/utiny-driver/src/artifact_io/temp_sequence.rs:90-105`）无输入对象字段；`split_native_flags`（`crates/utiny-cli/src/run_commands.rs:5-96`）无 `--link-object`；`run` 路径（`crates/utiny-driver/src/artifact_io/publish_build_fn.rs:50`、`:87-118`）只接受 `.utir` 字节（`load_artifact`，上限 16MiB），**原生产物只出不进**。
- macOS 工具链限制：ADR-018:149 明确 macOS CLT 无 `opt/llc/lld/wasm-ld`；本机实测 `command -v wasm-ld` **无输出**，`/usr/bin/clang` 存在。

### 6.2 两个独立的最小垂直切片

**P5.4a：`--link-object`（建议先做，不碰 target 白名单）**

- 改动点（4 处，串成一条链）：
  1. `crates/utiny-cli/src/run_commands.rs:5-96`：`split_native_flags` 增 `--link-object PATH`（可多次），进 `NativeBuildRequest`。
  2. `crates/utiny-driver/src/artifact_io/temp_sequence.rs:90-105`：`NativeBuildRequest` 增 `link_objects: Vec<PathBuf>`（Default 为空，向后兼容）。
  3. `crates/utiny-backend/src/pipeline/native_build_options.rs:233-270`：`finish_toolchain_form` 把 `link_objects` 透传到 link 分支。
  4. `crates/utiny-backend/src/driver.rs:379-475`：`link_executable` 在自产对象后、runtime 归档前追加外部对象；路径不存在 → `E-NATIVE-LINK-INPUT-MISSING`（新码）。
- `tests/link_object_input.rs`：① 用 `/usr/bin/cc -c` 编一个含 `int utiny_external_fn(void)` 的 C 文件为 `.o`；② `--link-object ext.o` 构建调用该函数的程序；③ 断言链接成功且产物可执行/符号可见。测试属 native 模式（允许外部进程），须 `env_clear` 同款确定性环境。
- 第一步命令：`cargo test --locked --workspace --test link_object_input`。

**P5.3a：wasm32 对象发射（必须与 P5.3b 链接分离）**

- 关键设计判断：**wasm32 不能简单加白名单**——`validate_profile_target_pair`（`project_input.rs:235-248`）把 profile 的 `target` 字段与 project target 强绑定，且 12 个 profile 全固定为 vm32/vm64（`c0_profile.rs:76-174`）。两条路线：
  - 路线 A（推荐，最小）：把 wasm32 定义为 **native 发射目标覆盖**——`Manifest.target` 仍 `utiny-vm64-v2`，CLI `--target wasm32-unknown-unknown --backend llvm-ir --emit obj` 传入 `NativeBuildRequest.target_triple`（当前无此字段，需加）→ `ToolchainDriver` 在 `compile_ll_text_to_object` 增 `--target=<triple>`。不改 core 白名单、不改 profile。
  - 路线 B（重）：新增 wasm profile + 放宽 `validate_target`，触及 12 profile 的 target 断言与 4 个调用点，回归面大。
- wasm32 链接（P5.3b）：`wasm-ld` 发现（`which`/`cc -print-prog-name`）+ 缺失时 `E-NATIVE-WASM-LD-NOT-FOUND`（含安装提示）；本机 UNKNOWN（无 wasm-ld），只能验证"缺失诊断正确"。
- 第一步命令（本机可验证部分）：

```bash
command -v wasm-ld || echo NO_WASM_LD              # 预期本机 NO_WASM_LD
clang --target=wasm32 -c -x ir /dev/null -o /tmp/probe.o 2>&1 | head  # 探测 clang wasm 后端
cargo test --locked --workspace --test wasm32_object_emit
```

该测试在无 wasm32 支持/无 wasm-ld 时按 `#[ignore]` 或运行时 skip，并在证据中标注 UNKNOWN。

### 6.3 风险

- 触及 `utiny-core` 目标校验会连带 `capture_workspace_fn.rs:31`、`manifest_loader.rs:77`、`analyze.rs:45` 四个调用点与 12 profile 测试；路线 A 可完全绕开。
- `--link-object` 的外部对象破坏"字节级可复现"的前提（外部编译产物不受 `SOURCE_DATE_EPOCH` 约束）；须在 CLI 文档与 R4 说明中标注为 native 模式的可选输入，不参与离线确定性承诺。
- wasm 的确定性构建还受 clang 版本影响；ADR-018:149 已把 wasm-ld 列为环境限制，本机不可端到端验证（UNKNOWN）。

---

## 7. 依赖顺序、风险与建议

### 7.1 DAG 边（`docs/design/adr-018-work-dag.md`）

`P4.1 ← P0.8`、`P4.2 ← P0.8`、`P5.1 ← P2.1`、`P5.2 ← P4.1`、`P5.3 ← P2.3`、`P5.4 ← P0.8`；Batch A 为 P0.x，Batch D 为 P4.x/P5.x/V.x。每个节点须留红态证据（TDD）、绿态门禁、真实文件/测试/覆盖率数字与 task-ID 证据。

### 7.2 真实可开工条件（与名义前置的差距）

| 节点 | 名义前置 | 真实阻塞 | 现在能否开工 |
|---|---|---|---|
| P4.1a 查询图 | P0.8 | 无（纯新 crate，零行为改动） | ✅ 可 |
| P5.1a `--miri` | P2.1 | 名义依赖可绕开（走 VerifiedIrV2 VM，不经 LIR） | ✅ 可（覆盖范围受限，需声明） |
| P5.4a `.o` 输入 | P0.8 | 无（链接器已有 stage_object/ar 先例） | ✅ 可 |
| P4.2a scope | P0.8 | 无，但回归面最大 | ⚠️ 可但慢 |
| P5.3a wasm 发射 | P2.3 | 目标校验设计决策 + 本机无 wasm-ld 链接 | ⚠️ 仅对象发射可验 |
| P5.2a trace | P4.1 | trace 可先做，真 DPOR 需 P4.1 | ⚠️ 部分 |

### 7.3 建议顺序（本报告结论）

1. **P4.1a utiny-query 内存红绿图**（先做）——理由：这是唯一"全新增、零现有行为改动"的切片；不依赖 Phase 2 出口；为 P5.2 与 P4.1b 提供地基；4 条测试即可闭环；风险最低。代价是短期无用户可见产出，需以 P4.1b（接入 driver）作为第二个切片兑现价值。
2. **P5.1a `check --miri` 生命周期子集**（紧随）——理由：VM 侧的 UB 检查（UAF/双释放/越界/悬垂/对齐/只读写）**已经存在**（`access.rs:8-157`、`lifecycle.rs:61-92`、`allocation.rs:21-34`），缺的只是 CLI 入口与 entry 选择；`BuildOutcome.program` + `execute_v2_function`（`outcomes.rs:173-181`、`:116`）是现成通路；不依赖 clang、不经过 LIR，可在 Phase 2 前交付用户可见能力；且测试先例（`tests/common/mod.rs:221-260` 的 entry 选择模式、`tests/m5_chan_generics.rs` 的 TempProject）可直接复用。
3. P5.4a `.o` 输入：低成本、立即提升 native 可用性；排在 miri 之后是因为它扩大"字节可复现"的例外面，需先有文档口径。
4. P4.2a scope 试点：价值真实但回归面 12 万行前端，建议在 1–2 完成后再启动。
5. P5.3a wasm 对象发射：受 wasm-ld 缺失限制，只能交付"对象 + 缺失诊断"，端到端 UNKNOWN。
6. P5.2a trace / DPOR：trace 可并行做，但 DPOR 依赖 P4.1；且 `MemoryStore` 不可 Clone 是硬约束，需先定状态去重投影。

### 7.4 横切风险

| 风险 | 触发项 | 缓解 |
|---|---|---|
| R5 依赖审批（`Cargo.toml`/`Cargo.lock` 变更需人工批准） | P4.1 新成员；P5.2 serde 使用 | 新 crate 零第三方依赖；serde 复用 workspace 现有项，不新增 |
| 300 行/文件布局门（`tests/crate_file_oversize/mod.rs`） | 所有新文件 | 每个切片按 ≤300 行拆分，先跑布局测试 |
| 覆盖率 ≥80%（`cargo llvm-cov --workspace`） | P4.1 新成员 | 新 crate 的 `src` 单测与集成测试同批提交，避免拉低均值 |
| R4 字节等价（增量=全量、jobs=1） | P4.1b、P5.2 | 复用 `tests/incremental_parity.rs`、`tests/v03_m5_parallel_incremental.rs` 作回归门；探索/trace 一律 opt-in |
| R8 四道门 | P4.2 | 每接一家前端都跑 `frontend_spi_contract` + 该语言快照测试 |
| 共享工作树冲突 | 全部 | 本次只写 `docs/acceptance/evidence/phase4-5-readiness.md`；源码切片须按文件分域后再动 |
| 证据/决策混放 | 本文件 | 本文件是证据；目标/范围决策须进 `docs/INSTANCE.md` 或新 ADR，不写在这里 |

---

## 8. UNKNOWN 清单（R6 要求显式标注）

1. **Linux/CI 的 wasm-ld 可用性 UNKNOWN**（本机 macOS 实测缺失；ADR-018:149 仅说明 macOS CLT）。
2. **最小 C11V2 malloc/free 样例能否稳定触发 `E-VM-DANGLING-PTR` UNKNOWN**（前端确发 `HeapAllocAt/HeapFreeAt`，但具体源码样例未验证）。
3. **`utiny-query` 加入 members 是否改变 `Cargo.lock` UNKNOWN**（若零依赖应不变，需实测 `git diff --stat Cargo.lock`）。
4. **DPOR 状态空间上界与去重投影的漏报率 UNKNOWN**（无实测；建议先在 `trap_deadlock`/`multi_deadlock` 两个样例上度量）。
5. **Rust 1.85（项目下限）上的 CI 状态 UNKNOWN**；本机为 1.99.1，未验证 MSRV 构建。
6. **`--miri` 对 12 profile 的覆盖率 UNKNOWN**：V2 前端可走 VM，V1 前端（C0/Go0 等）需明确 `E-MIRI-UNSUPPORTED-V1` 还是另做适配。
7. **v3 磁盘格式能否承载 `revision` 字段 UNKNOWN**：当前 `ModuleArtifact`/`InterfaceRecord` 无 revision（`trim_disk_fn.rs:61-125`、`:127-197`）；P4.1b 若需持久化颜色，须先做格式演进决策。

## 9. 附录：本轮取证命令（全部只读）

```bash
git rev-parse --short HEAD; git branch --show-current; git status --short
sed -n '9,30p' Cargo.toml
sed -n '1,20p' crates/utiny-frontends/src/lib.rs
wc -l crates/utiny-driver/src/cache.rs crates/utiny-driver/src/cache/*.rs
grep -n 'members = [' Cargo.toml; grep -n 'workspace.dependencies' Cargo.toml
grep -n 'build_native_artifact|build_native_artifact_with_backend|finish_toolchain_form|discover_driver' crates/utiny-backend/src/pipeline/native_build_options.rs
grep -n 'compile_ll_text_to_object|stage_object|link_executable|link_shared|archive_staticlib|ensure_runtime_object' crates/utiny-backend/src/driver.rs
grep -n 'pub fn check(|check_with_mode|build(' crates/utiny-driver/src/session.rs
grep -n 'CompiledProgram|execute_v2_function|execute_entry|BuildOutcome' crates/utiny-driver/src/outcomes.rs
grep -n 'BlockIrV2|FunctionIrV2|ProgramIrV2|VerifiedIrV2' crates/utiny-ir/src/v2/inst.rs
sed -n '1,60p' crates/utiny-ir/src/v2/memory/lifecycle.rs
sed -n '1,70p' crates/utiny-ir/src/v2/vm/entry.rs
grep -rn 'HeapAllocAt|HeapFreeAt|AllocBytes|FreeBytes' crates/utiny-frontend-c crates/utiny-frontend-rust crates/utiny-frontend-go --include=*.rs
command -v wasm-ld; command -v clang; rustc --version
```

**未运行**：`cargo build/test/clippy/fmt/llvm-cov`、`scripts/self-check.sh`。本报告的全部结论是静态只读推断；§2–§6 的"可执行第一步"与红/绿态预期尚未执行。
