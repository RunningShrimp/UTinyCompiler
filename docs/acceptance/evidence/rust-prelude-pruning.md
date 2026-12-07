# P2.2a · Rust prelude 可达性证据

- 任务：task-9（ADR-018 P2.2a）。
- 基线：5a2466f（分支 refactor/driver-process-launcher）。实现提交 739a7e8。
- 日期：2026-12-07（Asia/Shanghai）。
- 写入范围：本文件；源码只改 crates/utiny-frontend-rust/src/lower/lower_program_fn.rs 与 tests/rust2024_frontend.rs。

## 前态

P0.3 lowering 矩阵（docs/acceptance/evidence/phase2-lowering-matrix.md）实测：最小 Rust 程序

```rust
fn main() { let a = 1; let b = 2; let c = a + b; }
```

产出的 IR 有 10 个函数、38 个类型，其中 9 个是 `__rust_prelude__::` helper。用户 main 只含标量指令，但 lowering 在参数类型映射阶段先遇到 prelude 函数的 String 参数，报：

```
E-LIR-UNSUPPORTED-TYPE: type String
```

phase2_exit_matrix 的 exit_rust2024 因此带 `#[ignore]`。

## 修复

`crates/utiny-frontend-rust/src/lower/lower_program_fn.rs` 的 `plan_instantiations` 原来把所有有 body 的函数都排入急切实例化队列。现在只急切排队：

- `main`；
- 非 `__rust_prelude__::` 前缀；
- `body.is_some()`；
- 无类型参数（`type_params.is_empty()`）的用户函数。

prelude 函数仍保留在 sema 中供方法解析；当 lowering 后的调用真正引用某 helper 时，按需排入实例化队列。

## 后态与验证

新增回归测试 tests/rust2024_frontend.rs 的 `TEST-RUST-PRELUDE-REACH-01`（约 1730-1775 行）：

1. 对最小标量程序 build，断言 IR 中不存在 `__rust_prelude__::` 函数；
2. 对发射出的每个函数调用 utiny_driver::lower_to_lir，断言全部通过 verify_lir_ssa。

实跑结果：

```text
cargo test --locked --test rust2024_frontend
running 16 tests
test result: ok. 16 passed; 0 failed; 0 ignored
```

`exit_rust2024` 已从 `#[ignore]` 改为默认执行；phase2_exit_matrix 默认 13 tests / 10 passed / 3 ignored（余下 c0、go0、py3）。

## 边界

- 该测试证明“未使用的 prelude 不进入 IR”，不证明所有 prelude 调用都能 lowering；被调用 helper 仍按其实际类型走现有 lowering 能力。
- 没有改 Cargo.toml/Cargo.lock，没有新增依赖。
- 更完整的本批记录（P2.1a/P2.2b/门禁）见 docs/acceptance/evidence/adr-018-p2.1a-p2.2-2026-12-07.md。
