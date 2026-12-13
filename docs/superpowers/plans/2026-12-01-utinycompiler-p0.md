# UTinyCompiler 0.1 实现计划

> 执行时使用 `superpowers:subagent-driven-development` 或 `superpowers:executing-plans`，按检查项推进。本计划与 2026 年 12 月 1 日批准的设计配套。每个任务先建立能观察到预期失败的用例，再实现并验收。

**目标**：0.1 交付一款可独立使用的 UTiny C0 和 UTiny Go0 本地编译器。先验收编译、运行和诊断，再验收同一编译流程面向 Agent 的结构化诊断、语义查询、增量和可追溯证据。

**架构**：Rust Cargo workspace 由根 facade package 和五个职责 crate 组成。`utiny-core` 负责输入、快照和诊断，`utiny-ir` 负责共享 IR、产物和 VM，`utiny-frontends` 负责 C0 与 Go0，`utiny-driver` 负责统一 Driver 与协议，`utiny-cli` 负责 `utiny` 命令行，根 package `utiny-compiler` 保留公共 facade 和现有集成测试入口。两个语言专属前端实现已批准的子集，经同一个 Driver 产出共享事实和有类型非 SSA CFG IR。解释器只接收已校验 IR。普通 CLI 和 Rust 库先完成编译器主路径，再逐层加入 Agent 可消费的结构化协议、语义查询与会话缓存。

**规范**：[设计包](../../product/00-product-vision.md) · [语法参考](../../architecture/03a-syntax-reference.md) · [语言语义](../../architecture/03-language-subsets.md) · [总体架构](../../architecture/04-architecture-overview.md) · [接口](../../architecture/05-agent-facing-compiler.md) · [增量](../../architecture/07-incremental-analysis.md) · [证据](../../architecture/08-verification-evidence.md)。

## 执行前置

- 目标 `utiny-vm32-v1`，语言 profile `c0-safe/0.1` 和 `go0/0.1`。单响应 JSON v1。解释器运行限于本地显式输入。JSONL、通用查询 DAG、原生后端及第三前端按既定路线图延期。
- 采用 Rust 2024 edition，初始工具链下限为 Rust 1.85.0。执行前记录 `rustc --version`、`cargo --version`。核验所选依赖的版本与最低工具链兼容，锁定 `Cargo.lock`。依赖限定为序列化 `serde/serde_json`、SHA-256 `sha2`、Go 精确整数 `num-bigint` 及 CLI 参数 `clap`。增加其他直接依赖须给出具体需求。使用 Cargo 内建测试、rustfmt 和 Clippy。
- 初始探测时只存在文档，没有 Cargo 工程或 Git 元数据，当前 `PATH` 上找不到 Rust 工具链。实现阶段已建立 Cargo workspace 和可用工具链。若项目采用 Git，任务验收后各自提交一次，创建 Git 仓库或接入远端由项目执行时确定。
- 测试文件按本计划列出的名字创建。表内 `cargo test --workspace --test NAME` 都运行对应集成测试目标。从任务 1 起，结束时另运行 `cargo fmt --all -- --check`、`cargo test --locked --workspace --all-targets` 和 `cargo clippy --locked --workspace --all-targets -- -D warnings`。

## 文件与依赖图

