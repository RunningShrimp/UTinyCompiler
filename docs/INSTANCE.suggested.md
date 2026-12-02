<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 实例记录修订建议

> 原文件 `docs/INSTANCE.md` 保留。本文件只记录本轮审查发现的需要人工合并的修订，不代表 Gate 自动通过。

## 修订项

| finding_id | 原记录 | 建议修订 | 证据 |
|---|---|---|---|
| LAYOUT-001 | 当前实例记录位于 `docs/INSTANCE.md` | 继续按旧布局读取，或由人工迁移到 `docs/project/INSTANCE.md` 后删除旧记录。两者不得并存。 | SuperProject `validators/layout.py` 与 `scripts/bootstrap/init-existing.sh` |
| STATE-001 | “workspace 门禁已有运行证据”与旧的“Cargo 工程不存在”并存 | 以 2026-12-02 实际命令为准更新 `docs/agents-recall.md`、`docs/coding/implementation-contract.md` 和 `docs/g55-contract.md`。 | `cargo build --locked --workspace`、`cargo test --locked --workspace --all-targets`、`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings` 均退出 0 |
| RELEASE-001 | G5/G5.5 已确认 | 保留为人工确认记录；Compiler oracle、Harness、CLI、覆盖率和集中式验证报告仍为待执行。 | `cargo test --locked --workspace --test compiler_oracle` 退出 101；`cargo test --locked --workspace --test harness` 退出 101；`cargo run --locked -p utiny-cli -- --help` 退出 2；`cargo llvm-cov ...` 不可用 |
| LINK-001 | `docs/tools-compat.md` 链接 `./CLAUDE.md` | 改为 `../CLAUDE.md`。 | 目标 `docs/CLAUDE.md` 不存在，根 `CLAUDE.md` 存在 |
| MATRIX-001 | 测试设计的 TEST ID 全部 pending | 为已存在的 library-level 测试补真实测试 ID 和命令证据，CLI/oracle/harness 继续保持 pending。 | `tests/artifact.rs`, `tests/c0.rs`, `tests/go0.rs`, `tests/ir_vm.rs`, `tests/snapshot.rs` |
| PROJECT-001 | `PROJECT_CODE: SuperProject` | 保留模板固定值，另用 `PROJECT_NAME: UTinyCompiler` 标识实例，避免把模板身份误读为业务项目身份。 | SuperProject `templates/INSTANCE.md.tpl` |
