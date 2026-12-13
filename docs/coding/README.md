<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 编码合约

G5.5 产出。G5 和 G5.5 已由用户确认，当前进入实现阶段。实现仍须遵守本目录的编码合约和已确认规格。

本目录只规定如何实现和验收已确认规格。UTinyCompiler 的实现顺序是普通 CLI 编译器主路径、Compiler oracle、Agent-friendly 能力、Harness contract。详细需求仍以 docs/specs/ 为准，任务顺序以 docs/tasks/tasks.md 为准。

| 文件 | 用途 |
|---|---|
| implementation-contract.md | 实现铁律、提交粒度、自修复、范围边界和决策记录 |
| definition-of-done.md | 六项完成定义 |
| style-and-naming.md | Rust 可读性、命名、错误信息和格式 |
| language-idioms.md | Rust 2024 约定、C0/Go0 前端边界 |
| commit-and-pr.md | 检查点和提交说明 |
| self-repair.md | 最多三轮失败修复 |
| secure-coding.md | 输入、依赖、路径和敏感数据底线 |
| observability.md | 编译器事件和证据记录 |

运行时技能从 ../skills-scope.md 中列出的范围挂载。Cargo workspace 和基础测试目标已经建立，Compiler oracle、Harness、覆盖率和发布门仍按任务清单执行。
