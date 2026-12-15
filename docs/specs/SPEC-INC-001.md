<!-- SuperProject template v0.1.0 -->
# SPEC-INC-001：增量结果等价与缓存

| 字段 | 值 |
|---|---|
| 需求 ID | P0-INC |
| 状态 | G2 已确认，2026-12-01 |
| 验收人 | 编译器维护者 |
| 来源 | docs/product/prd/incremental-and-impact.md、docs/architecture/07-incremental-analysis.md |
| OMTM | 两语言确定性闭环通过率 |

## EARS

- AC-INC-01：WHEN 当前输入与基线满足缓存键和声明环境要求，THEN 系统 SHALL 报告命中阶段及来源。
- AC-INC-02：WHEN 文件字节、profile、目标、声明环境或依赖失效，THEN 系统 SHALL 失效受影响阶段并报告原因。
- AC-INC-03：WHEN 执行增量检查，THEN 规范化诊断、事实、IR、运行值和证据 SHALL 与强制全量结果逐步等价。
- AC-INC-04：WHEN 缓存条目损坏、并发不可读或版本不符，THEN 系统 SHALL 按 miss 回退且不得发布未完成条目。

## Given-When-Then

### INC-01 错误后修复

- Given 一个先有错误后被修复的编辑序列
- When 逐步执行增量与全量对照
- Then 每步结果等价
- And 输出重算和复用原因

### INC-02 缓存损坏

- Given 一个截断缓存条目
- When 再次执行检查
- Then 回退到全量并产生新有效条目

## 五层规格

- 战略层：支持连续 Agent 修改并保持正确性。
- 范围层：文件级解析缓存和 Rust Session 复用。不做未经基准证明的持久化语义缓存。
- 结构层：snapshot → keys → invalidation → reuse/recompute → parity.
- 框架层：原子发布、大小上限、确定性淘汰、命中和回退轨迹。
- 表现层：N/A（无 UI）。

## 验收与追溯

验证命令：cargo test --locked --workspace --all-targets。每语言至少 100 步编辑序列，按 M5/M6 记录。

## 0.3 修订草案（待人工批准，2026-12-03）

- 承接并扩展为跨进程细粒度持久化增量缓存（见 `SPEC-GRAPH-001` 与 `ADR-011`）：磁盘缓存扩展至预处理快照、`InterfaceDigest`、经校验的 `.utmod` 模块 IR 与预编译虚拟标准库 `.utlib`；实现依赖图 Early Cutoff 早截断；默认磁盘配额由 `64 MiB` 提升至 `512 MiB`（可配置）并解除单快照 4096 函数体硬上限；并发写入采用原子临时文件重命名，确保任意 `--jobs N` 与 `--full --jobs 1` 字节级等价。`0.1`/`0.2` 原有缓存行为与测试零回归。