| 任务 | 文件与所有权 | 前置与交付 |
| --- | --- | --- |
| 1 | 根 `Cargo.toml`、`crates/utiny-core`、`crates/utiny-driver`、根 facade | 建立 workspace、输入、诊断、快照、IR 形状和可全量执行的通用入口 |
| 2 | `src/ir/{mod,verify,artifact}.rs`、`src/vm.rs` | 依赖 1。实现 IR 验证和 VM，保持已冻结的 IR 形状 |
| 3 | `src/c0/{mod,lex,parse,hir,check,lower}.rs` | 依赖 1 和已冻结的 IR 契约，能与 2、4 并行 |
| 4 | `src/go0/{mod,lex,parse,hir,check,lower}.rs` | 依赖 1 和已冻结的 IR 契约，能与 2、3 并行 |
| 5 | `src/driver.rs`、`src/static_checks.rs`、`src/ir/artifact.rs`、`src/bin/utiny.rs`、`tests/compiler_oracle.rs` | 集成 2、3、4。实现普通 CLI 的检查、构建和运行，通过 Compiler oracle |
| 6 | `src/semantics.rs`、`src/impact.rs` | 依赖 5。事实投影、语义查询和直接影响 |
| 7 | `src/evidence.rs`、`src/driver.rs` | 依赖 5，与 6 可并行。验证计划、执行记录和聚合 |
| 8 | `src/incremental.rs`、`src/cache.rs`、`src/driver.rs` | 依赖 6、7 的全量基线，与 9 在协议类型冻结后可并行 |
| 9 | `src/bin/utiny.rs`、`src/protocol.rs`、`../../protocol/v1.md` | 在 5 的 CLI 上接入 6、7 的操作，最后接入 8 的复用轨迹 |
| 10 | `tests/{harness,conformance,incremental_parity}.rs`、`tests/fixtures/`、`../../acceptance/p0.md` | 依赖全部任务，验收并记录发布证据 |

任务 1 注册基础模块和执行类型。任务 2–4 在各自变更中可临时注册自己的模块以运行该线测试，合并后的注册与共享 `driver.rs` 由任务 5 统一处理。任务 6、7 的独立模块可并行，Driver 集成串行。任务 8、9 共享的缓存及复用轨迹类型需先冻结，最终集成串行。

## 计划默认值

| 决策 | P0 取值与测试边界 |
| --- | --- |
| 执行预算 O2 | 默认 1,000,000 条已执行 IR 指令或终结符、256 个活动帧。可显式设置正数，上限分别为 10,000,000、1,024。入口计一帧，执行或推帧前检查。恰好用完预算的最后一次返回成功，下一步才报告耗尽。另限制每函数 1,024 槽、产物解码最多 16 MiB。 |
| JSON 与命令 O3 | 二进制 `utiny`；机器模式 `--format json`。对外单响应协议 `utiny.response.v1`；文档化 JSON Schema 和黄金样例包含状态、覆盖及错误。`run` 进程退出码与 `language_result` 分开。 |
| IR 格式 O3 | 内部 `.utir` UTF-8 JSON，`format_version = 1`。结构含目标、编译器构建、来源快照、规范清单摘要、载荷摘要及规范化载荷。载荷摘要覆盖规范化载荷，外部产物摘要覆盖实际文件字节。 |
| 本地缓存 O4 | CLI 默认在项目根下 `.utiny/cache/parse-v1`，允许指定目录或禁用。单条上限 4 MiB、目录软上限 64 MiB，同目录临时文件原子发布，按写入时间和键确定淘汰顺序。并发可短暂超软上限，下次可写操作重试清理。Rust Session 仅保留最近两份已提交分析基线，失效句柄返回 `baseline_unavailable`，可重供源输入。 |

## 1 · 输入、快照与共用契约

**文件**：`src/{lib,source,project,diagnostic,driver}.rs`，`tests/snapshot.rs`。Driver 入口 `Session::execute(Request) -> Response`。输入为 `ProjectInput`，可为本地清单或冻结的源字节包。`SnapshotId` 标识已捕获输入。`SourceSpan` 含快照、逻辑文件和 UTF-8 半开字节范围。

