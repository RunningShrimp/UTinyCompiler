# UTinyCompiler 下一步优化方向与 AI 友好度演进路线图（2026-12-08）

> **评审基线**：仓库 `/Users/rs/Desktop/project/UTinyCompiler`（截至 2026-12-08 代码与文档快照）
> **参照基准**：`/Users/rs/Desktop/AI友好型开发框架特征.md`（五大核心特征与六大工程度量指标）
> **核心边界约束**：严格遵守 `AGENTS.md` 与 `docs/constitution.md`（C3 / C8.5 / R1–R8）——保持 UTinyCompiler 核心为**纯原生多语言编译器基础设施**，不将 Agent 编排信封（`request_id`、`action_plan`、`loop_delta` 等）污染进纯编译器诊断 JSON，不在未经人工批准前向核心 Cargo workspace 新增第三方依赖。

---

## 一、执行摘要与双重视角定位

UTinyCompiler 已发展为包含 **16 个内部 crate**、覆盖 **12 个内置语言 Profile**（C0/Go0、C11/Go1、C23/Go1.27、MiniLang、Python 3、C++20、Rust 2024）、具备原生后端（`llvm-ir` + `c11-emit` + DWARF + 模块化静态运行时）、SSA 中端（`utiny-lir` + `verify_lir_ssa` + 8 Pass）以及跨语言 ABI（`utiny.abi.v1` + C+++C 混编引擎）的高纪律性编译器工程。

对照《AI友好型开发框架特征.md》，UTinyCompiler 的下一步优化必须同时在**两个正交平面**推进：

1. **产品平面（作为 AI Agent 调用的编译器基础设施 / ACI & AX）**：在不破坏纯编译器定位的前提下，打通“语义级只读查询、低 Token 冗余的结构化输出、零幻觉机器文档（`llms.txt`）、行为与内存安全门禁（`--miri`）以及外部解耦薄壳 MCP”五大短板，使 UTinyCompiler 成为下游 AI Coding Agent 最高效的确定性编译与行为验证底座。
2. **仓库工程底座平面（作为由人类与多 Agent 协作迭代的代码库 / Repo Harness）**：项目已具备业界领先的 300 行文件棘轮规则、前端 9 crate 依赖白名单与极简 `AGENTS.md`（37 行），但当前存在 **CI 断裂步骤（残留 `--test harness`）、内环即时门禁缺失、核心上下文文档膨胀（`docs/INSTANCE.md` 超 100KB）、机械拆分导致文件名丧失语义、缺少可复现容器底座与量化度量指标**等高频摩擦点，亟需收敛以防止隐性退化。

---

## 二、截至 2026-12-08 的真实工程基线盘点

在制定路线图前，先基于实时代码与 2026-12-07/08 验收证据澄清项目现状，避免引用已过时的 12-02 或 12-06 阶段性审计结论：

| 架构阶段 / 能力域 | 截至 2026-12-08 真实状态 | 已核实证据 | 剩余核心缺口 |
| :--- | :--- | :--- | :--- |
| **Phase 1 · 原生后端基础设施** | 已落地 | `crates/utiny-backend/`、`llvm-ir` + DWARF + 模块化 `libutiny_rt_{core,go,poly}.a`；`LC_ALL=C`/`TZ=UTC`/`SOURCE_DATE_EPOCH=0` 字节级确定性；`native_m4_cli_target` 通过 | Linux x86_64/aarch64（U19）与 Rust 1.85 MSRV（U24）仍为 `UNKNOWN` |
| **Phase 2 · HIR→LIR 与 SSA 中端** | 骨架已打通，真出口未闭合 | `tests/phase2_exit_matrix.rs` 全部 12 个 profile 均无 `#[ignore]` 到达 `verify_lir_ssa`；`utiny-lir` 已扩展 slice/string/map/closure/tagged-enum/interface/chan/goroutine/select/defer/exception 与 v1→v2 lift bridge | `phase2_exit_matrix.rs` 仅测 3 行最小程序到 SSA 验证，尚未覆盖 12 profile 的 `PassManager → c11-emit/native` 与 `VM == Native -O0 == Native -O2` 非平凡三方差分；`c11-emit` 尚缺非标量/复合 LIR 类型与 `#line` 源级行映射 |
| **Phase 3 · `utiny.abi.v1` 与跨语言混编** | 主体已落地，剩两类混编 | `docs/specs/SPEC-ABI-001-utiny-abi-v1.md`、`adr-018-p31a`–`p31w`、`p32a`/`p32b`（Manifest v2、布局一致、小聚合体强制转换、符号碰撞/可见性、变参、`abi header`/`abi dump` CLI、C+++C 混编 `examples/abi-cpp-c`） | C+Go 与 Rust+C 混编因相关前端仍是 `WholeProject` 模式被 `E-ABI-MIXED-UNSUPPORTED` 拒绝；`TEST-ABI-EXPLAIN` 仍为 TODO |
| **Phase 4 · 红绿增量查询与前端共享层** | 未开始 | 仅有模块级 `.utmod` / `LexCache` / `BodyCache` 与 Early Cutoff；`docs/acceptance/evidence/phase4-5-readiness.md` 已给出最小切口 | 无 `crates/utiny-query` 红绿依赖图；无 `utiny-frontends/common`（作用域/错误恢复/CFG 在各前端重复实现） |
| **Phase 5 · Miri / DPOR / Wasm / 过程间分析** | 未开始 | VM 底层已具备 UAF、双释放、越界检测能力 | 缺 `utiny check --miri`（加未初始化读/泄漏检测）、`--explore-concurrency`（有界 DPOR）、`wasm32` / `wasm-ld`、直接 `.o` 输入、过程间指向与调用图分析 |
| **仓库 Agent Harness 与 CI 门禁** | 基础扎实但存在断裂与漂移 | `AGENTS.md`（37 行）+ `CLAUDE.md`（`@AGENTS.md`）；`tests/crate_file_layout.rs` 与 `tests/frontend_crate_layout.rs` 棘轮测试；`scripts/pretool-protect.py` | `.github/workflows/ci.yml:68-69` 残留已删除的 `--test harness`；`.claude/settings.json` 漏保 `Cargo.toml` 且无 `PostToolUse` 内环；`docs/INSTANCE.md` 超 100KB 且编号重复 |

