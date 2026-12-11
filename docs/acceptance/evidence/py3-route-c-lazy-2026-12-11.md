# Route C（py3 惰性物化）实施证据 · 2026-12-11

设计稿：`docs/design/py3-route-c-lazy-materialization-design-2026-12-11.md`（§4 验收线已作废修订，见该文件）。授权：用户 2026-12-11 对话框三线裁决之第一线「开始实施」。

## 落地机制

- **分区**：`crates/utiny-frontend-python/src/lower/lazy_partition_fn.rs` — 不动点迭代：每轮只统计**驻留函数**的 CallDirect/MakeClosure/ConstFunc 边，仅被 ConstFunc 引用且非 main 的函数进 side table（`ProgramIrV2.lazy_functions`），原槽位留 `__lazy:<name>` 空壳 stub（签名保留、单空块 Return{0}）。MakeClosure 目标强制驻留（R-1 闭包活性）。`PY3_NO_LAZY=1` 整体旁路（与 route C 前逐字节一致）。
- **side table 持久化**：`crates/utiny-ir/src/v2/mod.rs` — artifact JSON 携带 `lazy_functions`，无 stub 时字段省略（向后兼容旧 artifact）。
- **级联物化**：`crates/utiny-ir/src/v2/materialize` — 一次调用全量物化 + 校验（stub 键必须在 side table、stub 形态必须合法）；VM stub 命中自动换入真体并级联物化后续 stub（`crates/utiny-ir/src/v2/vm/entry.rs`）。
- **消费点接线（7 处）**：driver execute/publish_build/miri_run/outcomes/lower_to_lir、lir lower_program_to_lir、native build（`temp_sequence.rs`）。低层 API 直调方须自行物化（tests/native_m3d2 两处已按此适配）。
- **诊断**：`E-VM-LAZY-UNMATERIALIZED`（未物化即执行）+ `E-IR-LAZY-STUB`（stub 形态非法），均入 explain 表（`ir_primitives.rs`），m3_feedback_quality_audit 4/4 绿。

## 实测结论（minimal py3：dict 常量 + sum + print）

| 指标 | route C 前 | route C 后 |
|---|---|---|
| artifact 字节 | 14,776,003 | 14,773,907（−2.1KB） |
| 主表函数 | 391 | 390（340 驻留 + 50 stub） |
| side table | — | 50 函数，17.7KB |

**收益≈0，§3.4「14.8MB → 1–3MB」估算作废**：体积主体是 340 个驻留函数（约 43KB/个），其驻留根因是 `__py_mod_builtins`（模块 init）以 **217 条 CallDirect** 执行性调用 prelude 函数——init 执行链是保守正确的驻留理由，与 P55 route A 实测的「类构造器织网」同根。级联不动点已正确实现，但受 init 执行链限制，与单遍判定结果相同（50）。体积收益重启条件：module init 执行性调用语义收窄（route A 领地，需用户新裁决）。

## 语义无损验证

- 双跑对拍：`PY3_NO_LAZY=1`（eager）与默认（lazy）`utiny run` stdout 逐字节一致（py3_frontend 套件）。
- VM 语义：native_m3d2_dynvalue_object_model 8/8（lazy 物化后与 eager 基线一致）；lir_p2_1k_exception 2/2；p53_py3_dce 3/3；p55_py3_semantic_narrow 10/10。

## 门禁

- 全仓：`cargo test --locked --workspace --all-targets` — **153 块 test result: ok / 0 FAILED**（日志 /tmp/rc_full.log）。
- fmt `--check` OK；clippy `-D warnings` OK（workspace + 定向复验）。

## 边界说明

- 本任务边界含 tests/native_m3d2_dynvalue_object_model.rs 与 crates/utiny-ir/tests/artifact_lazy_side_table.rs（新文件）：后者为 side table 序列化往返 + 无 stub 时字段省略的兼容断言。
- 未新增第三方依赖（Cargo.toml/lock 零变化）。
