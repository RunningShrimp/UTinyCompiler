<!-- SuperProject template v0.1.0 -->
# SPEC-CHECK-001：`rustc` 级严格静态检查与精炼诊断反馈矩阵

| 字段 | 值 |
|---|---|
| 需求 ID | P5-STRICT-CHECK（M0–M3） |
| 状态 | M0 已批准（2026-12-03） |
| 验收人 | 用户与编译器架构师 |
| 来源 | 纯编译器回归裁决（2026-12-03）、`SPEC-DIAG-001`、`SPEC-FEEDBACK-001`、`ADR-015` |
| 发布门 | Compiler Oracle + Diagnostics Quality Oracle + Incremental/Parallel Parity + SPI Contract |
| 技术约束 | Rust 2024（≥ 1.85）、纯 `std` + 既有 4 依赖（`serde`/`serde_json`/`sha2`/`rayon`）零新增、纯 ASCII 确定性渲染、字节级一致、零 Agent/Harness/Loop 协议字段 |

## EARS

- **AC-CHK-01（控制流与确定性初始化检查）**：WHEN 非 `void` 函数存在未返回值的控制流路径、或读取明确未初始化/仅部分分支初始化的局部变量、或存在不可达语句/常量分支条件，THEN 编译器 SHALL 按下表严格检查矩阵发射精确的 `error` 或 `warning`，主范围定位到触发点，关联范围指向函数返回类型签名或变量声明处，并在多错误恢复模式下不产生下游毒化噪声。
- **AC-CHK-02（未使用符号检查与 `--deny-warnings` 升格）**：WHEN 源码包含未使用局部变量、未使用形参、未使用导入/头文件或仅写未读变量，THEN Go1 SHALL 按 Go 语言规范将未使用局部变量与未使用导入报为 `error`（忽略 `_` 空白标识符），C11 与 `minilang` SHALL 报为 `warning`（尊重 `(void)x;` 或 `_` 前缀抑制）；WHEN 用户传入 `--deny-warnings`，THEN 所有 `warning` SHALL 升级为 `error` 并阻止 `.utir` 产物发布。
- **AC-CHK-03（严格类型、数值与接口/跨模块检查）**：WHEN C11 出现隐式窄化截断、有符号/无符号混算比较、常量溢出、浮点转整型精度丢失或 `switch` 缺 `default`/非意图 fallthrough，OR Go1 出现类型不匹配、无类型常量溢出、不可比较类型作 map 键/`==` 或结构体未满足接口，THEN 编译器 SHALL 给出精确的 `expected`/`actual` 对比；Go1 接口缺失 MUST 逐一列出缺失的方法名与签名差异，同时标注接口定义与结构体声明两处源码。
- **AC-CHK-04（内存、指针、边界与并发静态检查）**：WHEN 编译期静态检测到明显空指针解引用、C11 返回局部栈变量地址逃逸（`&local`）、常量数组/切片下标越界、常量除零/取模、C `const` 写违规/限定符丢弃、Go 单向通道误收发或向明显已关闭通道发送，THEN 编译器 SHALL 在编译期直接拦截并报 `error`（不延迟到运行期）；运行期 VM 故障继续以同等 `rustc` 风格源码片段定位。
- **AC-CHK-05（拼写纠错与克制可行动提示）**：WHEN 名称绑定失败且当前可见作用域中存在编辑距离 ≤ 2（且不超过标识符长度一半）的候选符号，THEN 编译器 SHALL 附带 `help: a local variable / function / field with a similar name exists: '<cand>'` 并关联候选符号声明位置；无确切依据时绝不猜测或伪造修复建议。
- **AC-CHK-06（四种确定性输出格式与 100% `--explain` 覆盖）**：WHEN 用户通过 `utiny check/build/run` 指定 `--error-format=short|human|json|json-compact`（默认 `human`）或调用 `utiny --explain CODE`，THEN 系统 SHALL 输出严格确定性的纯编译器诊断（`json` 严格符合 `diagnostic-json.schema.json`，零 `request_id`/`coverage`/`action_plan`/`loop_delta`/`stop_signal`/`next_actions` 字段；`json-compact` 为机器可读紧凑格式——其余字段与 `json` 完全一致、`rendered` 置为空串、超限截断以 `N-DIAG-TRUNCATED` note 行表达，且同样零协议字段），且所有已定义错误码与警告码在 `utiny --explain CODE` 中覆盖率达到 100%。
  - 修订 2026-12-09：`--error-format` 格式集由三种扩为四种（新增 `json-compact`），来源：`docs/architecture/post-adr-018-ai-optimization-dag.md` T18（M0 批准 DAG 的落地同步，验收行为不收紧）。
- **AC-CHK-07（多错误并行与增量字节级等价）**：WHEN 含多错误/多警告的项目分别以 `--jobs 1/2/4/8`、冷全量 `--full` 与跨进程暖增量（含 `--deny-warnings`）编译检查，THEN `short`/`human`/`json` 三种格式的诊断输出与退出码 SHALL 逐字节完全一致。

## `rustc` 级严格静态检查矩阵（M2 冻结清单）

