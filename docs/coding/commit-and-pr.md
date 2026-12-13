<!-- SuperProject template v0.1.0 -->
# 提交与评审

每个检查点只处理一个任务或一个可回滚行为。功能、格式化和无关文档不混提。提交信息使用 Conventional Commits，提交信息原文取自 `docs/tasks/tasks.md` 对应任务块的「Git 检查点」行。

## 写入边界（DAG 纪律）

任何任务开工前先读 `docs/tasks/tasks.md` 对应块与 DAG 设计节，把「写入边界」当作硬约束：
- 边界内路径可写；边界外一律不动（含 `Cargo.toml`/`Cargo.lock` 的零污染断言，如 T24）。
- 他方会话文件（如 `.deja/`、进行中的设计/评审文档）永不 stage。
- 越界需求回到任务契约修订（captain amend），不用「顺手改」绕过。

## git worktree 隔离

多 Agent 并行时禁止共享一个可写检出：
- 每个 Doer/Reviewer 在独立 `git worktree`（分支前缀 `refactor/`，目录置于检出外如 `/tmp/wt-<task>`）内工作；主检出保持只读。
- worktree 内只允许本任务写入边界内的文件；提交前 `git status --short` 不得出现边界外路径。
- 收尾只合并提交链，不把 worktree 本地产物（`target/`、临时文件）带进主检出。

## Doer/Reviewer 审查协议

- Doer 与 Reviewer 必须是**独立上下文**：Reviewer 不复用 Doer 的会话、推理或未验证中间结论，只读提交 diff、证据文档与真实命令输出。
- Reviewer 复跑任务块「验证命令」原文；任何断言不得以 Doer 的自述替代。
- 评审正文固定包含三段。

## 范围

引用任务、规格、AC 和测试 ID，说明用户可观察行为。

## 验证

列出实际运行命令和退出状态。Compiler oracle 和 Harness contract 分开记录。未运行的 Cargo、Hook 或覆盖率命令标记待执行。

## 回滚

列出可回滚提交和产物边界。失败的 build 不替换已有可运行 .utir，失败的缓存写入不发布未完成条目。

验证：git log -1 --pretty=%s。
