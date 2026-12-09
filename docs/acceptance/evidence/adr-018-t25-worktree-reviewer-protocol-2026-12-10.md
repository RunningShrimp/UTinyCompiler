# ADR-018 · T25 证据：git worktree 隔离协作与 Doer/Reviewer 审查协议（OPT-12 · Wave 4）

日期：2026-12-10 · 分支 `refactor/driver-process-launcher` · 任务：OPT-018 DAG Wave 4 T25

## 交付

- `docs/coding/commit-and-pr.md`：新增三节——**写入边界**（任务块边界为硬约束、他方文件永不 stage、越界走契约修订）、**git worktree 隔离**（独立 worktree / `refactor/` 分支 / 主检出只读 / 收尾不带走本地产物）、**Doer/Reviewer 审查协议**（独立上下文、Reviewer 只读 diff+证据+真实命令输出、复跑验证命令原文）。保留原三段评审正文与 checkpoint 取自 tasks.md 的约定。
- `docs/coding/self-repair.md`：三轮上限表格保留，新增 **Constrain → Inform → Verify → Correct → Escalate** 五步闭环定义与 **Parallelize Last** 原则（先串行到每步有验证命令、写入边界互不相交才并行、并行分支各自走 Doer/Reviewer 闭环、汇合后全量门禁），并补升级路径（三轮失败 → handoff 账本 → 阻塞原因 + 人工决策项）。
- `.deja/live_rules.jsonl`：20 → 4 条。**清除 16 条**（清单）：
  - P2 时代单文件写入边界 3 条（工作已提交闭环）：`a64af06e5c`（memory.rs）、`99a5b88508`（dyn_runtime.rs）、`70efa50da4`（verify.rs）。
  - 历史会话临时并发补丁 13 条：`d92466f606`、`254bd5dc2a`、`798f57a545`、`a1f1099043`、`8506c3bda3`、`af75ccb12b`、`56b002ae6e`、`09d1fa35d2`、`7d30869631`、`aeb02b3d8c`、`717efcb96d`（会话级禁改域/共享工作树互斥），以及 write/edit 纪律重复条 `c180b45b62`、`4edf1d0722`（与保留条 `fca77caa43` 语义重复）。
  - 保留 4 条真通用纪律：`6443570f77`（禁 git reset/clean/rebase）、`fca77caa43`（源码只经 write/edit 写入）、`7a6fadb079`（禁新增第三方依赖，R5）、`d9a0def322`（lift_v1_v2 等价性测试方法论）。
- `docs/validators/validation-matrix.md`：新增 **C-G 协作纪律**行——铁律「worktree 隔离与 Doer/Reviewer 独立上下文写进流程文档，live_rules 无过时临时互斥」；验证命令用 `grep -cE '写入边界|worktree 隔离|Doer/Reviewer|Constrain|Parallelize Last'`（两文档 6+5 命中；选 grep 而非 rg 保证本机可执行，与既有 rg 风格行的差异在此留痕）。

## 门禁

- `bash scripts/self-check.sh` → **PASS**（T25 验证命令原文，覆盖 fmt/clippy/测试/覆盖率/llms 同步全链）。
- 文档任务无代码产物：根 src 零改动（T23 基线 146 块 918 passed 不受影响）；`git diff --exit-code -- Cargo.toml Cargo.lock` 仍为零污染。

## 边界留痕

- 写入边界（tasks.md）：`docs/coding/commit-and-pr.md`、`docs/coding/self-repair.md`、`.deja/live_rules.jsonl`；validation-matrix.md 属 DAG T25 节验收 3 明确授权的「同步更新」项。`.deja/` 不入库，规则清理清单以本证据文档为准（git 无 diff 可查）。
