<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 完成定义

每项任务六项全部满足才算完成。workspace 基础门禁已经可执行，任务级 Compiler oracle、Harness、覆盖率和发布命令仍需按清单逐项运行。

| # | 项目 | 判据 | 验证命令 |
|---|---|---|---|
| 1 | 规格验收 | 任务对应规格为 G2 已确认，AC 和测试 ID 有证据，未突破本期不做 | grep -q 'G2 已确认' docs/specs/SPEC-IR-001.md && rg -n 'SPEC-|TEST-' docs/tasks.md docs/detailed-design/traceability.md |
| 2 | 静态质量 | rustfmt、Cargo check 和 Clippy 通过 | cargo fmt --all -- --check && cargo check --locked --workspace --all-targets && cargo clippy --locked --workspace --all-targets -- -D warnings |
| 3 | 测试 | 全部测试通过，Compiler oracle 先于 Harness contract | cargo test --locked --workspace --all-targets && cargo test --locked --workspace --test compiler_oracle && cargo test --locked --workspace --test harness |
| 4 | 覆盖率 | 工作区行覆盖率至少 80% | cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80 |
| 5 | 自检 | 文档、schema、Hook 和规则自检通过 | bash scripts/self-check.sh |
| 6 | 提交格式 | Conventional Commits、一提交一件事、没有绕过 Hook | git log -1 --pretty=%s |

## 记录格式

每项交付在报告中记录 DoD | 1:<状态> | 2:<状态> | 3:<状态> | 4:<状态> | 5:<状态> | 6:<状态>。未执行写待执行，不得写 PASS。
