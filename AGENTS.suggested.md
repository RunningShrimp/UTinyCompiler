<!-- SuperProject template v0.1.0 -->
# UTinyCompiler · AGENTS.md

## 命令

- 构建：`cargo build --locked --workspace`
- 测试：`cargo test --locked --workspace --all-targets`
- 格式：`cargo fmt --all -- --check`
- Lint：`cargo clippy --locked --workspace --all-targets -- -D warnings`
- 覆盖率：`cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`，当前环境尚未安装 `cargo-llvm-cov`，因此覆盖率仍为 UNKNOWN。
- 文档与 Hook 自检：`bash scripts/self-check.sh`；Hook 实际拒绝样例：`printf '%s' '{"tool_input":{"file_path":"Cargo.lock"}}' | python3 scripts/pretool-protect.py --root . --protected .env --protected Cargo.lock`。

## 项目概览

UTinyCompiler 首版提供可独立使用的 C0 和 Go0 本地编译器，并通过同一编译核心为 Agent 提供结构化诊断和验证证据。命令行入口在 `crates/utiny-cli/`，编译流程由 `crates/utiny-driver/` 组织，核心规格位于 `docs/specs/`。

当前库级 C0/Go0 与 Verified IR 测试已经通过。普通 CLI 仍未实现，Compiler oracle、Harness contract 和覆盖率门禁尚未通过，不能据此声明首版可发布。

## When 开始实现

- R1 先查 `docs/INSTANCE.md` 的 Gate 记录、已确认规格和 `docs/tasks.md` 的验收条款。G5.5 的人工确认记录存在，但仍需通过当前布局校验器确认后进入实现阶段。验证：`python3 -B -c "from pathlib import Path; p=Path('docs/INSTANCE.md'); assert p.is_file() and 'G5.5' in p.read_text()"`。
- R2 严格 TDD。测试 ID 必须同时出现在测试设计、测试代码或测试证据中。验证：`rg -n 'TEST-' docs/detailed-design/test-design.md docs/detailed-design/traceability.md tests`。

## When 改编译器或集成接口

- R3 先完成普通 C0/Go0 CLI 冷缓存构建、VM 运行和失败诊断，再验证 Agent Harness。验证：`cargo test --locked --workspace --test compiler_oracle`、`cargo test --locked --workspace --test harness`。
- R4 只执行经校验的 IR，诊断、运行和证据绑定实际快照；增量结果须与强制全量等价。验证：`cargo test --locked --workspace --test ir_vm`、`cargo test --locked --workspace --test incremental_parity`、`cargo test --locked --workspace --test verification`。
- R5 人工批准前不得新增第三方依赖。验证：`git status --short -- Cargo.toml Cargo.lock`；当前目录不是 Git 工作树时标记 UNKNOWN。

## When 写规格或记录决策

- R6 结论绑定来源和日期，无证据内容标记 `UNKNOWN`。人工 Gate 记录只能证明文档记录存在，不能替代命令输出、审批 ID 或发布证据。验证：`grep -n 'UNKNOWN' docs/research/unknowns.md docs/INSTANCE.md`。

## When 收尾或申请发布

- R7 提交前运行基础命令、`bash scripts/self-check.sh --hooks` 和 CI 对应命令，保留退出码和关键输出。禁止绕过 Hooks 或 CI。
- R8 只有 Compiler oracle、Harness contract、覆盖率阈值和发布清单全部有真实证据时，才可标记可发布。验证：`test -f docs/verification/validation-report.md && cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`。

## 背诵测试

按编号复述每条规则的触发场景、动作和验证方式，记录到 `docs/agents-recall.md`。发现规则与实际状态冲突时，先更新建议稿和验证证据，再由人合并。