| 类别 | 诊断码 | 适用语言 | 默认级别 | `--deny-warnings` 升格 | 主范围 / 关联范围 | 说明与触发条件 |
|---|---|---|---|---|---|---|
| 控制流 | `E-CHECK-MISSING-RETURN` | C11 / Go1 / `minilang` | `error` | N/A（恒为 error） | 主：函数闭合 `}`；关：函数返回类型签名 | 非 `void` 函数存在未返回值路径 |
| 初始化 | `E-CHECK-UNINIT-READ` | C11 / `minilang` | `error` | N/A（恒为 error） | 主：读取变量处；关：变量声明处与未初始化分支 | 读取明确未初始化或仅部分分支初始化的局部变量（Go 具零值语义不误报） |
| 控制流 | `W-UNREACHABLE-CODE` | C11 / Go1 / `minilang` | `warning` | `error` | 主：死语句首行；关：前驱 `return`/`break`/`continue`/`goto` | 终止语句之后的不可达语句 |
| 控制流 | `W-CONST-CONDITION` | C11 / Go1 / `minilang` | `warning` | `error` | 主：条件表达式 | `if`/`while` 永真/永假常量条件（`while (1)` / `for (;;)` 惯用法豁免） |
| 死代码 | `E-GO1-UNUSED-LOCAL` | Go1 | `error` | N/A（Go 规范要求） | 主：变量声明标识符 | 声明但从未读取的局部变量（`_` 豁免） |
| 死代码 | `E-GO1-UNUSED-IMPORT` | Go1 | `error` | N/A（Go 规范要求） | 主：`import` 路径字符串 | 导入但未使用的包（空白导入 `_` 豁免） |
| 死代码 | `W-UNUSED-LOCAL` | C11 / `minilang` | `warning` | `error` | 主：变量声明标识符 | 声明但从未读取的局部变量（`(void)x;` 与 `_` 前缀豁免） |
| 死代码 | `W-UNUSED-PARAM` | C11 / `minilang` | `warning` | `error` | 主：形参声明标识符 | 函数体内未使用的形参（`(void)p;` 与 `_` 前缀豁免） |
| 死代码 | `W-WRITE-ONLY-LOCAL` | C11 / Go1 / `minilang` | `warning` | `error` | 主：最后一次写入处；关：声明处 | 仅被赋值从未被读取的局部变量 |
| 死代码 | `W-UNUSED-INCLUDE` | C11 (`c11/0.3`) | `warning` | `error` | 主：`#include` 指令行 | 引入但未提供任何被引用符号/宏/类型的用户头文件 |
| 数值/类型 | `W-C11-IMPLICIT-NARROWING` | C11 | `warning` | `error` | 主：窄化表达式；关：目标声明类型 | 宽整型→窄整型或浮点→整型隐式截断（如 `int64 -> int32`、`double -> int`，显式强转豁免） |
| 数值/类型 | `W-C11-SIGN-COMPARE` | C11 | `warning` | `error` | 主：比较运算符 | 有符号与无符号整型直接比较（非负常量字面量豁免） |
| 数值/类型 | `E-CHECK-CONST-OVERFLOW` | C11 / Go1 / `minilang` | `error` | N/A | 主：常量表达式 | 编译期可判定的整型常量算术溢出或超出目标类型表示范围 |
| 数值/类型 | `W-C11-SWITCH-DEFAULT` | C11 | `warning` | `error` | 主：`switch` 关键字 | `switch` 语句缺少 `default:` 分支（完整覆盖枚举全部变体时豁免） |
| 数值/类型 | `W-C11-SWITCH-FALLTHROUGH` | C11 | `warning` | `error` | 主：下一 `case`/`default` 标签；关：上一非空分支末句 | 非空 `case` 分支未以 `break`/`return`/`goto` 结束且无 `/* fallthrough */` 注释 |
| 类型/接口 | `E-TYPE-INTERFACE-IMPL` | Go1 | `error` | N/A | 主：转换/赋值处；关：接口定义处 + 结构体声明处 | 逐一列出缺失的方法名，或指出同名方法的期望/实际参数与返回签名差异 |
| 类型/绑定 | `E-BIND-UNDEFINED` / `E-C11-DECLARATION` / `E-GO1-BIND` | C11 / Go1 / `minilang` | `error` | N/A | 主：未定义标识符；关：相似候选声明处（编辑距离 ≤ 2） | 未声明符号报错并附带克制的拼写纠错 `help:` |
| 跨模块 | `E-IMPORT-UNEXPORTED` / `E-LINK-*` / `E-DEP-CYCLE` | C11 / Go1 / `minilang` | `error` | N/A | 主：导入/调用点；关：符号定义处或完整环路节点 | 精确指出未导出定义、跨模块签名冲突与完整环路径 |
| 内存/指针 | `E-CHECK-ESCAPING-LOCAL` | C11 | `error` | N/A | 主：`return &local` 表达式；关：局部变量声明处 | 编译期禁止返回局部非 `static` 栈变量（含局部数组）地址 |
| 内存/指针 | `E-CHECK-NULL-DEREF` | C11 / Go1 | `error` | N/A | 主：解引用/成员访问表达式；关：`NULL`/`nil` 赋值声明处 | 编译期静态捕获字面或明显 `NULL`/`nil` 指针直接解引用 |
| 内存/边界 | `E-CHECK-ARRAY-BOUNDS` | C11 / Go1 | `error` | N/A | 主：下标表达式；关：数组声明处 | 编译期静态捕获常量负下标或 `index >= len` 越界访问 |
| 数值/安全 | `E-CHECK-DIV-ZERO` | C11 / Go1 / `minilang` | `error` | N/A | 主：`/` 或 `%` 运算符 | 编译期静态捕获常量 `0` 除数或取模 |
| 内存/限定 | `E-TYPE-CONST-WRITE` / `E-TYPE-QUALIFIER-DISCARD` | C11 | `error` | N/A | 主：赋值/转换表达式；关：`const` 声明处 | 写入 `const` 对象或隐式丢弃指针 `const` 限定符 |
| 并发 | `E-CHECK-CHAN-CLOSED-SEND` / `E-TYPE-CHAN-DIR` | Go1 | `error` | N/A | 主：`ch <- v` 发送点；关：`close(ch)` 或通道声明处 | 单向通道误收发，或同控制流路径上明显已 `close(ch)` 后继续发送 |

