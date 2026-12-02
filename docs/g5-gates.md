<!-- SuperProject template v0.1.0 -->
# G5 门禁

状态：G5 已确认，日期：2026-12-01。

G5 将生产级质量档位落成可复制的 Cargo、CI 和 PreToolUse 配置。它承接已确认的 Rust 2024、最低 Rust 1.85、严格 TDD、规格先行、AI 不自行新增依赖和 80% 行覆盖率要求。它不产生业务代码，也不替代 G5.5 编码合约。

## 门禁顺序

1. `cargo fmt --all -- --check`
2. `cargo build --locked --workspace`
3. `cargo check --locked --workspace --all-targets`
4. `cargo clippy --locked --workspace --all-targets -- -D warnings`
5. `cargo test --locked --workspace --all-targets`
6. `cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`
7. `cargo test --locked --workspace --test compiler_oracle`
8. `cargo test --locked --workspace --test harness`
9. `bash scripts/self-check.sh`

工作流位于 `.github/workflows/ci.yml`。它在实现阶段运行同一组命令，并在任一步失败时阻止合并。

## Hook 边界

`.claude/settings.json` 注册 `PreToolUse`。`scripts/pretool-protect.py` 拒绝修改 `.env` 和 `Cargo.lock`。本项目没有业务迁移目录，因此没有迁移保护规则。

## 不适用项

- UI 与无障碍检查：本项目只有本地 CLI 和 Rust 库，没有 UI 表面。
- 数据库迁移检查：本项目没有业务持久化或数据库迁移。
- SBOM 发布：依赖和发布打包尚未存在，进入实现和发布阶段后再配置。

## 当前证据

2026-12-02，本地 workspace 门禁、Compiler oracle 和 Harness contract 均通过。远程 CI 与 Claude Code 事件触发尚待验证。命令结果与日志索引见 [P0 验收报告](./acceptance/p0.md)。
