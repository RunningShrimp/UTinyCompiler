<!-- SuperProject template v0.1.0 -->
# 编译器可观测性

P-D 已启用。事件命名必须命中 docs/product/metrics-tree.md，不新增独立指标树。

| 事件 | 指标树对应项 | 触发时机 | 属性 |
|---|---|---|---|
| compiler_oracle.completed | Compiler oracle 通过率 | C0/Go0 Compiler oracle 完成 | language, test_id, snapshot_id, status, evidence_ref |
| harness_contract.completed | Harness contract 通过率 | C0/Go0 Harness 脚本完成 | language, script_id, snapshot_id, status, evidence_ref |
| diagnostic.located | 诊断定位 | 有主范围的编译诊断产生 | language, code, stage, snapshot_id, span_present |
| diagnostic.actionable | 诊断可操作性 | 诊断包含约束、根因和下一步 | language, code, constraint_id, suggestion_level |
| incremental.parity_checked | 增量等价 | 增量与强制全量对照完成 | language, changed_files, reused_stages, parity_status |
| semantic.query_checked | 语义查询 | 查询结果完成并记录覆盖 | language, query_kind, snapshot_id, coverage_status |
| evidence.trace_checked | 证据引用 | 证据引用完成解析 | operation, snapshot_id, artifact_digest, trace_status |

## 结构化信号

日志使用 JSON 行，至少含 trace_id、span_id、level、event、request_id 和 snapshot_id。事件属性不包含完整源码、密钥或 PII。指标使用事件名对应的产品指标，追踪覆盖 capabilities → build → run → verify 和 Harness contract 脚本。

验证：rg -n 'compiler_oracle.completed|harness_contract.completed|diagnostic.located|diagnostic.actionable|incremental.parity_checked|semantic.query_checked|evidence.trace_checked' docs/product/metrics-tree.md docs/coding/observability.md。
