<!-- SuperProject template v0.1.0 -->
# 现有项目阶段 0 探测报告（superproject-discovery）

本报告由 `scripts/init-existing.sh` 对**已存在**的目标目录做确定性、只读探索后机械渲染。它只记录可追溯到文件、命令与日期的事实；探索结论只是事实，不等于用户答案，不得代替四轮问卷或八道 Gate（含 G1.5 / G3.5 / G5.5）的人工确认。

- 目标目录：/Users/qihoo/Desktop/project/UTinyCompiler
- 生成时间：2026-12-01T07:41:54Z（UTC）
- 生成方式：确定性探测（不联网、不修改任何已有文件、不写业务代码）
- 合并策略：merge 而非 overwrite；已有同名文件不覆盖

## 一、现状摘要表（规格 4.2 阶段 0）

| 技术栈 | 已有规约 | 已有测试 | 已有门禁 | 上游状态 | 书单模块启用意向 | 待启用的 L 组 | 待启用的 D 组 | 待启用的 P 组 | 待启用的 C 组 | 冲突风险 |
|---|---|---|---|---|---|---|---|---|---|---|
| UNKNOWN | ./docs/ 存在； | UNKNOWN（未发现测试目录或 *.test.* 文件） | UNKNOWN（未发现 CI 配置；Hooks / pre-commit 待人工确认） | ./docs/upstream/: 不存在；./docs/upstream/merge-notes.md: 不存在（UPSTREAM_STATUS: pending） | UNKNOWN（轮 4 逐模块确认） | UNKNOWN（轮 3 架构子领域与部署形态推导） | UNKNOWN（轮 3 详细设计触发项推导） | UNKNOWN（轮 3 产品形态与是否对外发布推导） | UNKNOWN（轮 3 语言与构建命令推导 C-B；是否存量代码推导 C-C） | 已存在规约文件，与模板默认值可能冲突（须 merge，按 7.2 优先级单独询问）；未发现 CI 门禁，模板默认值与项目现状存在差异（待轮 3/4 确认）； |

表下声明：本次采用 merge 而非 overwrite，已有同名文件不覆盖；缺项写 `UNKNOWN` 并注明来源与日期。

## 二、目录树（最多 3 层，排除 .git / node_modules / dist / build / .venv / __pycache__ / vendor）

```text
docs
../design
../product/00-product-vision.md
../product/01-product-requirements.md
../product/02-scope-and-roadmap.md
../architecture/03-language-subsets.md
../architecture/03a-syntax-reference.md
../architecture/04-architecture-overview.md
../architecture/05-agent-facing-compiler.md
../architecture/06-semantic-model.md
../architecture/07-incremental-analysis.md
../architecture/08-verification-evidence.md
../architecture/09-risks-and-open-decisions.md
./docs/decisions/adr
./docs/architecture/diagrams
../superpowers
../superpowers/plans
./temp.md
```

## 三、技术栈探测

UNKNOWN（未发现已知技术栈清单文件；来源: 根文件存在性探测；日期: 2026-12-01T07:41:54Z）

## 四、可执行命令探测（轮 3 必问项，探测值待人工确认）

- build：UNKNOWN（轮 3 必问；探测未发现明确命令）
- test：UNKNOWN（轮 3 必问；探测未发现明确命令）
- lint：UNKNOWN（轮 3 必问；探测未发现明确命令）

以上命令若由配置文件推导而来均标注"候选"，仍须在轮 3 由人确认；找不到明确依据时写 `UNKNOWN`，不得推测。

## 五、git 仓库状态与历史

是否 git 仓库: 否（目标目录不在 git 工作树内）
git log: UNKNOWN（来源: git rev-parse --show-toplevel；日期: 2026-12-01T07:41:54Z）

## 六、现存规约清单

- AGENTS.md：不存在
- CLAUDE.md：不存在
- .cursorrules：不存在
- .clinerules：不存在
- .cursor/rules/*.mdc：不存在
- rules/：不存在
- ./docs/specs/：不存在
- ./docs/：存在（来源: ./docs/）

## 七、测试与 CI 清单

- tests/：不存在
- test/：不存在
- __tests__/：不存在
- *.test.* / *.spec.*：不存在
- .github/workflows：不存在
- .gitlab-ci.yml：不存在
- Jenkinsfile：不存在

## 八、上游状态

初次探测时，`docs/upstream/` 和 `docs/upstream/merge-notes.md` 尚未生成，状态为 `pending`。

2026-12-01T07:49:30Z，模板脚本从用户指定的本地目录 `/Users/qihoo/Desktop/project/SuprerProject` 读取模板入口，结果记为 `MERGED`。已解析的文件和条款核对状态见[上游合并记录](../upstream/merge-notes.md)。

## 九、边界与下一步

- 探索结论只是事实，不等于用户答案；探测到的命令、规约与冲突风险均须在 S1~S4 问卷中由人确认。
- 模板默认值 / 探测事实 / 上游沉淀 / 书单原则发生冲突时，按 7.2 优先级裁决；无法裁决的冲突项单独询问用户，不静默覆盖。
- 请让 agent 读取本报告，进入 bootstrap S0 现状汇总 → S1 轮 1 问卷；探测事实不得代替用户回答。
