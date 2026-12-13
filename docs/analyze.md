# G4 Analyze：UTinyCompiler

状态：G4 已确认，G5 与 G5.5 已确认，当前进入实现阶段。日期：2026-12-01。

## 核对范围

本次核对交叉比较了已确认的 `docs/specs/constitution.md`、`docs/specs/`、`docs/architecture/plan.md`、`docs/design/`、`docs/superpowers/plans/2026-12-01-utinycompiler-p0.md` 和 `docs/tasks/tasks.md`。首版目标解释为一款可独立使用的 C0、Go0 本地编译器，Agent-friendly 能力是编译器提供给 Harness 的增强接口。Harness 负责任务规划、源码编辑和业务验收判断，不能替代编译器本身的正确性门。

## 一致项

| 主题 | 核对结果 | 依据 |
|---|---|---|
| 语言范围 | 一致，首版同时支持 C0 和 Go0 | `docs/project/INSTANCE.md`、`SPEC-IR-001`、P0 计划任务 3-4 |
| 执行目标 | 一致，目标为 `utiny-vm32-v1`，共享类型化 CFG IR 和确定性 VM | `docs/specs/constitution.md` C6/C8、`docs/architecture/plan.md`、`docs/design/module-design.md` |
| 编译器入口 | 已补强，普通 CLI 先完成能力检查、build、run 和失败产物行为 | `docs/tasks/tasks.md` T01-T05、P0 计划任务 1-5 |
| Agent 增强 | 一致，结构化诊断、语义查询、增量和证据在 Compiler oracle 后接入 | `docs/tasks/tasks.md` T06-T08、`SPEC-DIAG-001`、`SPEC-SEM-001`、`SPEC-INC-001`、`SPEC-EVID-001` |
| 发布门 | 一致，Compiler oracle 与 Harness contract 均需通过 | `SPEC-METRIC-001` AC-METRIC-03、`docs/project/INSTANCE.md` OMTM 条目 |
| OMTM | 一致，分母固定为 C0/Go0 两条脚本，目标 2/2 | `SPEC-METRIC-001` AC-METRIC-02、`docs/project/INSTANCE.md` |
| 质量约束 | 一致，Rust 2024、最低 Rust 1.85、严格 TDD、规格先行、禁止 AI 自行新增依赖、总行覆盖率 80% | `docs/project/INSTANCE.md` 轮 3/轮 4、`docs/specs/constitution.md` C6/C7 |
| 范围边界 | 一致，无原生后端、包管理、网络服务、IDE、MCP 或自动修改源码 | `docs/specs/constitution.md` C8、`docs/product/02-scope-and-roadmap.md` |

## 发现的问题与处理

| 编号 | 严重度 | 发现 | 处理或剩余动作 |
|---|---|---|---|
| A-01 | 高 | 旧叙事容易把 Harness 误读为产品主体，普通编译器验收被放在闭环之后 | 已在产品愿景、产品定位、战略、GTM、范围、P0 计划和任务清单中明确「编译器第一，Agent 增强第二」。保留横向验证，避免后续文档回退 |
| A-02 | 高 | 初始探测时仓库尚无 Cargo 工程、源代码、测试目录或 Rust 工具链，因此没有可声称的构建或测试通过证据 | 实现阶段已建立 workspace 和测试。真实本地门禁与双语言发布门结果见 docs/acceptance/p0.md |
| A-03 | 高 | response-v1 schema 曾缺少共同信封的 `result` 和诊断来源字段 | 已补 `result`、source span、related span、help、note、suggestions、alternatives、explain_id 和 next_actions。协议正例/负例和 CLI/库一致性已由 protocol 5/5 覆盖 |
| A-04 | 中 | 先前测试追溯只覆盖部分验收条款 | 已补齐 `docs/design/test-design.md` 和 `docs/design/traceability.md` 的 AC 映射。运行结果按任务和专项日志归档在 docs/acceptance/p0.md |
| A-05 | 中 | P0 计划的命令使用 Cargo 集成测试目标，但目标文件和 fixtures 尚不存在 | 已创建 `compiler_cli`、`compiler_oracle`、`harness` 和其他 workspace 集成测试目标。剩余参考差分与外部用户验证仍单列为待验证 |
| A-06 | 中 | 旧记录曾把 `docs/project/INSTANCE.md` 的 G4 状态保留为 pending | 已按 2026-12-01 用户确认更新 G4、G5 和 G5.5 状态；后续只记录真实运行证据 |

## 规格到任务抽样核对

| 规格验收 | 任务 | 结果 |
|---|---|---|
| AC-CAP-01..04 | T01 | 有测试入口和失败行为，待实现 |
| AC-IR-01,03,04,05 | T02-T03 | C0/Go0 普通 CLI build/run 已前置，待实现 |
| AC-IR-02 | T04 | 非法 IR 不得构造 VerifiedIr，待实现 |
| AC-DIAG-01..04 | T04、T06 | 编译失败无可运行产物，诊断可解释，待实现 |
| AC-SEM-01..04 | T06 | 查询和影响状态有明确缺口，待实现 |
| AC-INC-01..04 | T07 | 增量与全量等价、损坏回退，待实现 |
| AC-EVID-01..04 | T07、T08 | 证据绑定快照和失败状态，待实现 |
| AC-HARNESS-01..04 | T08 | Harness 位于独立编译器门之后，待实现 |
| AC-METRIC-01..04 | T05、T08、T09 | 2/2 和双发布门，待实现 |

## 任务顺序裁决

1. T01 建立显式输入和能力检查。
2. T02、T03 分别完成 C0、Go0 的普通 CLI 冷缓存编译和 VM 运行。
3. T04 先确保错误不能生成可运行产物，再进入发布门。
4. T05 通过双语言 Compiler oracle。
5. T06、T07 接入 Agent-friendly 的诊断、语义、增量和证据能力。
6. T08 运行 Harness contract，T09 才执行完整发布门和覆盖率。

该顺序保持已确认架构和 OMTM，同时解决产品定位遗漏。它不增加第三语言、网络服务或自动编辑等范围。

## G4 结论

G4 已于 2026-12-01 经用户对话框确认，G5 门禁和 G5.5 编码合约也已确认。2026-12-02，T01–T09 的本地实现、Compiler oracle、Harness 和质量门禁均有真实证据，待验证项集中记录在 `docs/acceptance/p0.md`。
