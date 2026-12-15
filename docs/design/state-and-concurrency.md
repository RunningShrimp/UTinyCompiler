<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 状态与并发详细设计

## 状态机 ST-01 · Driver 请求

- 启用状态：D-E 启用
- 并发模型选型：不可变快照 + Session 内串行阶段。不同请求可共享只读缓存条目，条目发布使用临时文件加原子 rename。

| 当前状态 | 事件 | 守卫 | 下一状态 | 副作用 |
|---|---|---|---|---|
| received | validate_request | 参数和操作可识别 | captured | 生成输入错误或进入捕获 |
| captured | capture_sources | 字节稳定、路径合法 | parsed | 生成 SnapshotId |
| parsed | parse_and_bind | 词法、语法和声明阶段完成 | typed | 记录阶段覆盖 |
| typed | lower_and_facts | 类型与绑定通过 | verified | 生成事实和候选 IR |
| verified | run_or_evidence | 入口和预算有效 | completed | 记录运行和证据 |
| captured | capture_sources | 读取变化或缺失 | error | 不发布快照 |
| * | fatal_error | 内部错误或预算耗尽 | error | 记录原因，不伪造通过 |

非法迁移处理：返回 internal_error 或 input_error，保留 request_id，禁止静默忽略。验证：cargo test --locked --workspace --all-targets。

## 状态机 ST-02 · Cache entry

| 当前状态 | 事件 | 守卫 | 下一状态 | 副作用 |
|---|---|---|---|---|
| absent | compute | 输入和环境键完整 | building | 写同目录临时文件 |
| building | publish | 摘要和版本校验通过 | committed | 原子发布 |
| building | abort | 取消、异常或资源耗尽 | absent | 删除临时文件 |
| committed | read | 摘要、版本和字节身份匹配 | hit | 返回可复用结果 |
| committed | read | 损坏、过期或上下文失效 | rejected | 记录 miss 原因 |
| rejected | recompute | 源输入仍可用 | building | 不读取旧载荷 |
| committed | evict | 软上限或显式清理 | evicted | 删除条目 |

## 超时、重试与幂等

- 超时：UNKNOWN（P0 由调用方提供执行预算，未定义墙钟超时）。
- 重试策略：读取不稳定时重新捕获一次，仍不稳定返回 input_unstable；缓存损坏按 miss 重算一次。
- 幂等键：输入快照摘要 + profile + target + 阶段版本 + 依赖环境摘要。
- 错误路径：任何读取、序列化、原子发布和校验异常都返回结构化 error，并删除未完成临时条目。

## 共享可变状态

- 共享状态：CLI 解析缓存单条最多 4 MiB、目录软上限 64 MiB；Session 只保留最近两份已提交分析基线。
- 同步策略：条目按键原子发布，读取者只接受完整摘要匹配的文件；Session 在请求边界串行更新；并发 miss 不发布半成品。
- 失效句柄：基线不在最近两份中时返回 baseline_unavailable，并要求重新提供源输入。
- 防御式断言：ASSERT-CACHE-01，失败时报告 cache_miss_reason 并强制全量。

验证：cargo test --locked --workspace --all-targets 且 grep -q 状态迁移表 ./state-and-concurrency.md。