- [ ] 在 `tests/snapshot.rs` 建立固定向量：清单顺序反转且内容相同得相同摘要，单字节或目标变更值不同，无效 UTF-8 有摘要及编码诊断，缺失文件无摘要。拒绝路径穿越、反斜杠、符号链接、重复物理文件。运行 `cargo test --workspace --test snapshot`，确认失败指向待实现的契约。
- [ ] 创建 package 和库/二进制空入口。清单字段为 `language_profile`、`target`、`files`，规则 ID 来源为 profile、目标与清单。字节原样捕获，排序、版本标签和长度前缀编码后再算 SHA-256。检测读取期间变化时整次重捕一回，仍不稳定则返回 `input_unstable`。冻结输入包直接按相同规则计算。
- [ ] 实现诊断结构、稳定排序和暂缺来源原因。建立 Driver 与强制全量模式，先交付 `capabilities` 与 `project.inspect`。冻结 `ProgramIr`、`FunctionIr`、`BlockIr`、`SlotId`、`Value` 和 `EntryPoint`。入口为可执行主函数或验证选定的具名函数。指令含装载常量、槽拷贝、显式受检/回绕算术、比较、Bool/I32 真值转换和直接调用；终结符为跳转、Bool 分支和返回。运行 `cargo test --workspace --test snapshot`，并断言检查项目不会创建 IR。

## 2 · IR 校验、解释执行与载荷

**文件**：`src/ir/{mod,verify,artifact}.rs`、`src/vm.rs`、`tests/ir_vm.rs`。`verify_ir(ProgramIr) -> Result<VerifiedIr, Diagnostic>`。`execute(&VerifiedIr, EntryPoint, &[Value], RunLimits) -> RunOutcome`。`Value` 仅 `I32`、`Bool`，无结果由签名及执行结果独立表示。

- [ ] 用手写 IR 建立调用返回、C0 checked/Go0 wrap、零除、短路、预算边界。加入无终结符、错类型、错误跳转、重复 ID、缺来源、未初始化槽及错误参数/返回类型。运行 `cargo test --workspace --test ir_vm`，确认当前无法接受或拒绝预期输入。
- [ ] 实现显式控制栈、活动帧与指令计步、槽与签名类型检查，以及可达块的 definite-init。入口仅参数槽已初始化，合流取可达前驱交集。不可达块仍校验结构、类型和来源。失败 IR 不可构造 `VerifiedIr`。
- [ ] 实现 `.utir` 编解码和限制。IR payload 固定字段顺序，函数、块和文件表按稳定 ID 排列。校验版本、目标、完整字节期望摘要或快照、载荷摘要及结构后才运行。运行 `cargo test --workspace --test ir_vm`，并覆盖截断、篡改、错误上下文、重复构建字节相同、预算恰好耗尽和下一步失败。

## 3 · C0 前端

**文件**：`src/c0/*.rs`、`tests/c0.rs`、`tests/fixtures/c0/`。接口 `parse(SourceFile) -> ParsedUnit`、`check_target(&[ParsedUnit], &Context) -> CheckedTarget`、`lower(&CheckedTarget, EntryPoint) -> Result<ProgramIr, Diagnostic>`。`CheckedTarget` 携带诊断、覆盖及可用的 HIR，存在错误时拒绝降低。C0 AST/HIR 留在本前端，由前端提供缓存编解码和事实投影。

- [ ] 先写 `int main(void) { return 6; }`、空入口、命名返回函数和非法 `int f()` 的输入与断言。运行 `cargo test --workspace --test c0`。完成 lexer/parser 最小片段、类型检查和 lowering，最小程序返回 6，空入口返回 0。
- [ ] 累积加入文法中的运算符、作用域、初始化、赋值、条件、循环、显式短路和返回。验收嵌套 `else` 就近绑定、自初始化拒绝、声明不能作裸分支体、负数除余、溢出与零除动态故障。三段循环夹具的 `total * 10 + i` 等于 54，验证 `continue` 执行 post、`break` 跳过。
- [ ] 加入前置原型、跨文件绑定和关联范围。覆盖原型不可见、调用后声明、跨文件签名冲突、双定义、被调用缺定义以及允许孤立原型。运行 `cargo test --workspace --test c0`，每个相应负例断言诊断码、阶段、主范围、关联范围和无产物。

## 4 · Go0 前端

**文件**：`src/go0/*.rs`、`tests/go0.rs`、`tests/fixtures/go0/`。与任务 3 共用前端交付形状，各自保存语言 AST/HIR。

