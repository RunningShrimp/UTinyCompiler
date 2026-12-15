# ADR-018 任务 DAG（2026-12-07）

本文把 [ADR-018 合规审查](../acceptance/adr-018-compliance-audit-2026-12-06.md) 列出的缺口拆成可并行推进的任务图。DAG 只定义推进顺序和多代理的写入边界，不改变 ADR-018 各阶段的验收条件。

## 目标

按 ADR-018 的五个阶段推进到可验证的出口：

1. Phase 2：12 个 profile 统一走 HIR → LIR → verify_lir_ssa → PassManager → c11-emit / native，并以 VM 作为差分 oracle。
2. Phase 3：`utiny.abi.v1` 类型布局、调用约定、符号与链接边界校验，以及真实混编工程。
3. Phase 4：`utiny-query` 红绿增量查询与 `utiny-frontends/common` 公共前端层。
4. Phase 5：`--miri`、`--explore-concurrency`、wasm32、直接 `.o` 输入与过程间分析。
5. 贯穿项：覆盖率 ≥80%、Linux / Rust 1.85 平台矩阵、纯编译器 CLI 与诊断契约不回退。

## DAG

```
P0.1 基线 + DAG 文档
 ├─> P0.2 Phase 2 出口矩阵测试（12 profile 的代表程序）
 ├─> P0.3 逐 profile lowering 缺口矩阵
 │    └─> P2.1 LIR 类型/指令扩展
 │         ├─> P2.2 各前端 lowering 补齐
 │         ├─> P2.3 c11-emit 覆盖面补齐
 │         └─> P3.1 utiny.abi.v1 校验器
 ├─> P0.4 C0 / Go0 从 IR v1 迁到 IR v2 的可行性
 │    └─> P2.2
 ├─> P0.5 c11-emit 覆盖缺口
 │    └─> P2.3
 ├─> P0.6 SPEC-ABI-001 草案
 │    └─> P3.1
 ├─> P0.7 CLI USAGE / 可发现性
 └─> P0.8 Phase 4 / 5 就绪度与最小切口设计
      ├─> P4.1 utiny-query 红绿查询引擎
      ├─> P4.2 utiny-frontends/common
      ├─> P5.1 utiny check --miri
      ├─> P5.2 --explore-concurrency（有界 DPOR）
      ├─> P5.3 wasm32 / wasm-ld
      └─> P5.4 直接 .o 输入与过程间分析

P2.2 + P2.3 ─> P2.4 12 profile 三方差分矩阵（VM / native -O0 / native -O2）
P3.1 ─> P3.2 三个真实混编工程（C+Go、Rust+C、C+++C）
V.1 平台矩阵（Linux x86_64/aarch64、Rust 1.85）
V.2 覆盖率与证据日志
```

## 节点与写入边界

| 节点 | 交付物 | 主要写入范围 | 依赖 |
| --- | --- | --- | --- |
| P0.1 | DAG 文档与基线记录 | `docs/design/`、`docs/acceptance/evidence/` | — |
| P0.2 | `tests/phase2_exit_matrix.rs`，12 profile 代表程序 | `tests/` | P0.1 |
| P0.3 | `docs/acceptance/evidence/phase2-lowering-matrix.md` | `docs/acceptance/evidence/` | P0.1 |
| P0.4 | `docs/acceptance/evidence/c0-go0-v2-migration.md` | `docs/acceptance/evidence/` | P0.1 |
| P0.5 | `docs/acceptance/evidence/c11-emit-coverage.md` | `docs/acceptance/evidence/` | P0.1 |
| P0.6 | `docs/specs/SPEC-ABI-001-utiny-abi-v1.md` | `docs/specs/` | P0.1 |
| P0.7 | CLI USAGE 与契约测试 | `crates/utiny-cli/` | P0.1 |
| P0.8 | `docs/acceptance/evidence/phase4-5-readiness.md` | `docs/acceptance/evidence/` | P0.1 |
| P2.1 | `LirType` / `LirInst` 扩展与 verifier/pass 回归 | `crates/utiny-lir/` | P0.3, P0.4 |
| P2.2 | 各前端 lowering 与测试 | 按前端 crate 拆分，禁止跨前端互相依赖 | P2.1 |
| P2.3 | c11-emit 指令/类型覆盖与差分 | `crates/utiny-backend/`、`tests/` | P0.5, P2.1 |
| P2.4 | 12 profile 三方差分矩阵 | `tests/` | P2.2, P2.3 |
| P3.1 | ABI 布局/签名/符号校验器 | 新内部 crate 或 `utiny-driver`，须先定边界 | P0.6, P2.1 |
| P3.2 | 三个混编工程样例与门禁 | `tests/`、`examples/` | P3.1 |
| P4.1 | `utiny-query` crate | 新 workspace 成员 | P0.8 |
| P4.2 | `utiny-frontends/common` | `crates/utiny-frontends/` | P0.8 |
| P5.1 | `check --miri` | `crates/utiny-cli/`、分析 crate | P2.1 |
| P5.2 | `--explore-concurrency` | 分析 crate | P4.1 |
| P5.3 | wasm32 后端路径 | `crates/utiny-backend/` | P2.3 |
| P5.4 | `.o` 输入与过程间分析 | `crates/utiny-driver/`、分析 crate | P0.8 |
| V.1 | 平台矩阵证据 | `docs/acceptance/evidence/` | P2.4 |
| V.2 | 覆盖率与证据日志 | `docs/acceptance/evidence/` | 各阶段 |

## 并行批次

- **批次 A（现在）**：P0.1、P0.2、P0.3、P0.4、P0.5、P0.6、P0.7、P0.8。除 P0.1 外互不写同一文件。
- **批次 B**：P2.1 先行；P2.2 按前端 crate 继续拆分；P2.3 与 P2.1 可并行，但 c11-emit 的改动集中在 `crates/utiny-backend/`。
- **批次 C**：P2.4、P3.1、P3.2。
- **批次 D**：P4.x、P5.x、V.x。

## 验收与证据

每个节点完成时必须留下：

1. 红态证据（若为 TDD 节点）；
2. 绿态证据与门禁命令输出；
3. 真实文件行数 / 测试数 / 覆盖率等可核对数字；
4. 对应任务 ID 的提交或证据段落。

全量门禁仍以 `AGENTS.md` 为准：`cargo build --locked --workspace`、`cargo test --locked --workspace --all-targets`、`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`bash scripts/self-check.sh`。
