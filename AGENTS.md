<!-- SuperProject template v0.1.0 -->
# UTinyCompiler · AGENTS.md

## 命令

- 构建：`cargo build --locked --workspace`
- 测试：`cargo test --locked --workspace --all-targets`
- 格式：`cargo fmt --all -- --check`
- Lint：`cargo clippy --locked --workspace --all-targets -- -D warnings`
- 覆盖率：`cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`，工作区行覆盖率须 ≥ 80%。
- 自检：`bash scripts/self-check.sh`

目标工具链为 Rust 2024、Rust ≥ 1.85，从仓库根目录运行 Cargo workspace 命令。本项目定位为**纯原生多语言编译器基础设施**（上游 `LanguageFrontend` SPI × 分层 HIR/SSA LIR 与中端优化 × 下游 `CodegenBackend` SPI 调用本机 `clang`/`cc`/`ld` 产出原生二进制；内置 VM 仅作为兼容基线与 Miri/Loom 级验证 Oracle，不做胖虚拟机），严禁引入 Harness/Loop Engine 或 Agent 专用编排协议。用户本轮确认优先，项目范围内就近读取总纲。以 [项目宪法](docs/specs/constitution.md) 和 [规格](./docs/specs/README.md) 判定已承诺行为；历史验收流水见 [归档账本](./docs/archive/instance-ledger-2026-12.md)。

## When 开始实现

- R1 先查 `docs/project/INSTANCE.md` 的 Gate 批准记录与现行规格。确认架构边界后进入实现。验证：`grep -Eq '^. G5[.]5 .* 已确认 ' docs/project/INSTANCE.md`。
- R2 严格 TDD。用关联测试 ID 建立能失败的测试，保留红态输出，实现后重跑同一测试并保留绿态输出。验证：运行任务内验证命令并核对两次输出，最后跑 `cargo test --locked --workspace --all-targets`。

## When 改编译器或诊断渲染

- R3 坚守纯编译器 CLI（`check`/`build`/`run`/`graph`/`--explain`）与 `rustc` 级纯诊断反馈（`short`/`human`/`json`），严禁引入任何 Agent 控制信封字段。验证：`cargo test --locked --workspace --test compiler_cli`、`cargo test --locked --workspace --test compiler_oracle`、`cargo test --locked --workspace --test pure_compiler_cli_contract`、`cargo test --locked --workspace --test rustc_diagnostics_parity`。
- R4 只执行经校验的 IR，含 `error`（或 `--deny-warnings` 下含 `warning`）不得发布 `.utir`；增量与并行（`--jobs N`）须与 `--full --jobs 1` 严格字节级等价。验证：`cargo test --locked --workspace --test ir_vm`、`cargo test --locked --workspace --test incremental_parity`、`cargo test --locked --workspace --test v03_m5_parallel_incremental`。
- R5 人工批准前不得新增第三方依赖。验证：`git status --short -- Cargo.toml Cargo.lock`，清单或锁文件变化时核对 `git diff HEAD -- Cargo.toml Cargo.lock` 与 `docs/project/INSTANCE.md` 的批准记录。

## When 写规格或记录决策

- R6 把结论绑定到来源与日期，把无证据信息标为 `UNKNOWN`。产品和范围取舍以人的确认记录为准。验证：`grep -n 'UNKNOWN' ./docs/research/unknowns.md`，再核对 `docs/project/INSTANCE.md`。

## When 收尾或申请发布

- R7 提交前跑命令区全套验证并保留真实结果。禁止绕过 Hooks 或 CI。验证：`bash scripts/self-check.sh` 结合真实构建/测试/覆盖率输出复核。
- R8 发布前核对纯编译器四道门：Compiler Oracle、Diagnostics Quality Oracle、Incremental/Parallel Parity 与 Frontend SPI Contract。验证：`cargo test --locked --workspace --test compiler_oracle`、`cargo test --locked --workspace --test rustc_diagnostics_parity` 与 `cargo test --locked --workspace --test frontend_spi_contract`。

## 背诵测试

按编号复述每条规则的触发场景、动作和验证方式，记录到 [G4 背诵测试](./docs/agents-recall.md)。规则与验证命令见 [验证矩阵](validators/validation-matrix.md)。