- [ ] 建立最小 `package main`、命名函数返回、整数条件和 `}` 后换行再写 `else` 的正反向量。运行 `cargo test --workspace --test go0`。完成词法、分号插入、签名、最小 HIR 和 lowering。
- [ ] 按语法参考支持分组参数、尾逗号、局部零值、单名短声明、块作用域、全部控制流和精确常量。检查可表示性及常量零除数。覆盖 `2147483648 - 1` 可物化、`2147483647 + 1` 常量物化失败、typed MAX 加一回绕、typed MIN 除余 `-1`、运行期零除、遮蔽初值与循环结果 54。
- [ ] 加入跨文件同包预收集、重复签名/混包拒绝、入口规则与错误恢复。运行 `cargo test --workspace --test go0`，断言裸整数条件、无尾逗号多行调用、括号化结果和 `for var` 不通过。可识别的 `range`、切片等须标注能力 ID。

## 5 · 双语言执行和编译器发布门

**文件**：`src/driver.rs`、`src/static_checks.rs`、`src/ir/artifact.rs`、`src/bin/utiny.rs`、`tests/compiler_oracle.rs`。输出可执行 IR 的操作是 `build`。`check` 不要求入口或生成 IR，普通函数验证可在无 `main` 项目执行。

- [ ] 建立双语言同一 Driver 的全量夹具并冻结核心 CLI 语法。运行 `utiny check --manifest PATH`、`utiny build --manifest PATH --out PATH` 和 `utiny run --artifact PATH`，验证默认人读模式。从空的 `--cache-dir` 构建，得到可校验 `.utir` 产物和确定执行结果。C0 返回完整值 256，CLI 退出码仍为 0。Go0 `main` 正常无值退出。用语法和类型失败样例检查 `check` 与 `build` 的非零退出和错误位置，再覆盖 `build` 的缺入口失败。对新的目标路径和已有产物分别验证编译失败不会创建或替换产物。运行 `cargo test --workspace --test compiler_oracle`。
- [ ] 连接入口检查、lowering、IR 校验、产物和执行，接入共用 Driver 的人读 CLI。任务 5 用全量基线完成空缓存验证，任务 8 接入实际解析缓存后重跑。生成 IR 校验失败报告内部诊断，导入工件校验失败报告工件错误。有效产物原子发布，失败不替换原有文件且不在本次响应声明产物。实现可选 CFG 不可达块提示，记录覆盖且不阻断。
- [ ] 验收求值顺序、右支故障的短路、主源范围、脱离源文件树加载同版本产物与拒绝篡改产物。`cargo test --workspace --test compiler_oracle` 全部通过后才启用 Harness 发布门集成。

## 6 · 语义查询和直接影响

**文件**：`src/{semantics,impact}.rs`、`tests/semantic_queries.rs`。`query(&Analysis, Selector, QueryKind) -> QueryResult`。`impact(&Analysis, &Analysis) -> ImpactReport`。查询 ID 随快照，用稳定的公开字段表达范围、覆盖和缺口。

- [ ] 为跨文件调用、引用、依赖、遮蔽、错误恢复和旧 ID 建黄金断言。代码无误但没有匹配项返回空，未解析、未计算及 ID 失配为不同结构状态。运行 `cargo test --workspace --test semantic_queries`。
- [ ] 从 HIR 投影声明、使用、类型、引用、直接调用、C0 目标绑定和来源映射。查询按相对路径、字节范围、实体种类、名称排序。短路右支的静态直接调用保留。
- [ ] 对比基线与当前事实，签名变化和无法匹配的新增/删除分别呈现。P0 合并两份快照中变动实体的直接反向调用边。基线缺失报 `baseline_unavailable`，不完整绑定或清单变化返回整目标候选或明确缺口。运行 `cargo test --workspace --test semantic_queries`，验收并集结果且不含未经承诺的传递路径。

## 7 · 验证计划和证据

**文件**：`src/evidence.rs`、`src/driver.rs`、`tests/verification.rs`。`VerificationPlan` 含唯一 ID、必需标志、依赖、规则或带类型的用例、期望及预算。`aggregate(&[CheckRecord]) -> OverallStatus`。

