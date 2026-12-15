# 验证证据

证据记录编译器对哪一份不可变输入完成了哪些检查，以及每项检查的观察结果。程序员可据此追溯检查、构建、IR 校验和解释执行，Agent Harness 可读取同一记录的结构化结果并结合自身的业务断言。

## 数据模型

~~~json
{
  "schema_version": "verification.v1",
  "snapshot_id": "sha256:example",
  "compiler_version": "utiny-0.1.0",
  "language_profile": "c0-safe/0.1",
  "manifest_digest": "sha256:manifest",
  "target": "utiny-vm32-v1",
  "invocation": {"operation": "verify", "argv": ["verify", "project.json"], "arguments_digest": "sha256:args"},
  "checks": [
    {"id": "frontend", "required": true, "status": "passed", "evidence_refs": ["ev:frontend"]},
    {"id": "case.sum", "required": true, "status": "not_run", "reason": "cancelled_before_start"}
  ],
  "outputs": [],
  "uncovered": ["case.sum"],
  "overall_status": "partial"
}
~~~

上例省略部分字段。每项检查包含 `id`、`status`、`required`、`dependencies`、`coverage`、`reason` 和 `evidence_refs`。计划使用唯一检查 ID，并固定规则、用例、输入和覆盖范围。CLI 保存规范化命令、参数和计划摘要，库调用保存操作及等价类型化参数。工具身份含版本、可区分的构建标识和解释器版本。

| 检查状态 | 语义 |
| --- | --- |
| `passed` | 对指定覆盖完整执行且符合判定 |
| `failed` | 已执行并观察到规则违反或断言失败 |
| `not_run` | 计划记录该项，但尚未执行、被跳过或能力不支持，给出原因 |
| `blocked` | 所需阶段或检查未通过，记录依赖 ID |
| `cancelled` | 已启动后被取消，保留已取得的覆盖 |
| `error` | 该检查因工具错误、预算耗尽或产物不可读而无法判定，分别给出原因 |

聚合按以下顺序。无检查选择时为 `not_requested`。任一必需项 `failed` 时为 `complete_fail`，即使它阻塞后续检查，后续项仍显示 `blocked`。否则有必需项 `error` 时为 `error`。至少有一项必需检查且全部必需项通过时为 `complete_pass`。其他非空计划为 `partial`。可选失败仍在清单上显示，整体通过仅覆盖计划声明的必需项。

P0 检查包括词法及解析、名称解析、类型、目标绑定、构建、IR 校验、显式启用的不可达基本块规则和指定解释器用例。不可达规则以 CFG 中入口到块的图可达性为准，报告已检查函数及提示，无路径敏感推断。提示保留在证据中，默认不阻止该规则通过。用例使用固定入口、类型化输入、期望值或语言故障断言。期望故障的检查可通过，原始运行结果仍为故障。资源耗尽和工具错误不得满足语言故障断言。P1 再扩展过程内静态分析和基于影响的测试选择。

每个输出保存内容摘要、种类、来源快照、上下文、工具命令或参数摘要及验证状态。可执行 IR 产物含格式与目标版本、快照清单摘要、指令、必要来源和内容摘要。加载时先校验期望摘要、兼容性和结构。未执行、阻塞依赖、限制、无测试和未覆盖范围均列出。选择执行测试但没有匹配用例时，该检查为 `not_run` 并给出原因。证据绑定实际读取的字节与参数，历史结果只能以原快照引用。

普通编译器主路径先通过 Compiler oracle，Harness contract 再验收这些执行状态和证据能否通过集成接口追溯。`complete_pass` 只能证明计划内声明的必需检查通过。任务规划、应用编辑、外部测试编排和权限隔离由宿主负责。