---

## 三、对照《AI友好型开发框架特征.md》的五维差距诊断

### 维度 1：面向大模型认知特性的 Agent-计算机接口（ACI / AX）

**当前优势**：
- 提供 `short` / `human` / `json` 三种确定性诊断格式与 `--max-errors`（默认 64，上限 1024），避免输出无限膨胀。
- `DiagnosticSuggestion` 已包含精确字节偏移（`byte_start` / `byte_end`）、替换文本与 `applicability` 分级（`crates/utiny-core/src/diagnostic/default_max_diagnostics.rs:59-76` 已正确配置 `#[serde(rename_all = "snake_case")]`），并内置 Levenshtein 拼写纠错与 `--explain CODE`。
- `crates/utiny-cli/src/command_line.rs:3-29` 已补齐 `--target native`、`--target-triple`、`--backend`、`--emit` 等全部原生构建参数到 `USAGE`。

**已核实的差距与痛点**：
1. **JSON 模式静默丢失截断与级联抑制信号**：在 `crates/utiny-cli/src/render/tab_width.rs:15-31` 与 `:63-74` 中，`render_by_format` 分派到 `ErrorFormat::Json` 时直接调用 `render_json(diagnostics, sources)`，完全丢弃了 `suppressed_cascade_count` 与 `truncated_total`。当真实错误超过 `--max-errors` 或存在级联抑制时，以 JSON 消费诊断的 Agent 无法得知“列表不完整”，可能误判修复完成度。
2. **NDJSON 的 Token 经济学效率偏低**：`render_json` 对每条 JSON 对象无条件序列化完整的纯 ASCII 源码渲染字段 `rendered`（`crates/utiny-cli/src/render/tab_width.rs:66-68`），与同对象内的 `spans`、`message`、`help`、`note` 高度重复。对多错误场景，这会使单轮观察窗口的无效 Token 膨胀约 40%–60%，直接稀释模型注意力。
3. **非编译类失败破坏 JSON 输出契约**：在 `crates/utiny-cli/src/command_line.rs:38-60` 中，`Error::Usage` 与 `Error::Io` 始终向 stderr 输出纯文本和整段 `USAGE`，即使用户显式传入 `--error-format=json`，导致自动化脚本和 Agent 解析器发生 JSON 解析异常。
4. **CLI 自省能力与命令形态不一致**：
   - 缺少机器可读的能力自省命令（如 `utiny info --format json` 或 `utiny targets`），Agent 无法通过单次命令查询支持的 12 个 profile、`target-triple` 列表、后端枚举与 Schema 版本，只能靠猜或翻源码。
   - 参数形态不统一：`abi header` 的 `--out` 必填而 `abi dump` 的 `--out` 可选；`graph` 使用 `--format` 而其他命令使用 `--error-format`；`--explain` 是全局选项而非子命令；缺少子命令级 `--help`。
   - `SPEC-ABI-001` §10 标明 `TEST-ABI-EXPLAIN` 为 `TODO`，新增的 `E-ABI-*` 错误码尚未保证 100% `--explain` 覆盖。
   - `Diagnostic.expected` / `actual` 在内部为 `Option<Box<serde_json::Value>>`，而 `docs/detailed-design/api-contracts/diagnostic-json.schema.json:90-97` 严格限定为 `["string", "null"]`，存在前后端填充复杂 JSON 值时静默违反 Schema 的风险。

**具体优化方向**：
- **纯编译 JSON 契约补完**：在严格不引入 Agent 编排信封（保持 `additionalProperties: false` 与零编排字段）的前提下：
  - 新增 `--error-format=json-compact`（省略冗余的多行 ASCII `rendered` 字段，或允许按需切换），降低 Agent 消费大批量错误时的 Token 成本；
  - 在 JSON 模式下为 `truncated_total > 0` 或 `suppressed_cascade_count > 0` 输出一条标准的 `level: "note"` 纯编译诊断记录（如 `N-DIAG-TRUNCATED`），使 Agent 精确感知截断边界而无需破坏单条诊断对象 Schema；
  - 当命令行指定 `--error-format=json` 时，`Error::Usage` 与 `Error::Io` 同样输出结构化 JSON 错误行（稳定退出码 `2` / `1`）。
- **补齐零猜测自省接口**：新增 `utiny info --format json`（只读、零副作用），返回当前编译器版本、12 个内置 profile 及其编译模式（`ModularV2` / `WholeProject`）、支持的 `target-triple`、`backend`、`emit` 列表与 JSON Schema 版本；统一 `abi header` 与 `abi dump` 的 `--out` 行为（支持输出到 stdout），并兼容 `utiny explain CODE` 子命令写法。
- **收紧类型与解释覆盖**：将 `expected` / `actual` 在 `to_pure_json` 序列化出口强制规范化为 canonical string，并完成 `TEST-ABI-EXPLAIN` 使全部 `E-ABI-*` 达到 100% `--explain` 覆盖。

