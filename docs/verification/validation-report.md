<!-- SuperProject template v0.1.0 -->
# SuperProject 校验报告（validation-report）

- PROJECT_CODE: SuperProject
- 运行时间: 2026-12-02T02:08:37Z
- 模式: 实例化态
- 证据根: .（相对仓库根；运行时目录名 UTinyCompiler）

## 一、汇总表

| 项 | 检查内容 | 结论 | 证据路径 | 备注 |
|---|---|---|---|---|
| 1 | 占位符与旧命名 | FAIL | validators/check_placeholders.py | 模板自有占位符豁免 |
| 2 | 铁律可验证性 | FAIL | validators/validation-matrix.md | 验证命令列逐条解析 |
| 3 | AGENTS.md 纪律 | FAIL | AGENTS.md, templates/AGENTS.md.tpl | 行数/命令/背诵/阈值 |
| 4 | 工具适配映射 | FAIL | CLAUDE.md, tools-compat.md | 导入且不复制 |
| 5 | 技能六要素 | FAIL | bootstrap/SKILL.md, skills/*/SKILL.md | frontmatter 与四类正文 |
| 6 | 规格完整性 | PASS | docs/specs/*.md | 实例化后用 spec-review |
| 7 | 调研可追溯 | PASS | docs/research/ | 来源/日期/UNKNOWN/竞品三类 |
| 8 | Hooks 与 CI | FAIL | .claude/settings.json, .github/workflows/ci.yml | 静态检查配置、受保护路径与 CI 步骤；实例 Hook 运行证据另行记录 |
| 9 | 问卷/Gate/INSTANCE.md | PASS | questionnaires/, bootstrap/SKILL.md, docs/project/INSTANCE.md | 八道 Gate（含 G1.5 / G3.5 / G5.5）确认记录 |
| 10 | 上游状态 | N/A（尚无规范上游报告，待 S0 复核） | upstream/merge-notes.md, scripts/fetch-upstream.sh | MERGED 或 UNREACHABLE |
| 11 | 规则间矛盾 | FAIL | validators/check_consistency.py | 阈值与映射一致性 |
| 12 | 书单完整性（五套独立） | FAIL | references/BOOKS-81.md, references/ARCH-EXT.md, references/DETAIL-EXT.md, references/PRODUCT-EXT.md, references/CODING-EXT.md, references/BOOKS-TO-RULES.md | 主体 81 条/9 模块/14 星标 + 附录 L/D/P/C 各 36 条/6 组/6 星标；33 行映射/五矩阵/六选一主条款位置/未启用裁剪/可追溯无孤儿/路线图非功能清单/前置映射无孤儿/C-F 底线/语言一致/埋点命中/DoD 六项；合计 225 本（⭐ 38 个） |
| 13 | 领域包原则校验 | PASS | templates/ai-coding/references/, skills/ai-coding-principles/scripts/check_principles.sh | 28 书 / 85 原则双向溯源，60s 超时即 FAIL |

## 二、失败项

- FAIL-placeholders: 机器校验退出码 2；证据: 上方原始输出；影响: 阻止交付。
  - 原始输出: /opt/homebrew/Cellar/python@3.15/3.15.2/Frameworks/Python.framework/Versions/3.15/Resources/Python.app/Contents/MacOS/Python: can't open file '/Users/qihoo/Desktop/project/UTinyCompiler/validators/check_placeholders.py': [Errno 2] No such file or directory
- FAIL-rule_verifiability: 机器校验退出码 2；证据: 上方原始输出；影响: 阻止交付。
  - 原始输出: /opt/homebrew/Cellar/python@3.15/3.15.2/Frameworks/Python.framework/Versions/3.15/Resources/Python.app/Contents/MacOS/Python: can't open file '/Users/qihoo/Desktop/project/UTinyCompiler/validators/check_rule_verifiability.py': [Errno 2] No such file or directory
- FAIL-agents_length: 机器校验退出码 2；证据: 上方原始输出；影响: 阻止交付。
  - 原始输出: /opt/homebrew/Cellar/python@3.15/3.15.2/Frameworks/Python.framework/Versions/3.15/Resources/Python.app/Contents/MacOS/Python: can't open file '/Users/qihoo/Desktop/project/UTinyCompiler/validators/check_agents_length.py': [Errno 2] No such file or directory
- FAIL-consistency: 机器校验退出码 2；证据: 上方原始输出；影响: 阻止交付。
  - 原始输出: /opt/homebrew/Cellar/python@3.15/3.15.2/Frameworks/Python.framework/Versions/3.15/Resources/Python.app/Contents/MacOS/Python: can't open file '/Users/qihoo/Desktop/project/UTinyCompiler/validators/check_consistency.py': [Errno 2] No such file or directory
- FAIL-skill_frontmatter: 机器校验退出码 2；证据: 上方原始输出；影响: 阻止交付。
  - 原始输出: /opt/homebrew/Cellar/python@3.15/3.15.2/Frameworks/Python.framework/Versions/3.15/Resources/Python.app/Contents/MacOS/Python: can't open file '/Users/qihoo/Desktop/project/UTinyCompiler/validators/check_skill_frontmatter.py': [Errno 2] No such file or directory
- FAIL-booklist: 机器校验退出码 2；证据: 上方原始输出；影响: 阻止交付。
  - 原始输出: /opt/homebrew/Cellar/python@3.15/3.15.2/Frameworks/Python.framework/Versions/3.15/Resources/Python.app/Contents/MacOS/Python: can't open file '/Users/qihoo/Desktop/project/UTinyCompiler/validators/check_booklist.py': [Errno 2] No such file or directory
- FAIL-instance_contract: 机器校验退出码 1；证据: 上方原始输出；影响: 阻止交付。
  - 原始输出: FAIL [ASSET_MISSING] 缺少必需资产：docs/design/traceability.md（证据: docs/design/traceability.md）
- FAIL-hooks: 机器校验退出码 1；证据: 上方原始输出；影响: 阻止交付。

## 三、修复建议

- 按上方 FAIL 项的原样输出定位 `文件:行号`，修正后重跑 `bash scripts/self-check.sh`。
- 占位符残留由 `SUPERPROJECT_*` 环境变量补齐后重跑 `bash scripts/init-project.sh`；不得手改模板骨架。
- 规则缺验证命令时同步更新 `validators/validation-matrix.md`，无命令的条款直接删除。

## 四、自动修复记录

| 轮次 | 修复项 | 改动文件 | 重跑结果 |
|---|---|---|---|
| 0 | 本轮无自动修复（校验器只读，不改写源文件） | 无 | 见汇总表 |

## 五、待办项（N/A，非失败）

- 10 上游状态: N/A（尚无规范上游报告，待 S0 复核）；下一步: 运行 bash scripts/fetch-upstream.sh 后重跑。

## 六、最终结论

最终结论: FAIL（阻止交付）：8 项机器校验未通过；中止原因见失败项，按建议修复后重跑，最多 3 轮。
