# G4 背诵测试（现行 R1–R8 口径）

更新：2026-12-11。规则原文与验证命令见 [AGENTS.md](../AGENTS.md)，验证矩阵见 [validation-matrix.md](validators/validation-matrix.md)。历史版本（2026-12-02 旧口径）已作废：其中「无 Git 元数据」「Harness contract / OMTM」等表述与现行纯编译器定位不符，按「作废留痕」规则不再保留原文，口径以本文件与 AGENTS.md 为准。

## 逐条背诵

| 规则 | 触发场景 | 动作 | 验证方式 | 最近实测 |
|------|----------|------|----------|----------|
| R1 | 任何实现开始前 | 先查 `docs/project/INSTANCE.md` Gate 批准记录与现行规格，确认架构边界 | `grep -Eq '^. G5[.]5 .* 已确认 ' docs/project/INSTANCE.md` | G5.5 已确认（2026-12-01 用户批准），grep 通过 |
| R2 | 写功能/修 bug | 严格 TDD：先立能失败的关联测试 ID，保留红态输出，实现后重跑同一测试留绿态 | 任务内验证命令两次输出比对 + `cargo test --locked --workspace --all-targets` | 全仓 954 passed / 0 failed（2026-12-11，HEAD a29b510） |
| R3 | 改编译器或诊断渲染 | 坚守纯编译器 CLI 与 rustc 级纯诊断，禁止 Agent 控制信封字段 | compiler_cli / compiler_oracle / pure_compiler_cli_contract / rustc_diagnostics_parity 四套 | 四套全绿（同上门禁批次） |
| R4 | 发布/执行 IR | 只执行经校验的 IR；增量与并行须与 `--full --jobs 1` 字节级等价 | ir_vm / incremental_parity / v03_m5_parallel_incremental | 全绿（同上门禁批次） |
| R5 | 想加第三方依赖 | 先获人工批准并留痕，再动 Cargo.toml | `git status --short -- Cargo.toml Cargo.lock` 并核对 INSTANCE 批准记录 | llvm/wasm-ld 与 cargo-llvm-cov 均经批准留痕；Cargo 清单未新增第三方依赖 |
| R6 | 写规格或记录决策 | 结论绑定来源与日期，无证据信息标 UNKNOWN，取舍以用户确认记录为准 | `grep -n 'UNKNOWN' ./docs/research/unknowns.md` + 核对 INSTANCE | 通过（2026-12-11 复核） |
| R7 | 提交/收尾 | 跑命令区全套验证并保留真实结果，禁止绕过 Hooks 或 CI | `bash scripts/self-check.sh` | PASS exit 0（2026-12-11 实测） |
| R8 | 发布前 | 核对纯编译器四道门：Compiler Oracle、Diagnostics Quality Oracle、Incremental/Parallel Parity、Frontend SPI Contract | compiler_oracle / rustc_diagnostics_parity / frontend_spi_contract | 全绿（同上门禁批次） |

## 覆盖率门

`cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`：2026-12-11 于 41e93fe 实测 exit 0，行覆盖率 117,940/144,680 = 81.52%（CI 已有同口径 coverage job）。

## 附加协作纪律（T25 落盘，docs/coding/）

- worktree 隔离：多代理并发必须独立 `git worktree` + 独立 `CARGO_TARGET_DIR`，主线只整合源码提交。
- Doer/Reviewer 分离：实现与审查独立上下文；对照实验量化协议组解决率 100% vs 裸跑组 70.8%。
- CIVCE 五步闭环与 Parallelize Last：见 [commit-and-pr.md](coding/commit-and-pr.md) 与 [self-repair.md](coding/self-repair.md)。

## 记录结论

- R1–R8 均能从总纲复述触发场景、动作和验证方式（上表）。
- 实测口径：2026-12-11 门禁批次（HEAD a29b510，954/0）。G4、G5 和 G5.5 的人工确认状态以 `docs/project/INSTANCE.md` 为准。
