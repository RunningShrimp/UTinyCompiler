<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 模块详细设计

## 模块 MC-01 · Source / Project

- 所属限界上下文：Source / Project
- 模块职责边界：读取显式清单，捕获稳定字节快照，拒绝路径穿越、符号链接、重复物理文件和不稳定读取。
- 启用状态：D-A 启用

| 类名 | 职责 | 协作者 | 对应测试 ID |
|---|---|---|---|
| ProjectInput | 验证 profile、目标和清单 | Diagnostic、Snapshot | TEST-CAP-01 |
| Snapshot | 对排序后的源码字节计算摘要 | ProjectInput、Evidence | TEST-CAP-02 |

## 模块 MC-02 · Frontends

- 所属限界上下文：Frontend C0 / Frontend Go0
- 模块职责边界：各自完成词法、语法、声明环境、类型检查、带来源 HIR 和 IR lowering，不依赖 CLI。

| 类名 | 职责 | 协作者 | 对应测试 ID |
|---|---|---|---|
| C0Frontend | C0 翻译单元可见性、checked 算术和 CFG lowering | Source、Diagnostic、IR | TEST-C0-01 |
| Go0Frontend | Go0 同包预收集、布尔类型和回绕语义 | Source、Diagnostic、IR | TEST-GO0-01 |

## 模块 MC-03 · Semantic Facts

- 所属限界上下文：Semantic Facts
- 模块职责边界：从 HIR 投影声明、符号、类型、引用、直接调用和来源映射，返回覆盖状态。

| 类名 | 职责 | 协作者 | 对应测试 ID |
|---|---|---|---|
| FactIndex | 建立稳定可查询事实索引 | C0Frontend、Go0Frontend | TEST-SEM-01 |
| ImpactAnalyzer | 比较基线与当前事实，计算直接反向调用影响 | FactIndex、Snapshot | TEST-SEM-02 |

## 模块 MC-04 · Shared IR / VM

- 所属限界上下文：Shared IR / VM
- 模块职责边界：验证类型化 CFG、来源、槽初始化、调用和终结块，并在预算内解释执行。

| 类名 | 职责 | 协作者 | 对应测试 ID |
|---|---|---|---|
| IrVerifier | 生成 VerifiedIr 或结构诊断 | ProgramIr、Diagnostic | TEST-IR-01 |
| Interpreter | 执行 VerifiedIr 并返回值、故障或预算状态 | VerifiedIr、RunLimits | TEST-IR-02 |

## 模块 MC-05 · Driver / Protocol

- 所属限界上下文：Driver / Protocol
- 模块职责边界：统一编排 capabilities、inspect、check、build、run、query、impact 和 verify，输出单响应 JSON v1。

| 类名 | 职责 | 协作者 | 对应测试 ID |
|---|---|---|---|
| Driver | 选择阶段、聚合诊断和覆盖 | 所有阶段模块 | TEST-PROTO-01 |
| ResponseEnvelope | 稳定序列化状态、快照、诊断和操作数据 | Driver、Evidence | TEST-PROTO-02 |

## 模块 MC-06 · Incremental / Cache

- 所属限界上下文：Incremental / Cache
- 模块职责边界：计算解析和语义键，按依赖失效，原子发布，损坏回退并输出复用轨迹。

| 类名 | 职责 | 协作者 | 对应测试 ID |
|---|---|---|---|
| CacheStore | 读写有摘要和版本的解析条目 | Snapshot、Frontend | TEST-CACHE-01 |
| IncrementalCoordinator | 比较增量与全量并聚合命中/失效/重算 | Driver、FactIndex | TEST-INC-01 |

## 模块 MC-07 · Evidence / Verify

- 所属限界上下文：Evidence / Verify
- 模块职责边界：执行检查计划、记录状态、绑定证据引用并聚合总体结果。

| 类名 | 职责 | 协作者 | 对应测试 ID |
|---|---|---|---|
| VerificationRunner | 按依赖执行检查和用例 | Driver、Interpreter | TEST-EVID-01 |
| EvidenceStore | 保存输入、参数、产物和覆盖摘要 | Snapshot、Protocol | TEST-EVID-02 |

## 依赖方向

CLI/Protocol → Driver → Source、Frontend、Semantic、IR/VM、Incremental、Evidence。Frontend 不引用 CLI，VM 不引用 AST，Evidence 不改变执行结果。验证：cargo test --locked --workspace --all-targets。