- [ ] 表驱动覆盖空计划、仅可选、全必需通过、必需失败加内部错误、必需出错、not_run、blocked、cancelled。加入重复 ID、未知依赖和成环配置。运行 `cargo test --workspace --test verification`。
- [ ] 实现按依赖执行、报告状态和覆盖。聚合顺序为 no selection → `not_requested`，required failed → `complete_fail`，required error → `error`，至少一项 required 且全部通过 → `complete_pass`，其余 → `partial`。空匹配用例 `not_run`，失败前置项阻塞后续。
- [ ] 报告实际输入的快照、编译器构建、参数与计划摘要、各阶段覆盖、IR 与执行记录。期望语言故障可以通过断言，原始运行仍记录故障。预算耗尽为检查 `error`，不得通过故障断言。新验证重跑用例。运行 `cargo test --workspace --test verification`，核对引用均可解析且旧快照不可冒充当前。

## 8 · 增量与缓存

**文件**：`src/{incremental,cache,driver}.rs`、`tests/{cache,incremental_parity}.rs`。`CacheMode` 有 `Default` 与 `Full`，后者禁用阶段复用。CLI 磁盘只存解析结果，会话另保留按文件复用的合法语义与 IR。

- [ ] 以强制全量为参照，在同输入比对规范化诊断、来源、事实、IR、运行值和验证状态。加入纯函数体改动、签名变化、未解析转已解析、增删改名、破损条目及拒绝旧句柄。运行 `cargo test --workspace --test incremental_parity`。
- [ ] 建立解析键及 Session 语义键。解析键含路径、字节摘要、词法选项、前端及格式版本。语义键再含声明与绑定环境。C0/Go0 环境变化做保守重算，负查找依赖环境。重用来源前校验字节身份。采集命中、重算及原因。
- [ ] 解析缓存内容摘要、单条和目录上限、同目录原子发布、并发 miss、损坏全量回退。测试同键并发写入、写前读、只读目录、截断、未完成临时文件、旧版本和清理竞争。语法和类型错误可缓存，未完成结果不发布。执行 `cargo test --workspace --test cache` 与 `cargo test --workspace --test incremental_parity`，证明 CLI 跨进程及库会话各存在正确非零复用。

## 9 · CLI、Rust 库和协议

**文件**：`src/bin/utiny.rs`、`src/protocol.rs`、`../../protocol/v1.md`、`../../protocol/response-v1.schema.json`、`tests/protocol.rs`。CLI 除参数翻译和响应呈现外复用同一个 `Session::execute`。

- [ ] 用 `tests/protocol.rs` 在 `--format json` 标准输出解析恰好一个 JSON 对象，核对能力发现、未知协议值、项目输入错误、正常结果和验证缺口。库与 CLI 在相同输入下比较规范化契约字段，默认人读模式仍由任务 5 的 Compiler oracle 覆盖。运行 `cargo test --workspace --test protocol`。
- [ ] 在任务 5 核心 CLI 的 `check`、`build` 和 `run` 之上冻结 Agent/Harness 扩展命令：`utiny --format json capabilities`、`project inspect --manifest PATH`、`check --manifest PATH [--full] [--baseline-manifest PATH]`、`build --manifest PATH --out PATH`、`run --artifact PATH [--expect-digest DIGEST] [--expect-snapshot ID]`、`diagnostic explain ID`、`query KIND --manifest PATH`、`impact --manifest PATH --baseline-manifest PATH`、`verify --manifest PATH --plan PATH`。`--format json` 与 `--cache-dir PATH` 为全局参数。能力查询支持 `--language-profile PROFILE`、`--target TARGET`、`--operation NAME`。查询选择器为 `--at FILE:BYTE` 或配合 `--snapshot ID` 的 `--symbol-id ID`。基线可给 `--baseline-snapshot ID` 做摘要校验。`run` 可给 `--max-steps N`、`--max-frames N`。
- [ ] 文档化信封及 schema，支持的字段含工具标识、操作、状态、可空快照、覆盖、诊断和结果。JSON v1 允许增加字段。退出码 0 表示请求成功，包括 `verify` 的 `complete_pass` 或 `not_requested`。`complete_fail`、`partial` 或运行未正常结束返回 1，`verify` 的总体 `error` 和请求或工具错误返回 2。所有错误路径仍保留细分原因。校验修复组快照、范围、原文摘要及适用性。运行 `cargo test --workspace --test protocol`。

