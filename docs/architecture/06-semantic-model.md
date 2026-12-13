# 语义模型与查询

语义模型保存编译器在当前快照真实计算出的来源事实，供查询、影响分析和验证引用。它不替 Harness 组织上下文，也不推测未执行范围。

## 节点、事实和边

~~~mermaid
flowchart LR
  F[File] --> U[Unit or package]
  U --> D[Declaration]
  D --> T[Type]
  R[Reference] --> D
  N[Typed node] --> T
  C[Caller] -->|direct_call| D
  D -->|contains| N
  U -->|binds| U2[Unit]
~~~

图中连接表明每项查询可沿实体和边回到来源。独立[语义数据流图](./diagrams/semantic-data-flow.mmd)补充了从 AST 到 HIR、查询和影响报告的派生过程。

P0 节点包括文件、C0 翻译单元、Go0 包、函数、参数、局部、类型、表达式、语句和可执行入口。边包括 declares、contains、reference、type_use、direct_call 及 C0 的 binds。每条边保存来源、快照、产生阶段、解析状态和覆盖。静态语法中存在的短路右侧调用保留为 direct_call，它不等于这次执行一定到达。

事实模型区分语言专属类型规则与共享事实字段。C0 的 int 条件在前端插入 truthy 和比较结果转换，Go0 不允许整数条件。共享模型只接收已经消解的类型和调用，避免把语言差异拖到解释器。

## 查询输入与结果

输入为 snapshot_id + source_range 或只对当前查询范围有效的不透明 ID。ID 不跨快照承诺稳定。范围使用相对文件路径与 UTF-8 字节半开区间。

~~~text
QueryResult {
  snapshot_id
  coverage { files, stages, language_rules }
  items []
  unknown [{ reason, scope }]
}
~~~

definition、references、type 和 calls 要求其依赖阶段成功。未解析、未计算、超出范围、不存在和 ID 失配分开返回。结果按文件、字节位置、实体种类和限定名确定排序，剔除请求 ID、耗时和内部节点编号。

## 影响范围

跨快照匹配优先使用文件相对路径、实体种类和限定名，签名用于判定变化。匹配不唯一时返回 ambiguous，无法匹配的实体分别报告新增或删除。P0 取变化实体在两份快照中已知 direct_call 反向边的并集，并列出受声明环境变化直接影响的单元。传递调用闭包、字段级数据流与路径敏感分析在 P1/P2 评估。

报告分开记录：

| 维度 | 含义 |
| --- | --- |
| changed / unaffected / unknown | 两个快照的事实比较 |
| recomputed / reused | 当前请求的调度轨迹 |
| direct_callers | 静态直接调用候选，不承诺行为一定变化 |
| coverage | 文件、规则、阶段和绑定完整性 |

缺少基线内容、项目清单变化、声明绑定不完整或错误覆盖不足时，不返回空影响。可返回保守整目标候选并标注 unknown 或 partial。仅有快照 ID 不代表可以恢复旧源码。

## 语义资产的验收

固定正例、负例、改名、遮蔽、C0 原型、Go0 同包、多文件删除和错误后恢复，比较增量与强制全量的规范化事实。查询准确率只对有完整人工标注的范围统计。错误快照可返回已解析局部事实，但所有局限需进入覆盖。