---

### 维度 2：确定性反馈闭环（内环 / 外环 / 元环与棘轮机制）

**当前优势**：
- `tests/crate_file_layout.rs` 与 `tests/frontend_crate_layout.rs` 已建立典范级**棘轮机制（Ratchet Pattern）**：300 行文件上限 + 仅允许收紧不允许放宽的豁免表 + 前端 9 crate 依赖白名单。
- 跨进程 Early Cutoff 缓存、波次并行 + 规范排序保证 `--jobs 1 == 2 == 4 == 8` 逐字节等价。

**已核实的差距与痛点**：
1. **外环 CI 存在明确失效步骤**：`.github/workflows/ci.yml:68-69` 仍包含 `cargo test --locked --workspace --test harness`，但 `tests/harness.rs` 已在纯编译器重构（C8.5）中被删除，导致 CI 流水线必然在此失败。同时，CI 未显式列出 R8 要求的四道纯编译器发布门（`pure_compiler_cli_contract`、`rustc_diagnostics_parity`、`frontend_spi_contract`）及新增的 `crate_file_layout`、`phase2_exit_matrix`、`abi_*` 关键门禁。
2. **内环（Inner Loop）几乎缺失，反馈延迟到全量构建**：
   - `.claude/settings.json` 仅在 `PreToolUse (Edit|Write)` 保护了 `.env` 和 `Cargo.lock`，**漏掉了 `Cargo.toml`**（与 `AGENTS.md` R5 要求脱节）。
   - 缺少针对 `Bash` 工具的 `PreToolUse` 分类拦截，无法机械阻断 `git reset --hard` / `git clean` / 绕过 `--locked` 或脚本直接覆写 `.rs` 文件。
   - 缺少 `PostToolUse` 秒级内环检查：Agent 编辑 `.rs` 文件后不会立刻收到 300 行超限、格式偏差或当前 crate 编译错误的即时反馈，违背参考文档第 2 节“将校验前置进编辑闭环，阻止坏编辑级联扩散”的核心规律。
3. **非前端核心 Crate 缺少依赖边界门禁**：`tests/frontend_crate_layout.rs:24-60` 锁死了前端 9 个 crate 的依赖图，但 `utiny-core`、`utiny-ir`、`utiny-lir`、`utiny-backend`、`utiny-driver`、`utiny-cli` 之间尚无等价的机器化依赖方向测试。
4. **`scripts/self-check.sh` 存在跨技术栈外部依赖与盲区**：纯 Rust 项目为校验单个 JSON Schema 文件依赖 `node` 运行时；且未校验 `.github/workflows/ci.yml` 中引用的 `--test` 目标是否真实存在、未检测仓库中残余的 `*.suggested.md` / `.mimosa/` / 过长 `INSTANCE.md`。
5. **行为级确定性门禁尚未释放**：参考文档第 2 节的 2026 年实证研究指出，AI Agent 处理类型错误的时间不足 1%，真正导致失败的是**行为逻辑、内存越界/生命周期与并发竞态缺陷**。UTinyCompiler 底层 VM 已具备 UAF、双释放与越界检查能力，但尚未通过 `utiny check --miri`（P5.1）和 `--explore-concurrency`（P5.2）暴露为确定性行为门禁。

**具体优化方向**：
- **立即修复外环 CI 门禁**：
  - 删除 `.github/workflows/ci.yml` 中已失效的 `--test harness` 步骤；
  - 显式对齐 R8 四道发布门（`compiler_oracle`、`pure_compiler_cli_contract`、`rustc_diagnostics_parity`、`frontend_spi_contract`）及布局/Phase 2/ABI 回归；
  - 增加 CI 矩阵维度：`ubuntu-latest`（x86_64）+ `macos-latest`（arm64）与 `Rust 1.85.0`（MSRV）+ 最新稳定版，把长期悬空的 U19 / U24 从 `UNKNOWN` 转为可核验绿态证据。
- **建设秒级内环（Inner Loop）Hooks**：
  - 扩展 `.claude/settings.json`：将 `Cargo.toml` 加入 `PreToolUse` 保护列表；新增 `Bash` 命令分类钩子（放行只读与 `--locked` 构建/测试命令，拦截破坏性 git 操作与非审批依赖修改）；
  - 增加轻量 `PostToolUse (Edit|Write)` 脚本：仅针对刚修改的 `.rs` 文件在 <1 秒内执行行数棘轮检查（>300 行且未在豁免表则立即报错提示拆分）与 `rustfmt --check`，并在受影响单个 crate 上触发快速 `cargo check -p <crate>`。
- **全工作区架构边界机器化**：将 `tests/crate_file_layout.rs` 扩展出 `TEST-LAYOUT-09`（全工作区 16 crate 严格分层依赖白名单）；将 `scripts/self-check.sh` 中的 Schema 断言迁入纯 Rust 集成测试，消除对 `node` 的隐式依赖，并增加 CI 测试目标存在性校验。
- **战略前移行为门禁（P5.1a）**：按 `docs/acceptance/evidence/phase4-5-readiness.md` 的最小切口，优先将已有 VM 内存安全检测封装为 `utiny check --miri`（补齐未初始化读与内存泄漏检测），让 UTinyCompiler 提前拥有超越普通类型检查器的行为级确定性验证壁垒。