## 10 · 首版验收

**文件**：`tests/{harness,conformance,incremental_parity}.rs`、`tests/fixtures/`、`../../acceptance/p0.md`、`../../README.md`。本任务产出可重跑的验收记录，发布版本由两道门共同决定。

- [ ] 先重跑 Compiler oracle。对 C0 和 Go0 各准备一个显式清单和多文件示例，从空缓存执行任务 5 的人读 `build` 与 `run`，记录源码快照、`.utir` 摘要、退出码和语言结果。语法、类型与入口失败的构建应报告可定位诊断，退出非零并保持产物路径原状。篡改产物应在运行前被拒绝。运行 `cargo test --workspace --test compiler_oracle`。
- [ ] 在 `conformance` 给每个 P0 特性建立正例和边界反例。兼容 C11 且结果固定的用例与 Clang 或 GCC 差分。Go0 与能实际运行的 32 位 Go 参考目标差分，例如 Linux/386。P0 特有规则单独作黄金用例。参考工具链缺失时记录未执行并在发布环境补齐。运行 `cargo test --workspace --test conformance`。
- [ ] Compiler oracle 及语言符合性通过后，运行两条 Harness 脚本。C0 由外部补可见原型，再断言返回 256，CLI 退出仍为 0。Go0 由外部修复布尔实参与整型形参的错配，断言真实的跨文件范围、期望/实际、解释和指定函数结果。另用确定的语法修复候选覆盖原文摘要、整组应用与旧快照拒绝。每条路径从查询能力、项目约束及首次诊断开始，到全量/增量对照、查询、影响、build/run/verify 结束。运行 `cargo test --workspace --test harness`。
- [ ] 执行每语种至少 100 步固定种子编辑，对照全量结果并覆盖错误后恢复。重复 10 次比较稳定摘要。报告每语种已标注范围的诊断命中（≥95%）、可操作诊断（≥90%）、语义准确与完整性（100%）、规范符合和证据可追溯性（100%）。另用 30 次采样分别记录 CLI 与 Session 的暖增量/暖全量 p95，记录冷启动与重算，P0 门槛为正确的非零复用。结果记录本机和参考工具链、输入规模和采样条件。
- [ ] 写两门语言的最小项目和 CLI 快速入门，组织 5 位新用户完成独立编译与运行，按 M9 记录时间及失败原因。M8 的 Harness 指标以两条确定性脚本计算，模型 A/B 单列为产品实验。执行全套 Cargo 检查，汇总 Compiler oracle 与 Harness contract 的通过项和缺失项。

## 覆盖与发布

| 设计条目 | 计划任务 |
| --- | --- |
| S0，G1、M1 | 2–5、10 |
| S1/S2/S8，G1–G2，M1–M3 | 1–5、9、10 |
| S3/S4/S6，G2–G3，M2–M4 | 3–6、9、10 |
| S5，G3，M5–M6 | 8、10 |
| S7，G4，M7 | 2、5、7、9、10 |
| M8–M9 | 10 |
| G5/S9 | 3–5 的前端契约支撑接入，第三前端试验另立 P1 计划 |

优先完成任务 1，然后并行推进 2–4。先用任务 5 建立双语言 Compiler oracle 和普通 CLI 主路径，再集成语义和证据。任务 9 的 JSON 协议与任务 10 的 Harness contract 在 Compiler oracle 之后验收。两道发布门均通过后，确认同版本协议、能力和语言文档同步发布。
