# 面向 Agent 的编译器接口

UTinyCompiler 的首要交付是可独立使用的 C0、Go0 编译器。普通 CLI 和同进程 Rust 库先支持人类与 CI 完成检查、构建、运行和失败定位，Agent 接口把同一编译事实稳定地暴露给 Harness。CLI 和 Rust 库共享 Driver。以下名称为操作标识，命令拼写可以在获批后的计划中冻结。P0 的全部操作支持单响应 JSON，P1 可增加 JSONL 顺序事件与终结记录。P0 消费者可忽略同协议主版本中新加的可选字段和未知枚举值。新增字段不得改变现有含义，破坏兼容时升级主版本。Rust 库按同发行系列提供相同语义的类型化调用。

## 编译器主路径

从空缓存和显式项目清单运行 `build` 生成校验通过的 `utiny-vm32-v1` 产物，再用 `run` 解释执行。也可单独用 `check` 查看源码诊断。源代码、入口或 IR 校验失败时，`build` 退出非零且不发布本次产物。已有产物未通过完整性检查时，`run` 退出非零且不执行。人读模式是 CLI 的默认使用方式，`--format json` 为 Harness 和 CI 提供同一操作的机器输出。

| 操作 | 场景 / 输入 | 输出与编译深度 | 增量、快照与失败 |
| --- | --- | --- | --- |
| `capabilities` | 使用前查询。语言、规范版本、虚拟目标或操作筛选 | 支持状态、特性与规则 ID、限制及解释；无需项目或编译 | 绑定工具标识。未知语言或目标返回候选版本与分类诊断 |
| `project.inspect` | 创建或检查项目。根目录、清单 | 文件、语言、入口政策、有效目标、规则来源；只需捕获并验证输入 | 不需要分析缓存。绑定捕获到的快照，清单、路径或选项失败返回位置和输入错误 |
| `check` | 获取代码诊断。当前项目、可选基线及全量模式 | 词法、解析、声明、解析名、类型和绑定。无需可执行入口和 IR | 支持增量。返回快照、覆盖、复用及回退原因，错误时可保留局部事实 |
| `build` | 构建可运行程序。当前项目 | 完整 check、入口检查、lowering、IR 校验及产物；不执行 | 使用相同增量边界。错误、缺入口或校验失败时，无本次产物 |
| `run` | 执行已构建产物。IR 包、期望摘要或快照、可选预算 | 语言结果、故障或限额及位置；无需再编译，须校验包 | 每次执行并绑定产物实际来源。版本不兼容、摘要不符或预算异常给出分类结果 |
| `diagnostic.explain` | 解释错误或查看替代。稳定码或解释 ID、语言版本 | 规则、适用范围、示例和替代；无需编译 | 仅查规则时绑定工具，给定诊断实例则检查快照；未知 ID 显式返回 |
| `symbol / type / references / calls / dependencies` | 理解源码。快照及位置或不透明 ID、方向和范围 | 定义、引用、类型、事实边与源映射；按需运行前端 | 支持复用。不存在、未解析、未覆盖、ID 失配是不同结果 |
| `impact` | 估计修改范围。基线与当前输入或有效会话句柄 | 变化实体、直接调用候选与依据；无需 IR | 返回两个快照和计算覆盖。无法还原基线时返回 `baseline_unavailable` |
| `verify` | 验证修复。当前项目、检查计划、用例与预算 | 按检查需要编译、使用 CFG 或运行程序，返回报告和产物 | 支持编译阶段复用，运行用例重新执行。失败及未执行分别记录 |

所有操作使用共同的结果信封，字段至少包括 `schema_version`、`operation`、`request_id`、`status`、`compiler_identity`、`snapshot_id`、`coverage`、`diagnostics` 和操作数据。无需项目或捕获失败时 `snapshot_id` 为空。状态使用 `ok`、`failed`、`partial` 或 `error`，细节来自操作数据。机器模式 stdout 只写 JSON，日志进 stderr。CLI 退出码 0 表示请求成功，1 表示编译、运行或验证未满足请求，2 表示输入请求或工具故障。C0 程序的返回值独立报告。

能力表使用 `supported`、`recognized_unsupported` 与 `outside_profile`，指明规范版本、适用语言与目标、拒绝/约束 ID、典型示例。不存在的稳定 ID 返回 `unknown`。项目有效约束来自语言配置、目标限制和显式清单，逐条返回来源。目标与清单冲突报错。P0 不接受从隐式环境或目录扫描覆盖清单。