---

### 维度 3：语义化代码智能与显式上下文工程

**当前优势**：
- `AGENTS.md` 严格控制在 **37 行**（远低于 100 行门禁与参考文档建议的 3,000 字符 / ~750 Tokens 窗口预算），`CLAUDE.md` 仅 2 行（`@AGENTS.md`），无双源指令漂移。
- `crates/utiny-frontend-spi/src/facts.rs` 与 `crates/utiny-driver/` 已在编译期构建并持久化了完整的 `AnalysisFacts`（声明 `Entity` 与引用 `Reference`）以及 `DependencyGraph`。

**已核实的差距与痛点**：
1. **产品侧“语义金矿沉睡”——未通过 CLI 暴露只读符号查询**：内部已经算好了 `AnalysisFacts` 与依赖图，但 `utiny-cli` 仅暴露了模块级的 `utiny graph`，没有暴露函数/类型/引用/变更影响面的只读语义查询接口。参考文档第 3 节指出，纯文本 grep 会让 LLM 陷入“结构盲”，而将符号级语义图谱直接暴露给 Agent 是新一代开发底座的核心差异化能力。提供只读 `utiny query` 属于标准编译器/语言前端能力，完全不违背纯编译器边界。
2. **仓库引导指向膨胀的历史账本，污染上下文窗口**：
   - `AGENTS.md:17`（R1）要求 Agent 每次开始实现前先查 `docs/INSTANCE.md`。但 `docs/INSTANCE.md` 已膨胀为 **44 个大节、960+ 行、超过 100KB** 的追加式日志（甚至存在重复章节编号 `十四`、`二十一`、`二十二`，且在 2026-12-07 之后停止同步），单次读取就会超出工具 64KB 截断上限，既浪费大量 Token 又难以定位当前唯一真值。
   - 仓库内残留大量过时/过程性噪音文件：`AGENTS.suggested.md`、`docs/INSTANCE.suggested.md`、`docs/tools-compat.suggested.md`、`docs/verification/validation-report.*.suggested.md`、`docs/temp.md`、`docs/acceptance/evidence/.mimosa/`，以及已于 2026-12-03 废弃却仍平铺在 `docs/specs/` 根目录的 `SPEC-HARNESS-001` / `SPEC-LOOP-001` / `SPEC-METRIC-001` / `SPEC-EVID-001`。Agent 检索关键词时极易读取到废弃协议并产生架构偏移。
3. **机械拆分引发的“过约束副作用”——文件名丧失语义局部性**：
   - 为满足 300 行硬规则，自动化脚本 `scripts/refactor/split_files.py` 以拆分块的第一个顶层常量/函数命名新文件，导致代码库中出现大量反直觉文件名：例如 `crates/utiny-cli/src/render/tab_width.rs` 实际承载全部 `ErrorFormat` 与 `render_human`/`render_short`/`render_json` 主逻辑；`crates/utiny-core/src/diagnostic/default_max_diagnostics.rs` 实际定义 `SourceSpan`、`Applicability`、`DiagnosticSuggestion`、`DiagnosticFingerprint` 等核心数据结构；以及 `max_include_depth.rs`、`prepare_cpp_unit_key_fn.rs`、`is_minilang_numeric_fn.rs`。
   - 这种命名迫使 Agent 无法通过目录树直接定位符号，必须频繁全仓 grep 或连续翻阅无关文件，降低了上下文局部性。
4. **多语言前端公共层与红绿查询引擎缺位**：Phase 4 的 `utiny-frontends/common` 尚未建立，作用域管理、有界错误恢复、CFG 构造在 C/C++/Go/Python/Rust 前端中各自重复实现，放大了 Agent 跨前端修改遗漏与不一致的风险。

**具体优化方向**：
- **产品侧开放纯编译器只读语义查询**：新增 `utiny query` 子命令（支持 `symbols`、`refs --symbol NAME`、`calls --symbol NAME`、`impact --changed-file PATH`、`--limit N` 强制上限截断与 `--format json`），直接消费 `utiny-driver` 已缓存的 `AnalysisFacts` 与 `DependencyGraph`，让下游 Agent 告别低效的多轮 grep。
- **重构仓库上下文架构（活体摘要 + 归档分离）**：
  - 将 `docs/INSTANCE.md` 重构为 **≤200 行的活体状态首页**（仅保留：当前版本与各 Phase 真实状态、Gate 审批表、现行生效规格索引、活跃架构约束与 `UNKNOWN` 链接），将历史 40 节验收流水归档至 `docs/archive/instance-ledger-2026-12.md`，并在 `self-check` 中为 `docs/INSTANCE.md` 增加 250 行上限检查；
  - 将 `DEPRECATED` 规格移入 `docs/specs/deprecated/`，清理或归档 `*.suggested.md`、`docs/temp.md` 与 `docs/acceptance/evidence/.mimosa/`，保持活跃目录 100% 高信噪比；
  - 在 `AGENTS.md`（总字符严格控制在 3,000 字符以内）中显式固化“先复现/定位 → 再修改 → 跑单点再跑全量”的过程约束（对齐 Probe-and-Refine 实证结论）。
