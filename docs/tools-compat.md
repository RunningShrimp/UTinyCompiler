<!-- SuperProject template v0.1.0 -->
# 工具适配

项目总纲存放在 [AGENTS.md](../AGENTS.md)。工具适配仅登记如何加载总纲，阶段状态见 [docs/project/INSTANCE.md](./project/INSTANCE.md)。

| 工具 | 加载方式 | G4 核对 |
|---|---|---|
| Codex 及支持 AGENTS.md 的工具 | 以项目根的 [AGENTS.md](../AGENTS.md) 为入口 | 检查根文件和命令区 |
| Claude Code | [CLAUDE.md](./CLAUDE.md) 首行正文以 `@AGENTS.md` 导入 | `grep -qx '@AGENTS.md' CLAUDE.md` |

Cursor 前端规则适用于 Web 前端目录，本项目的 L-C 已关闭。其他工具适配由实际使用需求触发。G5 负责正式 Hook、pre-commit 与 CI。运行时技能见 [技能范围](skills-scope.md)。

S6 渲染时已有的 `AGENTS.md` 和 `CLAUDE.md` 为主文件。上游同名模板差异由 `init-project.sh` 输出为 `*.suggested.md`，按 [上游合并记录](upstream/merge-notes.md) 审查。
