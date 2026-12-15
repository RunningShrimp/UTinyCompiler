<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 实现合约

状态：G5.5 已确认，日期：2026-12-01。

## 编码铁律

| 编号 | 条款 | 验证 |
|---|---|---|
| IC-1 | 每个实现变更必须引用已确认规格、AC 和 docs/design/traceability.md 测试 ID | rg -n 'SPEC-|TEST-' docs/tasks/tasks.md docs/design/traceability.md |
| IC-2 | 先写失败测试，再实现最小行为，最后重跑同一测试。编译器核心测试和 CLI 测试共享 Driver 语义 | rg -n '先写失败测试|先测后码' docs/design/test-design.md docs/tasks/tasks.md |
| IC-3 | 首先完成 C0/Go0 普通 CLI 从空缓存到 .utir build/run 和失败产物保护，再接入 Agent-friendly 能力和 Harness | rg -n 'T0[1-5]|Compiler oracle|Harness contract' docs/tasks/tasks.md |
| IC-4 | 只有 VerifiedIr 可以进入 VM，诊断、运行和证据绑定实际源码快照，增量结果逐步等价于强制全量 | rg -n 'VerifiedIr|快照|全量|等价' docs/specs/constitution.md docs/design docs/tasks/tasks.md |
| IC-5 | 不自行新增直接依赖。依赖变更必须有需求、替代方案、Rust 1.85 兼容性和人工批准记录 | rg -n '新增直接依赖|人工批准|依赖' docs/specs/constitution.md AGENTS.md |
| IC-6 | 不把未运行的命令写成通过，不降低覆盖率或删测试来消除失败 | rg -n '未执行|不把未执行|覆盖率|不得删测试' docs/agents-recall.md docs/design/test-design.md |

## 提交和修复

- 一次提交只包含一个功能、修复或纯重构，功能与格式化不混提。
- 每个可回滚步骤使用独立 Git 检查点。提交信息使用 Conventional Commits。
- lint、测试或类型检查失败时，读取完整错误，修复并复跑，最多三轮。第三轮仍失败时停止并记录现象、已排除项和需要的人工决策。
- 禁止 --no-verify、跳过 Hook、绕过 CI、修改门禁阈值或删除失败测试。

验证命令：cargo fmt --all -- --check、cargo test --locked --workspace --all-targets、cargo clippy --locked --workspace --all-targets -- -D warnings、bash scripts/self-check.sh。

## 范围边界

只实现 docs/tasks/tasks.md 中未完成任务。原生后端、包管理、网络服务、MCP、IDE、自动修改源码和多 Agent 调度属于延期或外部职责。发现范围外需求时登记并回到产品或规格 Gate。

## 当前技术债和热点

当前没有 Git 元数据、源代码、Cargo 工程或提交历史，热点清单和历史技术债为 UNKNOWN。实现第一轮建立 Git 后，按 git log --numstat 填写热点。当前债务是建立最小 Cargo 工程和测试 fixtures，目标是实现阶段 T01，状态为待开始。

## 实现取舍

| 编号 | 取舍点 | 决策 | 理由 |
|---|---|---|---|
| DEC-001 | 首版执行后端 | utiny-vm32-v1 确定性解释器 | 避免首版引入 ABI、链接器和主机差异 |
| DEC-002 | Agent 集成顺序 | Compiler oracle 先于 Harness contract | 先证明编译器自身语义和执行正确性 |
| DEC-003 | 缓存边界 | CLI 文件级解析缓存，Session 保留有限分析基线 | 先证明增量与全量等价，再扩大缓存范围 |

## Never

G5.5 已确认，当前允许进入实现阶段。不修改已合并迁移。不覆盖用户文件。不以文档存在替代运行证据。