- **分批修复机械拆分文件命名**：按访问频次优先对 `utiny-core`、`utiny-cli`、`utiny-driver`、`utiny-lir`、`utiny-backend` 中以常量/单函数命名的文件进行语义重命名（如 `tab_width.rs` → `formats.rs`、`default_max_diagnostics.rs` → `types.rs`），并为 `scripts/refactor/split_files.py` 增补显式语义命名映射检查，防止未来再次引入无语义文件名。
- **按最小切口启动 Phase 4**：先落 `crates/utiny-query` 内存红绿查询引擎（P4.1a）作为 `utiny query` 与增量分析的统一底座，再逐步向 `utiny-frontends/common` 收敛错误恢复、作用域与 CFG 原语（P4.2）。

---

### 维度 4：零幻觉发现、标准化协议与无头执行能力

**当前优势**：
- 全套 CLI 命令天然非交互、无弹窗、退出码明确，并支持 `--compile-commands` 自动项目发现，非常适合 CI/CD 与后台 Agent 调度。
- ADR-004 明确拒绝把常驻服务与 Agent 编排耦合进核心编译器，保持了单二进制同步执行的可靠性。

**已核实的差距与痛点**：
1. **缺少面向 LLM 的单源机器可读文档（`llms.txt` / `llms-full.txt`）**：目前外部 Agent 要正确使用 UTinyCompiler，需要在 20+ 份 `docs/specs/`、16+ 份 `docs/design/` 与各类 `adr-018-*` 文档间拼接 `project.json` v1/v2 字段、12 种 profile 名称、ABI 规则与 CLI 标志，极易出现旧参数或废弃字段（如误传早已被移除的 `--overlay`）的 API 幻觉。
2. **缺少“核心纯 CLI + 外部解耦 MCP 薄壳”双接口生态**：参考文档第 4 节指出“AI agents need two interfaces: CLI and MCP”。UTinyCompiler 核心保持纯 CLI 是完全正确的，但生态侧目前没有任何开箱即用的标准 MCP 适配器将 `utiny` 无头 CLI 桥接给 Claude Code / Cursor / OpenHands。
3. **真实多语言全链路闭环仍有两块短板**：
   - Phase 2 的 `tests/phase2_exit_matrix.rs` 只验证了最小程序到 `verify_lir_ssa`，尚未将 12 个 profile 统一拉通到 `PassManager → c11-emit / llvm-ir → native` 并完成非平凡程序的三方差分；
   - Phase 3 的混编目前仅跑通 C+++C（`examples/abi-cpp-c`），C+Go 与 Rust+C 仍卡在 `WholeProject` 前端模式无法接入 `ModularV2`。

**具体优化方向**：
- **发布并门禁校验 `llms.txt` 与 `llms-full.txt`**：在仓库根目录生成面向 Agent 的去噪纯文本索引 `llms.txt`（<3,000 字符，覆盖核心命令、能力矩阵、文档导航）与完整离线参考 `llms-full.txt`（覆盖 CLI 全标志、`project.json` v1/v2 Schema、`diagnostic-json.schema.json`、12 种 profile 语法边界、C+++C 混编最小示例与常见错误码表），并由 CI 自动校验其与 `USAGE` / `FrontendRegistry::builtin()` 同步，彻底消除版本漂移与 API 幻觉。
- **采用“核心零侵入 + 独立薄壳 MCP”双接口模式**：在核心 Cargo workspace 之外（如独立伴生仓库或可选 `tools/utiny-mcp/`，不进入核心 `Cargo.toml` 依赖树），基于标准 MCP（stdio）薄封装 `utiny` 无头 CLI，对外暴露 `utiny_info`、`utiny_check`、`utiny_build`、`utiny_query`、`utiny_graph`、`utiny_explain`、`utiny_abi_dump` 等原子只读/确定性工具，自动执行输出截断与结构化回传——既 100% 遵守宪法 C3/C8.5，又满足主流 Agent 客户端零摩擦接入。
- **闭合 Phase 2 & Phase 3 真实多语言端到端矩阵**：
  - 扩充 `tests/phase2_exit_matrix.rs`（或新增 `tests/phase2_tridiff_matrix.rs`），为全部 12 个 profile 提供包含控制流、函数调用与复合数据的代表性程序，打通 `HIR → LIR → verify_lir_ssa → PassManager → native` 并校验 `VM == Native -O0 == Native -O2`；
  - 将 `c11-emit` 的覆盖范围逐步扩展至聚合/slice/string 与 `#line` 源级行号映射；
  - 将 Go 与 Rust 前端平滑接入 `ModularV2` 模式，补齐 C+Go 与 Rust+C 两类真实混编工程样例及验收测试。

---

### 维度 5：安全沙箱、持久状态与可控升级的度量体系

**当前优势**：
- `utiny run` 内置 `--max-steps`、`--max-frames` 步数/栈深熔断与 `--expect-snapshot` / `--expect-digest` 快照绑定，防止执行失控与陈旧产物混用。
- `docs/design/adr-018-work-dag.md` 已实践按文件写入边界拆分的多 Agent 并行 DAG，天然具备防冲突思路。
- 设定了 80% 工作区行覆盖率红线并沉淀了大量红绿态证据日志。

