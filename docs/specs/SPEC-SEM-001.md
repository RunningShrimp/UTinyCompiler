<!-- SuperProject template v0.1.0 -->
# [DEPRECATED 2026-12-03] SPEC-SEM-001：语义查询与直接影响

| 字段 | 值 |
|---|---|
| 需求 ID | P0-SEM |
| 状态 | G2 已确认，2026-12-01 |
| 验收人 | 编译器维护者 |
| 来源 | docs/product/prd/incremental-and-impact.md、docs/architecture/06-semantic-model.md |
| OMTM | 两语言确定性闭环通过率 |

## EARS

- AC-SEM-01：WHEN 请求位置、符号、类型、引用或直接调用查询，THEN 系统 SHALL 返回实体、事实、范围和来源快照。
- AC-SEM-02：WHEN 目标包含未解析、未计算、未覆盖或 ID 失配，THEN 系统 SHALL 返回相应状态而不伪造空结果。
- AC-SEM-03：WHEN 比较基线与当前快照，THEN impact SHALL 返回变化实体、直接反向调用候选和计算覆盖。
- AC-SEM-04：WHEN 基线不可用，THEN 系统 SHALL 返回 baseline_unavailable 并要求重新提供输入。

## Given-When-Then

### SEM-01 跨文件调用

- Given C0 或 Go0 项目含跨文件定义和调用
- When 查询 references 或 calls
- Then 返回稳定实体和源映射

### SEM-02 影响查询

- Given 当前快照和有效基线
- When 调用 impact
- Then 返回直接影响和依据

## 五层规格

- 战略层：降低 Harness 理解修改影响的成本。
- 范围层：符号、类型、引用、直接调用和直接影响。不承诺传递闭包。
- 结构层：HIR facts → query projection → impact comparator。
- 框架层：按相对路径、字节范围、实体种类和名称稳定排序。
- 表现层：N/A（无 UI）。

## 验收与追溯

验证命令：cargo test --locked --workspace --all-targets。语义查询精确率与召回率按 M4 记录。

## 0.3 修订草案（待人工批准，2026-12-03）

- 在保留既有单包直接调用与直接影响行为不变的前提下，新增一等公民依赖分析图（`utiny graph` 与扩展 `query dependencies`，支持 JSON v1 与 DOT 导出、SCC 环检测与拓扑分层）以及传递影响闭包查询（`impact --transitive`，返回直接变化、直接依赖与传递受影响集合及最短路径证据），详见 `SPEC-GRAPH-001` 与 `ADR-011`。