## Given-When-Then

### CHK-01：控制流缺失返回 + 不可达代码 + 未使用变量（多错并行恢复）
- Given 一个 Go1 文件在 `sign(x int) int` 末尾缺少 `return`、在 `helper` 中包含 `return 1` 后的不可达语句且存在未使用局部变量 `unused`
- When 执行 `utiny check --manifest project.json --error-format human`
- Then 单次编译报告 `error[E-CHECK-MISSING-RETURN]`、`error[E-GO1-UNUSED-LOCAL]` 与 `warning[W-UNREACHABLE-CODE]`，退出码为 1，结尾打印 `error: aborting due to 2 previous errors; 1 warning emitted` 与 `utiny --explain` 提示。

### CHK-02：C11 栈指针逃逸、未初始化读取与 `--deny-warnings`
- Given 一个 C11 文件包含 `int *bad(void) { int x = 1; return &x; }` 及未初始化读取 `int y; return y;`
- When 执行 `utiny check`
- Then 报告 `E-CHECK-ESCAPING-LOCAL`（关联 `int x = 1`）与 `E-CHECK-UNINIT-READ`（关联 `int y`）；若文件仅含 `W-UNUSED-LOCAL`，默认返回退出码 0 并输出 warning，传入 `--deny-warnings` 后升级为 error 且退出码为 1、不发布 `.utir`。

### CHK-03：Go 接口方法缺失精确对比与拼写纠错
- Given Go 结构体 `Dog` 实现了 `Speak() int` 但接口 `Speaker` 要求 `Speak() string` 与 `Name() string`，且某函数误写变量名 `cont`（实际声明为 `count`）
- When 执行 `utiny check --error-format json`
- Then 输出逐行纯诊断 JSON（严格匹配 `diagnostic-json.schema.json`，不含 `request_id`/`action_plan` 等编排字段），`E-TYPE-INTERFACE-IMPL` 列出缺失 `Name() string` 与 `Speak` 签名差异，`E-GO1-BIND` 附带 `help: a local variable with a similar name exists: 'count'`。

## 五层规格

- 战略层：让 `UTinyCompiler` 回归纯粹严肃的多语言本地编译器定位，以 `rustc` 级严格静态检查与零噪声诊断替代所有 Agent 专用编排接口。
- 范围层：控制流/初始化/死代码/数值/类型/接口/内存/指针/并发静态检查、`short`/`human`/`json` 三格式确定性输出、`--explain CODE` 与 `--deny-warnings`；不做任何 Harness/Loop/Overlay/Query/ActionPlan/MCP/LSP 接入协议。
- 结构层：`Frontend (C11/Go1/MiniLang) -> StaticCheckPass + DiagnosticBag (poison/dedup/rank) -> Pure Diagnostic Renderer (short|human|json) & ExplainCatalog`。
- 框架层：纯 Rust 2024 `std` + 既有 4 依赖；`diagnostic-json.schema.json` 为唯一机器可读诊断契约。
- 表现层：CLI 纯 ASCII 终端渲染（`short` / `human` / `json`）。

## 验收与追溯

- 验证命令：`cargo test --locked --workspace --all-targets`、`cargo test --locked --workspace --test compiler_cli`、`cargo test --locked --workspace --test compiler_oracle`、`cargo test --locked --workspace --test rustc_diagnostics_parity`、`cargo test --locked --workspace --test frontend_spi_contract`、`cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`、`bash scripts/self-check.sh`。
- 验收测试 ID：`TEST-CHK-FLOW-01`、`TEST-CHK-UNINIT-01`、`TEST-CHK-UNUSED-01`、`TEST-CHK-C11-STRICT-01`、`TEST-CHK-GO1-IFACE-01`、`TEST-CHK-MEM-CONC-01`、`TEST-CHK-TYPO-01`、`TEST-CHK-JSON-EXPLAIN-01`、`TEST-CHK-PARITY-01`。