**已核实的差距与痛点**：
1. **缺少可复现容器化沙箱与跨平台验证环境**：本机缺少 `cargo-llvm-cov` 导致无法直接运行 `AGENTS.md` 中的官方覆盖率命令；缺少固定工具链的容器镜像（Rust 1.85 + `clang` + `lld` + `wasm-ld` + `cargo-llvm-cov`），导致 Linux 平台（U19）、MSRV 1.85（U24）与 Phase 5 `wasm32` 长期缺乏可复现验证底座。
2. **多 Agent 并发隔离依赖临时软规则**：`.deja/live_rules.jsonl` 中存在临时禁止修改特定模块的并发规避规则，反映出多 Agent 协作尚未标准化为 `git worktree` 隔离分支 + Doer/Reviewer 独立上下文评审 + 检查点回滚机制。
3. **缺少面向 AI 开发的 6 大核心工程度量闭环**：参考文档第 5 节的 6 项核心度量指标（任务解决率、Pass@1、代码翻修率、验证税、底座约束效应、缺陷逃逸率）尚未在本项目落地自动化采集；现有验收证据散落在 90+ 份独立 Markdown/log 文件中，无法跨提交观测质量趋势或评估新加 Harness 规则的真实收益（防止“过约束”）。

**具体优化方向**：
- **提供零配置可复现验证容器与工具链锁定**：新增 `rust-toolchain.toml`（或 CI 锁定矩阵）与 `Dockerfile.verify`（预装 Rust 1.85 / stable、`clang`、`lld`、`wasm-ld`、`cargo-llvm-cov`，支持断网沙箱运行全量门禁），让任何人类开发者或后台 Agent 一条命令即可获得与 CI 100% 一致的确定性验证环境。
- **固化多 Agent 协作与隔离规范**：严格落实“最后再并行（Parallelize Last）”原则——并行修改必须在独立 `git worktree` 中按 `adr-018-work-dag.md` 写入边界执行，所有合并前由独立上下文的 Reviewer Agent 按 DoD 与四道发布门审计，避免临时补丁式规则留在 `.deja/live_rules.jsonl`。
- **建设双层量化度量体系（仓库健康 + AI 效能基准）**：
  - **仓库质量快照（每次里程碑/PR 自动落盘 JSONL）**：记录测试总数、行覆盖率、`crate_file_oversize` / `frontend_oversize` 豁免条目数、冷/暖构建耗时、增量缓存命中率；
  - **AI 友好度对照基准（Eval Benchmark）**：构建 20–30 个跨 C/C++/Go/Python/Rust 的真实多文件修复任务集，持续追踪下表 6 项指标，以实证数据检验每次 ACI/Harness 优化是否真实降低了验证税：

| 核心度量指标 | 在 UTinyCompiler 中的落地定义 | 采集方式 |
| :--- | :--- | :--- |
| **任务解决率（Task Resolution Rate）** | Agent 使用 `utiny` 完成多语言代码修改并通过全量测试与 Oracle 的比例 | 固定基准任务集 + CI 自动化跑分 |
| **首次通过率（Pass@1 Rate）** | Agent 仅凭单轮 `utiny check --error-format=json` 反馈即一次性修复成功的比例 | 统计诊断驱动闭环的单轮通过率 |
| **代码翻修率（Code Churn Rate）** | 本仓库由 Agent 提交的 Rust 代码在 14 天内被重写、回滚或拆改的比例 | `git log` 按周追踪提交存留率 |
| **验证税（Verification Tax）** | 人类审阅 Agent PR 或人工排障消耗的时间（首次绿灯到合入的时间差） | 记录 PR/任务从绿灯提交到批准的耗时与人工干预次数 |
| **底座约束效应（Harness Constraint Effect）** | 固定同一模型，对比“无 `utiny query`/`--miri`/内环 Hook”与“完整底座”下的任务成功率与 Token 消耗 | A/B 消融基准评测（对应参考文档 Terminal-Bench 评测方法） |
| **缺陷逃逸率（Defect Escape Rate）** | 通过 `utiny check`/`build` 却在原生执行差分或真实 GitHub 仓库回归中暴露的错误比例 | 统计真实仓库差分矩阵与后续回归中发现的逃逸缺陷 |

---

## 四、分阶段下一步优化实施路线图（P0 → P3）

遵循“**先止血修门禁 → 再做高杠杆 ACI/AX 跃迁 → 再啃编译器核心纵深 → 最后铺生态与自治度量**”的工程顺序：

### P0：立即止血（修复断裂门禁、消除上下文污染、补齐内环底座）

| 编号 | 优化项 | 关键改动位置 | 可验证验收标准 |
| :--- | :--- | :--- | :--- |
| **P0-1** | 修复 `.github/workflows/ci.yml` 断裂门禁并补全平台矩阵 | `.github/workflows/ci.yml` | 移除失效的 `--test harness`；显式接入四道纯编译器发布门 + 布局/Phase 2/ABI 测试；新增 Linux x86_64 与 Rust 1.85 MSRV 任务并全绿 |
| **P0-2** | 瘦身 `docs/INSTANCE.md` 并清理仓库上下文噪音 | `docs/INSTANCE.md`、`docs/archive/`、`docs/specs/deprecated/`、`scripts/self-check.sh` | `docs/INSTANCE.md` 压缩至 ≤200 行活体索引（消除重复编号）；历史流水迁至归档目录；清理 `*.suggested.md`、`docs/temp.md` 与 `.mimosa/`；废弃规格移入 `deprecated/` |
| **P0-3** | 升级 `.claude/settings.json` 内环确定性门禁 | `.claude/settings.json`、`scripts/pretool-protect.py`、新增 `scripts/posttool-rust-gate.py` | `PreToolUse` 补保 `Cargo.toml` 并拦截高危 `Bash` 命令；`PostToolUse` 对刚修改 `.rs` 文件实现 <1s 行数棘轮 + `rustfmt --check` 即时反馈 |
| **P0-4** | 修复 JSON 诊断契约缺口（截断信号、Usage/Io JSON 化、Schema 严格一致） | `crates/utiny-cli/src/render/tab_width.rs`、`command_line.rs`、`crates/utiny-core/src/diagnostic/` | `--error-format=json` 下截断/级联抑制有结构化提示；Usage/Io 错误输出合法 JSON；`expected`/`actual` 严格符合 `diagnostic-json.schema.json` |

