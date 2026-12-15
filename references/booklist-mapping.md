<!-- SuperProject template v0.1.0 -->
# 书单原则映射

状态：G4 已确认，G5 与 G5.5 已确认。日期：2026-12-01。

本表沿用上游 `BOOKS-TO-RULES` 的五组结构，固定 33 行。书单是原则来源，项目规约只承接可执行条款和验证命令。L-B、L-C、L-F、D-C、P-E 的关闭状态来自轮 4，C-F 始终保留。

| 编号 | 组 | 启用状态 | 原则摘要 | 落到本项目文件 | 验证矩阵行 | 阶段依赖 | 主条款位置 |
|---|---|---|---|---|---|---|---|
| M0 | 主体模块零·调研 | 启用 | 四层证据、UNKNOWN、来源日期、人工替代 | `../docs/research/README.md`、`../docs/research/unknowns.md` | M0 | G1 已确认 | specs |
| M1 | 主体模块一·需求发现 | 启用 | JTBD、痛点证据、机会与不做 | `../docs/product/01-product-requirements.md` | M1 | G1 已确认 | specs |
| M2 | 主体模块二·产品定义 | 启用 | MVP、旅程任务、OMTM | `../docs/product/README.md`、`../docs/tasks/tasks.md` | M2 | G1.5/G4 | specs |
| M3 | 主体模块三·规格表达 | 启用 | EARS、五层规格、验收人和范围 | `../docs/specs/README.md`、`../docs/specs/` | M3 | G2 已确认 | specs |
| M4 | 主体模块四·适用性 | 启用 | 关键路径适用性和 N/A 记录 | `../docs/specs/README.md` | M4 | G2 已确认 | AGENTS.md |
| M5 | 主体模块五·代码质量 | 启用 | 单一职责、命名、异常和测试门禁 | `../docs/specs/constitution.md`、`../docs/tasks/tasks.md` | M5 | G2/G4 | AGENTS.md |
| M6 | 主体模块六·架构 | 启用 | 限界上下文、外向依赖、接口先审 | `../docs/architecture/plan.md`、`../docs/design/module-design.md` | M6 | G3/G3.5 已确认 | skills |
| M7 | 主体模块七·管理交付 | 启用 | CI、覆盖率、提交和发布稳定性 | `../docs/architecture/plan.md`、`../docs/tasks/tasks.md` | M7 | G4/G5 | skills |
| M8 | 主体模块八·运营增长 | 启用 | 唯一 OMTM、护栏和发布判断 | `../docs/product/metrics-tree.md`、`../docs/project/INSTANCE.md` | M8 | G1.5/G4 | specs |
| L-A | 架构补编·方法论 | 启用 | 架构特征排序、ADR、适应度函数 | `../docs/decisions/adr/`、`../docs/architecture/09-risks-and-open-decisions.md` | L-A | G3/G4 | specs |
| L-B | 架构补编·服务化 | 关闭 | 服务边界、Saga、事件和迁移 | `../docs/project/INSTANCE.md` 裁剪记录 | L-B | 无服务化，N/A | skills |
| L-C | 架构补编·前端 | 关闭 | Web 集成、设计令牌、组件边界 | `../docs/project/INSTANCE.md` 裁剪记录 | L-C | 无 Web，N/A | specs |
| L-D | 架构补编·系统级 | 启用 | 物理依赖、进程边界、ABI 和资源预算 | `../docs/architecture/plan.md`、`../docs/design/state-and-concurrency.md` | L-D | G3/G4 | skills |
| L-E | 架构补编·治理 | 启用 | SLI/SLO、错误预算、架构债、发布阻断 | `../docs/project/INSTANCE.md`、`../docs/analyze.md` | L-E | G4/G5 | skills |
| L-F | 架构补编·中文实战 | 关闭 | 国内团队与企业场景专项实践 | `../docs/project/INSTANCE.md` UNKNOWN 记录 | L-F | 未确认，N/A | AGENTS.md |
| D-A | 详细设计·责任 | 启用 | CRC、职责、协作者、模块内聚 | `../docs/design/module-design.md` | D-A | G3.5 已确认 | design |
| D-B | 详细设计·接口 | 启用 | 机器可读 schema、版本、错误和兼容性 | `../detailed-design/api-contracts/response-v1.schema.json` | D-B | G3.5 已确认 | design |
| D-C | 详细设计·数据模型 | 关闭 | 迁移、索引、回滚和业务数据 | `../docs/project/INSTANCE.md` 裁剪记录 | D-C | 无业务持久化，N/A | skills |
| D-D | 详细设计·测试 | 启用 | 红绿重构、测试 ID、夹具和覆盖率 | `../docs/design/test-design.md` | D-D | G3.5 已确认 | design |
| D-E | 详细设计·状态并发 | 启用 | 状态迁移、并发、回退和错误路径 | `../docs/design/state-and-concurrency.md` | D-E | G3.5 已确认 | design |
| D-F | 详细设计·追溯 | 启用 | 需求到 spec、设计和测试的四列追溯 | `../docs/design/traceability.md` | D-F | G3.5 已确认 | design |
| P-A | 产品补编·战略 | 启用 | 诊断、取舍、定位和价值主张 | `../docs/product/positioning.md`、`../docs/product/product-strategy.md` | P-A | G1.5 已确认 | product |
| P-B | 产品补编·发现 | 启用 | 假设、实验、判据和否决动作 | `../docs/product/experiments.md`、`../docs/research/unknowns.md` | P-B | G1/G1.5 已确认 | product |
| P-C | 产品补编·产出 | 启用 | 主题路线图、PRD、影响地图和映射 | `../docs/product/roadmap.md`、`../docs/product/prd/`、`../docs/product/product-to-spec.md` | P-C | G1.5/G2 | product |
| P-D | 产品补编·指标 | 启用 | OMTM、输入指标、护栏和停止规则 | `../docs/product/metrics-tree.md`、`../docs/product/experiments.md` | P-D | G1.5/G4 | product |
| P-E | 产品补编·平台/AI | 关闭 | 平台双边、AI 产品形态和治理 | `../docs/project/INSTANCE.md` 裁剪记录 | P-E | 不是平台双边产品，N/A | product |
| P-F | 产品补编·GTM | 启用 | 可复述叙事、证据日期、发布假设 | `../docs/product/gtm.md`、`../docs/product/value-proposition.md` | P-F | G1.5 已确认 | product |
| C-A | 编码补编·可读性 | 启用 | 命名、错误信息、注释和下一步 | `../docs/tasks/tasks.md`、`../docs/specs/SPEC-DIAG-001.md` | C-A | G4/G5.5 | coding |
| C-B | 编码补编·语言惯用法 | 启用 | Rust 2024、C0/Go0 前端边界和类型纪律 | `../docs/architecture/plan.md`、`../docs/architecture/03-language-subsets.md` | C-B | G3/G5.5 | coding |
| C-C | 编码补编·重构债务 | 启用 | 热点、技术债台账、增量替换 | `../docs/analyze.md`、`../docs/tasks/tasks.md` | C-C | 无源代码时 UNKNOWN，G5.5 | coding |
| C-D | 编码补编·测试 | 启用 | TDD、契约/属性测试、覆盖率和 DoD | `../docs/design/test-design.md`、`../docs/tasks/tasks.md` | C-D | G3.5/G5.5 | coding |
| C-E | 编码补编·提交协作 | 启用 | 一提交一件事、检查点、PR 证据 | `../docs/tasks/tasks.md`、`../docs/project/INSTANCE.md` | C-E | G4/G5.5 | coding |
| C-F | 编码补编·安全观测 | 强制启用 | 依赖审批、快照证据、诊断和事件可追踪 | `../docs/specs/constitution.md`、`../docs/design/`、`../docs/product/metrics-tree.md` | C-F | 所有阶段，G5.5 补合约 | coding |

## 主条款归属

主条款位置沿用上游六选一。相同原则按首次出现编号归并，其他阶段只引用。关闭组的位置是上游归属记录，其对应条款不实例化。`coding` 指已确认的 G5.5 运行时编码合约。
