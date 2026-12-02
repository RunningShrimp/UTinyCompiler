# G4 背诵测试记录

记录日期：2026-12-01。对象：[AGENTS.md](../AGENTS.md) 的 R1–R8。

本次记录包含文档和命令结构检查，以及 2026-12-02 的本地实现验收。G4、G5 和 G5.5 已经用户确认。UTinyCompiler 已建立 Cargo workspace，编译器和 Agent-facing 发布门均有本地证据。

| 规则 | 复述结果 | 可执行验证 | 实际结果 |
|---|---|---|---|
| R1 | 实现前先查 Gate、已确认规格和任务清单。G5.5 已确认后进入实现阶段。 | grep -Eq '^. G5[.]5 .* 已确认 ' docs/INSTANCE.md | 已执行，命中 G5.5 已确认记录。 |
| R2 | 严格 TDD，先建立带测试 ID 的失败测试，保留红态，再实现并重跑同一测试。 | cargo test --locked --workspace --all-targets | workspace 测试入口已建立，持续记录红绿证据。 |
| R3 | 先验收独立 C0/Go0 CLI 冷缓存编译、VM 运行和失败诊断，再验收 Agent 能力。 | cargo test --locked --workspace --test compiler_cli；cargo test --locked --workspace --test compiler_oracle；cargo test --locked --workspace --test harness | 2026-12-02，普通 CLI 2/2、Compiler oracle 33/33、Harness 3/3。 |
| R4 | 只运行经校验的 IR，结果绑定实际快照，增量结果与强制全量等价。 | cargo test --locked --workspace --test ir_vm；cargo test --locked --workspace --test incremental_parity；cargo test --locked --workspace --test verification | 2026-12-02，IR 23/23、增量 4/4、验证 7/7。 |
| R5 | 新增第三方依赖须人工批准并留下记录。 | git status --short -- Cargo.toml Cargo.lock | 当前目录无 Git 元数据，无法用 HEAD 核对。Cargo 清单保持现有依赖，见 docs/acceptance/p0.md。 |
| R6 | 结论绑定来源与日期，未知信息标记 UNKNOWN，产品取舍以用户确认记录为准。 | grep -n 'UNKNOWN' ./docs/research/unknowns.md | 已执行，命中 UNKNOWN 清单。四层证据与 docs/INSTANCE.md 需人工复核。 |
| R7 | 收尾先跑命令区验证，不能绕过 Hooks 或 CI。 | bash scripts/self-check.sh --hooks | 2026-12-02，自检和受保护路径 Hook 样本通过。远程 CI 与实际事件触发待验证。 |
| R8 | 发布先通过 Compiler oracle，再通过 Harness contract，Agent 集成 OMTM 为 2/2。 | cargo test --locked --workspace --test compiler_oracle；cargo test --locked --workspace --test harness | 2026-12-02，两道门通过，OMTM 2/2。 |

## 记录结论

- 背诵：R1–R8 均能从总纲复述触发场景、动作和验证方式。
- 已执行：AGENTS.md 行数和结构检查、CLAUDE.md 导入检查、UNKNOWN 清单存在性检查、workspace 门禁、Compiler oracle、Harness 和 Hook 样本。
- 未完成：Git 依赖审计、远程 CI 和 Claude Code 实际事件触发仍待执行。
- 该记录不把未执行命令写成 PASS。G4、G5 和 G5.5 的人工确认状态以 `docs/INSTANCE.md` 为准。