### P1：高杠杆 AI 友好度跃迁（零幻觉发现、语义查询、行为门禁与可复现容器）

| 编号 | 优化项 | 关键改动位置 | 可验证验收标准 |
| :--- | :--- | :--- | :--- |
| **P1-1** | 交付 `llms.txt` / `llms-full.txt` 与 `utiny info --format json` 自省命令 | 仓库根 `llms.txt`、`llms-full.txt`、`crates/utiny-cli/` | `utiny info --format json` 返回 12 profile、target triples、backends 与 schema 版本；CI 校验 `llms.txt` 与 CLI `USAGE` / 注册表一致；补齐 `E-ABI-*` 100% `--explain` |
| **P1-2** | 暴露纯编译器只读语义查询 `utiny query` 与低 Token 冗余模式 `--error-format=json-compact` | `crates/utiny-cli/`、`crates/utiny-driver/` | 支持 `utiny query symbols\|refs\|calls\|impact`（带 `--limit` 硬截断与 JSON 输出，复用 `AnalysisFacts`）；`json-compact` 实测降低批量错误输出 Token ≥35% |
| **P1-3** | 补全全工作区 crate 依赖边界门禁、纯 Rust self-check 与高频机械拆分文件语义重命名 | `tests/crate_file_layout.rs`、`scripts/refactor/split_files.py`、`crates/utiny-{core,cli,driver}/` | 16 个 workspace crate 全部受依赖方向白名单保护；移除 `self-check.sh` 对 `node` 的依赖；核心目录消除 `tab_width.rs` / `default_max_diagnostics.rs` 类无语义文件名 |
| **P1-4** | 提供可复现容器底座并提前落地 `utiny check --miri`（P5.1a 最小切口） | `Dockerfile.verify`、`crates/utiny-cli/`、`crates/utiny-ir/` | 容器内一键通过含 `cargo-llvm-cov ≥80%` 的全量门禁；`utiny check --miri` 可检测 UAF、双释放、越界、未初始化读与内存泄漏并输出 `rustc` 级诊断 |

### P2：编译器核心纵深（Phase 2/3 真出口闭合 + Phase 4 增量引擎）

| 编号 | 优化项 | 关键改动位置 | 可验证验收标准 |
| :--- | :--- | :--- | :--- |
| **P2-1** | 闭合 Phase 2 真正出口（12 profile 非平凡三方差分 + `c11-emit` 扩展） | `crates/utiny-backend/`、`crates/utiny-lir/`、`tests/phase2_exit_matrix.rs` | 12 个 profile 各自通过含控制流与复合类型的非平凡程序 `VM == Native -O0 == Native -O2` 三方差分；`c11-emit` 支持主要复合类型与 `#line` 映射 |
| **P2-2** | 闭合 Phase 3 剩余两类真实跨语言混编（C+Go、Rust+C） | `crates/utiny-frontend-go/`、`crates/utiny-frontend-rust/`、`examples/`、`tests/abi_*` | Go 与 Rust 前端接入 `ModularV2` 调度；新增 `examples/abi-c-go`、`examples/abi-rust-c` 及端到端 ABI 边界回归测试 |
| **P2-3** | 落地 Phase 4：`crates/utiny-query` 红绿增量查询引擎与 `utiny-frontends/common` | `crates/utiny-query/`、`crates/utiny-frontends/` | 红绿依赖图支持跨修订 Early Cutoff 并通过与全量构建字节级等价验证；作用域/恢复/CFG 公共逻辑收敛至 `common` 层 |

### P3：双接口生态与自治工程度量闭环

| 编号 | 优化项 | 关键改动位置 | 可验证验收标准 |
| :--- | :--- | :--- | :--- |
| **P3-1** | 独立构建外挂薄壳 MCP Server（核心零侵入，遵守 C3/C8.5） | 独立可选目录/伴生仓（不进入核心 `Cargo.toml`） | 通过 stdio MCP 封装 `utiny` 无头 CLI，在 Claude Code / Cursor 中端到端跑通检查、语义查询与解释闭环，核心 crate 零新增依赖 |
| **P3-2** | 推进 Phase 5 完整能力（`--explore-concurrency` DPOR、`wasm32`、直接 `.o` 输入、过程间分析） | `crates/utiny-driver/`、`crates/utiny-backend/`、`crates/utiny-ir/` | 固定并发竞态样例可被 `--explore-concurrency` 确定性复现并输出调度 Trace；`wasm32` 与直接 `.o` 链接通过集成测试 |
| **P3-3** | 建立 6 大 AI 友好度量指标的自动化评测与质量趋势追踪 | `docs/verification/`、基准评测套件 | 持续产出结构化质量快照 JSONL，形成 20+ 多语言修复任务集的 Pass@1 / 验证税 / 底座约束效应基线报告 |

---

## 五、匹配优化方向的 Agent Skills 推荐（基于 `find-skills` 实测）

