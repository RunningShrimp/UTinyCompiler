<!-- SuperProject template v0.1.0 -->
# G3.5 详细设计

G3.5 于 2026-12-01 确认。同日按用户反馈补充独立编译器的 CLI 验收。

本目录把 G3 的限界上下文和 G2 的规格落实为模块职责、机器可读契约、运行状态、测试 ID 和四列追溯矩阵。D-C 已按轮 4 关闭，因此不生成业务持久化数据模型文件。

首个端到端测试路径是从空缓存使用普通 CLI 独立构建并执行 C0、Go0 的 `.utir`，同时验证编译失败与运行故障。Compiler oracle 通过后，再测试基于同一编译核心的 Harness 集成。

| 文件 | 作用 |
|---|---|
| module-design.md | CRC 卡与模块依赖方向 |
| api-contracts/response-v1.schema.json | 单响应 JSON v1 机器可读契约，含操作结果和诊断定位字段 |
| state-and-concurrency.md | Driver、Session 和缓存状态迁移 |
| test-design.md | G2 验收条款到测试 ID 的先测后码设计 |
| traceability.md | 需求、规格、设计和测试四列矩阵 |

## 裁剪记录

- D-A、D-B、D-D、D-E、D-F 已启用。
- D-C 已关闭，因为本项目没有业务持久化存储。CLI 解析缓存和 Session 状态属于运行时缓存。
- 生产级覆盖率门禁为工作区总行覆盖率 80%。

G4 核对任务顺序、验收条款和验证命令，见[任务清单](../tasks/tasks.md)和[交叉核对](../analyze.md)。