类型扩展继续复用这张能力表，并为每个类型能力增加 `type_id`、`source_status`、`type_check_status`、`ir_status`、`vm_status`、`constraint_ids`、`dependencies`、`examples` 和 `acceptance_ids`。计划中的 C0 `float` 与 Go0 `float32` 在 IR 中统一为 canonical `f32`。固定数组和命名结构体在通过 P1 验收前保持 `recognized_unsupported` 或 `outside_profile`，不提前声明为 `supported`。完整矩阵见[类型系统扩展范围与能力矩阵](./10-type-system-extension.md)。

## 诊断契约

借鉴 rustc 的主范围、关联标签、帮助和建议等级。每条记录包含稳定 `code`、`category`、`severity`、`stage`、人读 `message`、主 `primary`、关联 `related`、类型化 `expected` 与 `actual`、`constraint_id`、`help`、`note`、`suggestions`、`alternatives`、`explain_id` 和 `next_actions`。无适用字段返回 null 或空列表。语法恢复诊断可引用主错误，消费方无需从文本推断级联关系。

| 分类 | 例子 | 行动 |
| --- | --- | --- |
| `user_source` | 类型不符、名称不存在、语法错误 | 定位当前源码和对应规则 |
| `unsupported_feature` | 识别到合法语法形状的 Go `range` 或 C 指针 | 查询特性与子集内替代 |
| `compiler_limitation` | 受支持的超大精确常量达到编译资源上限 | 报告限额、受影响范围和可调整输入 |
| `project_config` | 同一文件重复、Go 文件混包或入口配置失配 | 定位或标注清单字段与来源 |
| `target_limitation` | 请求不支持的虚拟目标或 ABI 能力 | 返回支持的目标与限制 |
| `internal_error` | 内部不变量或生成 IR 校验失败 | 报告阶段和复现上下文 |

示例的相关范围沿用主记录的快照标识。字节区间均为 UTF-8 原始字节的半开区间，插入点可为零宽。未取得源码或没有精确范围时，显式给出缺失原因。C0/Go0 规则解释可通过稳定 ID 查询。

```json
{
  "code": "E-TYPE-ARGUMENT",
  "category": "user_source",
  "severity": "error",
  "stage": "type_check",
  "message": "expected int, found bool",
  "snapshot_id": "sha256:example",
  "primary": {"file": "main.go", "start": 42, "end": 46},
  "related": [{"file": "math.go", "start": 20, "end": 23, "label": "parameter type"}],
  "expected": {"kind": "type", "value": "int"},
  "actual": {"kind": "type", "value": "bool"},
  "constraint_id": "go0.call.argument-type",
  "help": ["pass a value of type int"],
  "note": ["the profile does not implicitly convert bool to int"],
  "suggestions": [],
  "alternatives": [{"text": "Choose an int expression that represents the intended argument."}],
  "explain_id": "type.argument",
  "next_actions": [{"kind": "inspect", "target": "parameter"}]
}
```

每个编辑候选包括适用性等级 `machine_applicable`、`maybe_applicable` 或 `manual_only`，以及基准快照、编辑组、原片段摘要和前置条件。编辑组范围不可重叠。编译器可给出确定的语法修复候选。Harness 在相同快照上验证前置条件后整组应用，修改结果需重新检查。语义意图无法判定时给替代说明，不给可机械应用的文本。

类型错误的复验必须产生新的 `snapshot_id`。类型规则版本、类型表摘要和数值语义版本属于结果上下文，不能由 Agent 从旧诊断文本推断。浮点实参传给整数形参的完整人读、JSON 和 JSONL 样例见[类型诊断与复验样例](./type-diagnostic-examples.md)。

## 反馈闭环

```mermaid
sequenceDiagram
  participant A as 外部 Harness
  participant C as UTinyCompiler
  A->>C: 查询能力与项目约束
  A->>C: 检查快照 A
  C-->>A: 诊断、覆盖与修改候选
  Note over A: 验证前置条件并编辑
  A->>C: 检查快照 B 与基线 A
  C-->>A: 新诊断、已知影响和复用
  A->>C: 验证快照 B 的指定计划
  C-->>A: 检查状态、证据与未覆盖项
```

Harness 对新快照执行显式验收并保留自身业务判断。完整图见[反馈闭环](./diagrams/agent-feedback-loop.mmd)。诊断设计参考 [Rust JSON 输出](https://doc.rust-lang.org/rustc/json.html)及 [Rust 编译器诊断指南](https://rustc-dev-guide.rust-lang.org/diagnostics.html)。
