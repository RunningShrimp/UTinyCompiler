<!-- SuperProject template v0.1.0 -->
# UTinyCompiler · AGENTS.md

## 命令

- 构建：`cargo build --locked --workspace`
- 测试：`cargo test --locked --workspace --all-targets`
- 格式：`cargo fmt --all -- --check`
- Lint：`cargo clippy --locked --workspace --all-targets -- -D warnings`
- 覆盖率：`cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`，工作区行覆盖率须 ≥ 80%。
- 自检：`bash scripts/self-check.sh`，脚本随实例化落地。

目标工具链为 Rust 2024、Rust ≥ 1.85，从仓库根目录运行 Cargo workspace 命令。G4、G5 和 G5.5 已由用户确认，当前进入实现阶段。用户本轮确认优先，项目范围内就近读取总纲。以 [项目宪法](./docs/constitution.md) 和 [规格](./docs/specs/README.md) 判定已承诺行为。

## When 开始实现

- R1 先查 `docs/INSTANCE.md` 的 Gate 记录、已确认规格和 `./docs/tasks.md` 的验收条款。G5.5 已确认后进入实现阶段。验证：`grep -Eq '^. G5[.]5 .* 已确认 ' docs/INSTANCE.md`。
- R2 严格 TDD。用关联测试 ID 建立能失败的测试，保留红态输出，实现后重跑同一测试并保留绿态输出。验证：运行任务内验证命令并核对两次输出，最后跑 `cargo test --locked --workspace --all-targets`。

## When 改编译器或集成接口

- R3 首版交付可独立使用的 C0、Go0 编译器。先验证普通 CLI 冷缓存构建、VM 运行与失败诊断，再验证基于同一核心的 Agent 能力。验证：`cargo test --locked --workspace --test compiler_cli`、`cargo test --locked --workspace --test compiler_oracle`，然后运行 `cargo test --locked --workspace --test harness`。
- R4 只执行经校验的 IR，诊断、运行和证据绑定实际快照。增量须与强制全量等价。验证：`cargo test --locked --workspace --test ir_vm`、`cargo test --locked --workspace --test incremental_parity` 和 `cargo test --locked --workspace --test verification`。
- R5 人工批准前不得新增第三方依赖。验证：`git status --short -- Cargo.toml Cargo.lock`，清单或锁文件变化时核对 `git diff HEAD -- Cargo.toml Cargo.lock` 与 `docs/INSTANCE.md` 的批准记录。

## When 写规格或记录决策

- R6 把结论绑定到来源与日期，把无证据的访谈、市场和发布信息标为 `UNKNOWN`。产品和范围取舍以人的确认记录为准。验证：`grep -n 'UNKNOWN' ./docs/research/unknowns.md`，再核对 `./docs/research/evidence.md` 的四层证据与 `docs/INSTANCE.md`。

## When 收尾或申请发布

- R7 提交前跑命令区验证并保留真实结果。禁止绕过 Hooks 或 CI。验证：`bash scripts/self-check.sh --hooks` 校验门禁配置，结合实际 Hook 和 CI 输出复核。
- R8 先核对 Compiler oracle，再核对 Harness contract 和 Agent 集成 OMTM 2/2。验证：`cargo test --locked --workspace --test compiler_oracle` 和 `cargo test --locked --workspace --test harness`，分别查两道门与每个语言的证据。

## 背诵测试

按编号复述每条规则的触发场景、动作和验证方式，记录到 [G4 背诵测试](./docs/agents-recall.md)。出现遗漏时先精简规则再重测。规则与验证命令见 [验证矩阵](./docs/validators/validation-matrix.md)。
