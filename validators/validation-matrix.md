<!-- SuperProject template v0.1.0 -->

# G4 验证矩阵

G4 只登记 AGENTS.md、工具映射、技能范围和当前文档事实。workspace 基础门禁已经建立并执行，Compiler oracle、Harness、覆盖率和运行时技能挂载仍按 G5/G5.5/S6 任务推进。

| 规则编号 | 类别 | 铁律摘要 | 校验手段 | 失败动作 | 验证命令 | 证据路径 |
|---|---|---|---|---|---|---|
| AG1 | AGENTS层 | AGENTS.md ≤100 行且命令优先 | 行数和首段检查 | 精简并把命令放在首段 | `awk 'END{exit NR<=100?0:1}' AGENTS.md` | `AGENTS.md` |
| AG2 | AGENTS层 | 每条规则有验证命令 | 人工检查 R1-R8 | 删除无命令规则或补命令 | `grep -c '验证：' AGENTS.md` | `AGENTS.md` |
| AG3 | AGENTS层 | 就近优先且用户指令优先 | 总纲文本检查 | 补齐优先级条款 | `grep -n '用户本轮确认优先' AGENTS.md` | `AGENTS.md` |
| AG4 | AGENTS层 | 背诵记录不得把未执行写成通过 | 复核记录状态 | 修正实际结果 | `grep -n '未执行' docs/agents-recall.md` | `../docs/agents-recall.md` |
| SK1 | 技能层 | 技能范围按五矩阵裁剪，C-F 常开 | 技能范围表检查 | 修正保留或裁剪列表 | `grep -n 'C-F' ../docs/skills-scope.md` | `../docs/skills-scope.md` |
| SP1 | 规格层 | G4 不生成 G5/G5.5 资产 | Gate 状态核对 | 删除越阶段资产 | `sed -n '129p' ../docs/project/INSTANCE.md` | `../docs/project/INSTANCE.md` |
| CD1 | 代码设计层 | 编译器先于 Agent Harness | 任务顺序和总纲检查 | 调整任务顺序 | `grep -n 'Compiler' ../docs/tasks/tasks.md AGENTS.md` | `../docs/tasks/tasks.md` |
| SR1 | 安全调研 | UNKNOWN 保持显式并带来源 | 调研清单检查 | 补来源或标 UNKNOWN | `grep -n 'UNKNOWN' ../docs/research/unknowns.md` | `../docs/research/unknowns.md` |
| DM1 | 交付度量 | 未有真实运行证据时不得宣称通过 | 当前目录事实检查 | 记录未执行原因 | `test -f Cargo.toml && test -f scripts/self-check.sh` | `../docs/agents-recall.md` |

## 当前事实

- 已执行文档检查：AGENTS.md 行数 37，CLAUDE.md 导入行和 UNKNOWN 清单存在。
- workspace 构建、测试、格式化、Clippy 和 self-check 已执行。覆盖率、Compiler oracle、Harness、Git 依赖审计、Hooks、CI 和运行时技能挂载仍未完成。
- 矩阵不替代 G5 的正式门禁，也不改变 ../docs/project/INSTANCE.md 的 Gate 状态。

## 五矩阵 33 行映射

以下 33 行与 `references/booklist-mapping.md` 一一对应。每行保留项目条款、失败动作、验证命令和证据路径。命令只证明文档或结构条件，不能代替尚不存在的 Cargo 实现证据。

