# P51 跨函数 free 链多跳传播 · T32 验证证据（2026-12-11）

## 任务与裁决

- T32（T30 哨兵链深化）：`FREED_RETURN_ORIGIN` 哨兵经中间调用方摘要续传——被调方释放参数并返回 → 中间函数原样转发并返回该结果 → 顶层调用方解引用报既有 `E-UB-USE-AFTER-FREE`。三线裁决第③线第 6 增量，承接 T31（`docs/acceptance/evidence/p51-param-double-free-2026-12-11.md`）。
- 用户动作：2026-12-11 T31 闭环后用户裁决「继续」（引用候选「跨函数 free 链多跳传播（被调方把 free 效果经返回值/二级指针再传播）」）。
- 范围裁决：二级指针（cell 载荷跨函数释放传输）机制面更重（需新摘要字段 + 跨函数 cell→origin 传输），留作 T33 候选，本任务只闭返回值链。

## 契约（docs/tasks.md T32）

1. 三跳链顶层解引用报 `E-UB-USE-AFTER-FREE`，零新码（缺口本体：现状 `returns_freed(中间函数)=false`——哨兵 ∉ 中间函数自身 freed 集，链在第二跳断）。
2. 部分路径链（中间函数一路返回哨兵、另一路返回新堆点）definite-only 不报。
3. t27/t29/t30 哨兵互不回退。
4. 存量 t01–t30 保持绿，300 行棘轮绿（summary.rs 279 起步）。
5. fmt/clippy/self-check 绿。

## 红态（缺口本体）

- 命令：`cargo test --locked --workspace --test p51d_ub_lifecycle`（日志 `/tmp/p51d_t32_red_2026-12-11.log`）。
- 结果：**31 passed / 1 failed**——`t31_freed_return_sentinel_propagates_through_chained_callers` 在 `check_module_undefined_behavior` 处 `expected a definite UB finding`（顶层解引用无报告，链断第二跳），t32 guard 与 t01–t30 全绿。
- fixture 排错留痕（与缺口无关）：初稿 caller `results: vec![]` + `Return{count:1}` 触发 `E-IR-SHAPE return value count does not match function signature`；改 `results: vec![ptr_ty]` 又触发 `E-IR-TYPE operand has the wrong type`（`LoadPtrAt` 从 `Pointer{target: i64}` 载荷弹出 i64）——终态 `results: vec![i64_ty]`。教训：`pointer_ty()` helper 是 `Pointer{target: i64_id()}`，解引用结果类型是 i64 不是指针。

## 实现

- `crates/utiny-ir/src/v2/verify/ub_lifetime/summary.rs`：`returns_freed` 判定的 `all` 谓词从 `freed.contains(origin)` 扩为 `freed.contains(origin) || *origin == FREED_RETURN_ORIGIN`（import 同步加 `FREED_RETURN_ORIGIN`），doc 注释补 T32 链语义。零状态污染：不触碰 replay/freed 集与调用点推送逻辑，仅在摘要计算处把「已带着哨兵的手」认定为悬垂。
- 行数棘轮：summary.rs **287**（< 300，未拆分）；trace.rs 298 / origins.rs 37 / mod.rs 76 / sites.rs 49 不变。
- 测试：`tests/p51d_ub_lifecycle.rs` 追加 t31（三跳链 C alloc→A 转发参数并原样返回 B 结果→B 释放参数并返回；C 解引用断言 `E-UB-USE-AFTER-FREE`）与 t32 guard（A 一路返回哨兵、一路返回新堆点，`check` 必须无 finding）。

## 绿态

- 命令：同上（日志 `/tmp/p51d_t32_green_2026-12-11.log`）。
- 结果：**32 passed / 0 failed**（t31 转绿，t32 guard 保持绿，t01–t30 无回归）。

## 门禁

- `cargo fmt --all -- --check`：绿。
- `cargo clippy --locked -p utiny-ir --all-targets -- -D warnings`：绿。
- `bash scripts/self-check.sh`：PASS（5 passed）。
- 300 行棘轮：summary.rs 287 / trace.rs 298，均 < 300。

## 全仓回归与归属

- 终版快照 16:10 实测（日志 `/tmp/p51d_t32_full_2026-12-11.log`）：**172 套 981 passed / 0 failed**（T31 基线 979 + t31/t32 两测），零失败无需定责；对比 T31 收尾时 15:44 并发红点事件（`p51-param-double-free-2026-12-11.md`），本次快照一次通过。
- git status 归属：本任务改动仅 summary.rs、tests/p51d_ub_lifecycle.rs、docs/tasks.md（T32 契约块）；`.gitignore`、`driver/compile.rs`、`platform_cross_matrix.rs`、`acceptance/`、`enterprise-acceptance-plan`、`roadmap`、`.deja/`、`.workbuddy/` 归属并行会话（HEAD 63ae2bb 平台线），不 stage。

## 结论

T32 契约五项验收全部满足；红→绿证据链完整，门禁全绿，全仓无 T32 归属回归。UB 家族返回值链多跳缺口闭合；下一候选 = T33 二级指针 cell 载荷跨函数释放传输。