结合本机已安装的官方 Skills 与 `npx skills find` 在 [skills.sh](https://skills.sh/) 生态中的实测筛选（优先选择高安装量 ≥1K 且来源可信的技能），以下技能可直接辅助推进上述优化项（注意：若需项目级运行时挂载，仍应遵守 `docs/skills-scope.md` 中“单份 `SKILL.md` ≤300 行”的约束）：

### 5.1 本地已安装、零成本可直接调用的官方 Skills

| Skill 名称 | 对应优化项 | 作用 |
| :--- | :--- | :--- |
| `trae-remote-official:agent-harness-skills:repo-harness-assessment` | P0-1 ~ P0-3 | 周期性评估仓库 Agent-readiness、验证面与最小下一步 Harness 改进 |
| `trae-remote-official:agent-harness-skills:agent-entrypoint-design` | P0-2 / P1-1 | 重构 `AGENTS.md`、`docs/INSTANCE.md` 与单源真理导航结构 |
| `trae-remote-official:agent-harness-skills:repo-contracts-and-boundaries` | P1-3 | 将 16 crate 架构分层、目录归属与依赖方向固化为仓库检查 |
| `trae-remote-official:agent-harness-skills:validation-harness-design` | P0-1 / P1-4 | 设计 CI 门禁、容器 doctor 脚本与结构化 JSON/JUnit 验证输出 |
| `trae-remote-official:agent-harness-skills:quality-gardening` | P3-3 | 建设结构化质量快照、债务阈值（如 300 行豁免棘轮）与回归预算 |
| `trae-remote-official:session-orchestrator:hook-development` | P0-3 | 规范编写与调试 `.claude/settings.json` 中的 `PreToolUse` / `PostToolUse` 钩子 |
| `trae-remote-official:session-orchestrator:architecture` | P2-3 | 识别浅模块与重复逻辑，指导 `utiny-frontends/common` 与 `utiny-query` 深模块重构 |

### 5.2 skills.sh 生态精选外部 Skills（经安装量与来源复核）

| Skill 标识 | 安装量 | 来源与链接 | 对应优化项 | 安装命令 |
| :--- | :--- | :--- | :--- | :--- |
| `anthropics/skills@mcp-builder` | 154.4K | Anthropic 官方 · [skills.sh](https://skills.sh/anthropics/skills/mcp-builder) | P3-1（构建独立外挂薄壳 MCP Server） | `npx skills add anthropics/skills@mcp-builder -g -y` |
| `apollographql/skills@rust-best-practices` | 25.6K | Apollo GraphQL · [skills.sh](https://skills.sh/apollographql/skills/rust-best-practices) | P1-3 / P2-3（Rust 2024 惯用法与 crate 架构治理） | `npx skills add apollographql/skills@rust-best-practices -g -y` |
| `affaan-m/ecc@rust-testing` | 16.0K | affaan-m/ecc · [skills.sh](https://skills.sh/affaan-m/ecc/rust-testing) | P1-4 / P2-1（差分测试与覆盖率门禁） | `npx skills add affaan-m/ecc@rust-testing -g -y` |
| `affaan-m/ecc@eval-harness` | 14.0K | affaan-m/ecc · [skills.sh](https://skills.sh/affaan-m/ecc/eval-harness) | P3-3（建立 Pass@1 与底座约束效应对照评测） | `npx skills add affaan-m/ecc@eval-harness -g -y` |
| `github/awesome-copilot@rust-mcp-server-generator` | 9.3K | GitHub 官方合集 · [skills.sh](https://skills.sh/github/awesome-copilot/rust-mcp-server-generator) | P3-1（若外挂 MCP 适配器采用 Rust 编写） | `npx skills add github/awesome-copilot@rust-mcp-server-generator -g -y` |
| `actionbook/rust-skills@rust-refactor-helper` | 4.0K | actionbook · [skills.sh](https://skills.sh/actionbook/rust-skills/rust-refactor-helper) | P1-3 / P2-3（机械拆分文件语义重命名与公共层抽取） | `npx skills add actionbook/rust-skills@rust-refactor-helper -g -y` |

> 注：经检索，针对“编译器专用 `llms.txt` 生成”与“编译器 CLI ACI 设计”目前生态内暂无高安装量（≥1K）且来自权威源的通用技能（仅有偏向 SEO 的 `geo-llmstxt`），建议直接基于 UTinyCompiler 自身的代码注册表与 Schema 自动生成 `llms.txt`，或后续使用 `npx skills init` 沉淀项目内部自维护技能。

---

## 六、关键参考文件索引

- 仓库宪法与代理总纲：`AGENTS.md`、`CLAUDE.md`、`docs/constitution.md`、`docs/skills-scope.md`
- 架构蓝图与任务 DAG：`docs/design/adr-018-work-dag.md`、`docs/acceptance/adr-018-compliance-audit-2026-12-06.md`、`docs/acceptance/evidence/phase4-5-readiness.md`、`docs/acceptance/evidence/adr-018-p32b-mixed-engine-2026-12-08.md`
- CLI 与诊断契约：`crates/utiny-cli/src/command_line.rs`、`crates/utiny-cli/src/render/tab_width.rs`、`crates/utiny-core/src/diagnostic/default_max_diagnostics.rs`、`docs/detailed-design/api-contracts/diagnostic-json.schema.json`
- 语义与增量层：`crates/utiny-frontend-spi/src/facts.rs`、`crates/utiny-driver/src/graph.rs`、`crates/utiny-driver/src/cache.rs`
- 门禁与布局棘轮：`.github/workflows/ci.yml`、`.claude/settings.json`、`scripts/self-check.sh`、`tests/crate_file_layout.rs`、`tests/frontend_crate_layout.rs`、`tests/phase2_exit_matrix.rs`
