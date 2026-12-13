<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 产物审查记录

- 审查日期：2026-12-02（Asia/Shanghai）
- 审查范围：`AGENTS.md`、`CLAUDE.md`、`docs/`、`scripts/`、`.claude/settings.json`、`.github/workflows/ci.yml`、Rust workspace 与测试目标
- 处理方式：只读审查；原文件未覆盖，建议修改写入 `*.suggested.md`

## 结论

当前文档和库级测试可以支持继续实现，不能作为首版发布通过证明。`bash scripts/self-check.sh`、Cargo build、Cargo check、Cargo test、fmt、Clippy 已实际通过。覆盖率工具、普通 CLI、Compiler oracle、Harness contract 和集中式 `docs/verification/validation-report.md` 尚未形成通过证据。

## 发现

| finding_id | severity | claim | evidence | recommendation |
|---|---|---|---|---|
| LAYOUT-001 | P1 | 实例使用旧 `docs/project/INSTANCE.md`，现行 SuperProject 布局校验器原先只识别 `docs/project/INSTANCE.md` 与根 `docs/project/INSTANCE.md`。 | `docs/project/INSTANCE.md:1-4`; SuperProject `validators/layout.py` | 使用本轮模板修复后的兼容识别，之后人工迁移为 canonical 布局并删除旧记录 |
| STATE-001 | P1 | 文档对当前实现状态相互矛盾。 | `docs/project/INSTANCE.md:213-218`; `docs/agents-recall.md:15-22`; `docs/coding/implementation-contract.md:30-32` | 采用真实命令输出更新旧段落，保留历史状态说明并标记过时 |
| RELEASE-001 | P1 | 普通 CLI 尚未实现，发布门测试目标不存在。 | `crates/utiny-cli/src/main.rs:1-6`; `cargo test --locked --workspace --test compiler_oracle` 退出 101；`cargo test --locked --workspace --test harness` 退出 101 | 先完成 CLI 与两道发布门，再更新 Gate 证据 |
| LINK-001 | P2 | 工具适配文档存在相对链接断链。 | `docs/tools-compat.md:9` | 采用 `docs/tools-compat.suggested.md` 的 `../CLAUDE.md` |
| TRACE-001 | P2 | 测试设计有 36 个 TEST ID，但实现测试文件未绑定这些 ID，状态仍为 pending。 | `docs/design/test-design.md:8-43`; `tests/*.rs` | 逐个测试目标登记 TEST ID、红绿输出和证据路径 |
| VERIFY-001 | P1 | 没有集中式验证报告，无法按工作流归档本轮验证证据。 | `workflows/WORKFLOW.md:47`; 目标无 `docs/verification/` | 创建并提交真实验证报告，未通过项保持 pending |
| COVER-001 | P1 | 80% 覆盖率未验证。 | `cargo llvm-cov ...` 退出 101：当前环境没有该 Cargo 子命令 | 安装并锁定工具后运行命令，提交 LCOV 路径和退出码 |

## 已验证命令

| 命令 | 结果 |
|---|---|
| `bash scripts/self-check.sh` | 0 |
| `bash scripts/self-check.sh --hooks` | 0，当前脚本未单独运行外部 Hook |
| `cargo build --locked --workspace` | 0 |
| `cargo check --locked --workspace --all-targets` | 0 |
| `cargo test --locked --workspace --all-targets` | 0，19 项测试通过 |
| `cargo fmt --all -- --check` | 0 |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | 0 |
| `cargo test --locked --workspace --test compiler_oracle` | 101，测试目标不存在 |
| `cargo test --locked --workspace --test harness` | 101，测试目标不存在 |
| `cargo run --locked -p utiny-cli -- --help` | 2，CLI 明确报告尚未实现 |
| `cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80` | 101，`cargo llvm-cov` 不可用 |

## 人工确认

以下事项需要用户确认后才能合并建议稿：实例记录迁移到 `docs/project/INSTANCE.md` 的时间和删除旧记录的方式；是否将现有库级测试正式绑定到哪些 TEST ID；覆盖率工具安装方式；CLI 与发布门的实现顺序。