| 规则编号 | 类别 | 当前项目条款 | 校验手段 | 失败动作 | 验证命令 | 证据路径 |
|---|---|---|---|---|---|---|
| M0 | 主体模块零·调研 | 结论分为原话、事实、假设和 UNKNOWN | 调研四件套核对 | 补来源日期或 UNKNOWN | `rg -n 'UNKNOWN|来源|日期|待验证' docs/research` | `../docs/research/` |
| M1 | 主体模块一·需求发现 | JTBD、替代流程和痛点证据缺项保持 UNKNOWN | 需求与调研核对 | 不得把假设写成事实 | `rg -n 'JTBD|替代|UNKNOWN|不做' ../docs/product/01-product-requirements.md docs/research` | `../docs/product/01-product-requirements.md` |
| M2 | 主体模块二·产品定义 | 任务按用户旅程排列并有 OMTM 映射 | 任务和产品映射核对 | 补旅程或规格映射 | `rg -n '旅程阶段|OMTM|SPEC-|用户动作' ../docs/tasks/tasks.md ../docs/product/product-to-spec.md` | `../docs/tasks/tasks.md` |
| M3 | 主体模块三·规格表达 | 每份规格包含 EARS、Given-When-Then、五层和验收 | 逐份规格检索 | 补缺失结构 | `for f in ../docs/specs/SPEC-*.md; do grep -q '## EARS' "$f" || exit 1; grep -q '## Given-When-Then' "$f" || exit 1; done` | `../docs/specs/` |
| M4 | 主体模块四·适用性 | CLI 与 Rust 库的 UI/持久化适用性有 N/A 理由 | 规格适用性检索 | 补具体裁剪理由 | `rg -n '表现层|无 UI|N/A|CLI|Rust 库' ../docs/specs ../docs/design` | `../docs/specs/README.md` |
| M5 | 主体模块五·代码质量 | 规格先行、严格 TDD、依赖需人工批准 | 宪法和实例记录核对 | 暂停实现并补规则 | `rg -n '严格 TDD|规格先行|新增直接依赖|80%' ../docs/specs/constitution.md ../docs/project/INSTANCE.md` | `../docs/specs/constitution.md` |
| M6 | 主体模块六·架构 | 限界上下文、依赖方向和编译器边界明确 | 计划与设计核对 | 修订架构或 ADR | `rg -n '限界上下文|依赖方向|前端不依赖 CLI|VM 不依赖' ../docs/architecture/plan.md ../docs/design` | `../docs/architecture/plan.md` |
| M7 | 主体模块七·交付 | Cargo 构建、测试、Clippy 和覆盖率命令固定 | 计划和任务核对 | 统一命令并记录缺口 | `rg -n 'cargo build --locked|cargo test --locked|cargo clippy --locked|cargo llvm-cov' ../docs/architecture/plan.md ../docs/tasks/tasks.md` | `../docs/architecture/plan.md` |
| M8 | 主体模块八·OMTM | 唯一 OMTM 是两语言闭环，目标 2/2 | 产品、指标和实例核对 | 修正分母或发布门 | `rg -n '两语言确定性闭环通过率|分母固定为 2|2/2|Compiler oracle|Harness contract' ../docs/project/INSTANCE.md ../docs/product ../docs/design` | `../docs/project/INSTANCE.md` |
| L-A | L 组·架构方法 | ADR 记录备选、后果和验证 | ADR 目录核对 | 补 ADR 结构 | `for f in ../docs/decisions/adr/ADR-*.md; do grep -q '备选' "$f" || exit 1; grep -q '验证' "$f" || exit 1; done` | `../docs/decisions/adr/` |
| L-B | L 组·后端服务 | 无服务化或分布式边界，保持关闭 | 轮 4 裁剪记录 | 不渲染服务规则 | `grep -q 'L-B 后端.*关闭' ../docs/project/INSTANCE.md` | `../docs/project/INSTANCE.md` |
| L-C | L 组·前端 | 无 Web 或跨端 UI，保持关闭 | 轮 4 裁剪记录 | 不渲染前端规则 | `grep -q 'L-C 前端.*关闭' ../docs/project/INSTANCE.md` | `../docs/project/INSTANCE.md` |
| L-D | L 组·系统级工具 | 编译器物理依赖和预算边界明确 | 计划、状态和架构核对 | 补边界或依赖检查 | `rg -n '物理依赖|资源|预算|utiny-vm32-v1' ../docs/architecture/plan.md ../docs/design` | `../docs/architecture/plan.md` |
| L-E | L 组·治理 | 生产级门禁、风险和架构债有记录 | 实例、风险和任务核对 | G5/G5.5 补运行时治理证据 | `rg -n 'production|质量门禁|风险|架构债|待后续' ../docs/project/INSTANCE.md ../docs/analyze.md ../docs/architecture/09-risks-and-open-decisions.md` | `../docs/analyze.md` |
| L-F | L 组·中文实战 | 未确认国内团队或企业场景，保持 UNKNOWN | 轮 4 裁剪记录 | 不扩展场景 | `grep -q 'L-F 中文实战.*关闭' ../docs/project/INSTANCE.md` | `../docs/project/INSTANCE.md` |
| D-A | D 组·责任设计 | 模块 CRC 卡有职责、协作者和测试 ID | 模块设计检索 | 补缺失字段 | `rg -n '模块 MC-|职责|协作者|对应测试 ID' ../docs/design/module-design.md` | `../docs/design/module-design.md` |
| D-B | D 组·接口契约 | CLI、Rust 库和纯诊断 NDJSON 有机器可读 schema | schema 与接口核对 | 先修 canonical schema | `test -s ../docs/design/api-contracts/diagnostic-json.schema.json && grep -q 'rendered' ../docs/design/api-contracts/diagnostic-json.schema.json` | `../docs/design/api-contracts/diagnostic-json.schema.json` |
| D-C | D 组·数据模型 | 无业务持久化和迁移脚本，保持关闭 | 轮 4 裁剪记录 | 不渲染迁移规则 | `grep -q 'D-C 数据模型.*关闭' ../docs/project/INSTANCE.md` | `../docs/project/INSTANCE.md` |
| D-D | D 组·测试设计 | 每条 AC 有唯一测试 ID并先红后绿 | 测试设计和追溯核对 | 补孤儿映射 | `rg -n '验收标准到测试 ID|TEST-|先写失败测试|先测后码' ../docs/design/test-design.md ../docs/design/traceability.md` | `../docs/design/test-design.md` |
| D-E | D 组·状态并发 | Session、缓存和 VM 有状态、并发和回退边界 | 状态设计检索 | 补迁移或回退路径 | `rg -n '状态|并发|回退|Session|缓存|原子' ../docs/design/state-and-concurrency.md` | `../docs/design/state-and-concurrency.md` |
| D-F | D 组·追溯 | 需求到 spec、设计和测试四列无孤儿 | 追溯矩阵核对 | 补缺失行 | `rg -n '需求 ID|spec 验收|设计元素|测试 ID|AC-IR-05|AC-IR-06' ../docs/design/traceability.md` | `../docs/design/traceability.md` |
| P-A | P 组·战略定位 | 产品主体是独立 C0/Go0 编译器，Agent 是增强层 | 定位与愿景核对 | 修正主叙事 | `rg -n '独立使用|本地编译器|C0|Go0|Agent-friendly|Harness' ../docs/product/positioning.md ../docs/product/00-product-vision.md` | `../docs/product/positioning.md` |
| P-B | P 组·发现实验 | 用户证据不足保持 UNKNOWN，假设绑定实验 | 实验和 UNKNOWN 核对 | 补证据或标 UNKNOWN | `rg -n '假设|UNKNOWN|判据|实验' ../docs/product/experiments.md ../docs/research/unknowns.md` | `../docs/product/experiments.md` |
| P-C | P 组·产品产出 | 路线图、PRD 与 spec 有映射 | 产品产物核对 | 补映射或重排阶段 | `rg -n 'Now|Next|Later|PRD|SPEC-|编译器|Harness' ../docs/product/roadmap.md ../docs/product/prd ../docs/product/product-to-spec.md` | `../docs/product/roadmap.md` |
| P-D | P 组·指标实验 | OMTM、输入、护栏和停止条件分开 | 指标树和实验核对 | 修正指标口径 | `rg -n 'OMTM|输入|护栏|停止|2/2|Compiler oracle' ../docs/product/metrics-tree.md ../docs/product/experiments.md` | `../docs/product/metrics-tree.md` |
| P-E | P 组·平台/AI | 不是平台双边或独立 AI 产品，保持关闭 | 轮 4 裁剪记录 | 不扩为 AI 平台 | `grep -q 'P-E 平台/AI.*关闭' ../docs/project/INSTANCE.md` | `../docs/project/INSTANCE.md` |
| P-F | P 组·GTM | 对外先说明编译器价值，再说明 Agent 集成 | GTM 与定位核对 | 修正叙事与来源 | `rg -n '编译器|C0|Go0|Agent|Harness|来源|日期' ../docs/product/gtm.md ../docs/product/value-proposition.md` | `../docs/product/gtm.md` |
| C-A | C 组·可读性 | 错误和任务描述包含发生了什么及下一步 | 任务与诊断核对 | 补行动信息 | `rg -n '下一步|诊断|可定位|验证命令' ../docs/tasks/tasks.md docs/specs/SPEC-DIAG-001.md` | `../docs/specs/SPEC-DIAG-001.md` |
| C-B | C 组·语言惯用法 | Rust 与 C0/Go0 前端边界分开 | 计划和语言规则核对 | 补语言边界 | `rg -n 'Rust 2024|Frontend C0|Frontend Go0|C0|Go0' docs/architecture/plan.md ../docs/architecture/03-language-subsets.md` | `../docs/architecture/plan.md` |
| C-C | C 组·重构债务 | 无源代码时不伪造热点，技术债保持 UNKNOWN | 实例、分析和任务核对 | 实现后登记热点 | `rg -n '无 Cargo 工程|无源代码|UNKNOWN|技术债' ../docs/project/INSTANCE.md ../docs/analyze.md ../docs/tasks/tasks.md` | `../docs/analyze.md` |
| C-D | C 组·测试编写 | 生产级测试有契约、属性和覆盖率证据 | 测试设计和任务核对 | 补测试与覆盖命令 | `rg -n '严格 TDD|先写失败测试|覆盖率|cargo llvm-cov' docs/design/test-design.md ../docs/tasks/tasks.md` | `../docs/design/test-design.md` |
| C-E | C 组·提交协作 | 任务有独立检查点，提交规则延后 G5.5 | 任务和实例核对 | G5.5 补提交规则 | `rg -n 'Git 检查点|G5.5|Conventional Commits' ../docs/tasks/tasks.md ../docs/project/INSTANCE.md` | `../docs/tasks/tasks.md` |
| C-F | C 组·安全与可观测 | 依赖审批、快照、诊断和事件可追踪 | 宪法、设计和指标核对 | 不得裁剪 C-F | `rg -n '新增直接依赖|快照|证据|诊断|OMTM|可观测' ../docs/specs/constitution.md ../docs/design ../docs/product` | `../docs/specs/constitution.md` |
| C-G | C 组·协作纪律 | worktree 隔离与 Doer/Reviewer 独立上下文写进流程文档，live_rules 无过时临时互斥 | T25 文档与规则清单核对 | 文档补五要素闭环或清理规则 | `grep -cE '写入边界|worktree 隔离|Doer/Reviewer|Constrain|Parallelize Last' docs/coding/commit-and-pr.md docs/coding/self-repair.md` | `docs/coding/commit-and-pr.md` |
