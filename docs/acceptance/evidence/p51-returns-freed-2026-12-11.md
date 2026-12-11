# P5.1 过程间深化 · T30 跨函数 freed 返回值传播（2026-12-11）

- 用户动作：2026-12-11 三线裁决第③线「过程间分析深化」经「继续」启动（m00106）；G5.5 已确认（docs/INSTANCE.md:37，2026-12-01）。
- 契约：docs/tasks.md T30 —— returns_freed 摘要 + `FREED_RETURN_ORIGIN` 哨兵回填 + 三处 Miri 语义检查，复用既有 `E-UB-USE-AFTER-FREE`，零新诊断码。

## 缺口定位

- T28 的 `returns_null` 有对称位而 **freed 返回值没有**：被调方在所有 Return 路径返回已被自己释放的 origin（参数或自分配堆 site）时，调用点结果槽推 `None`，溯源丢失，调用方解引用漏报。
- 同轮记录的相邻缺口（未立项，留作后续）：`trace.rs:75-78` 对 param origin 的 `HeapFreeAt` 无 double-free 检查（被调方内参数双释放漏报）。

## 实现（crates/utiny-ir/src/v2/verify/ub_lifetime/）

- `origins.rs`：新增 `FREED_RETURN_ORIGIN = PARAM_SITE_BASE - 2`（0x3FFFFFFE）——不与 `NULL_ORIGIN`（BASE-1）与参数带（≥BASE）碰撞，`is_param_origin` 不误判。
- `summary.rs`：`FuncSummary.returns_freed` —— 单结果函数每条可达 Return 的栈顶 origin 属于**该路径自身**的 freed 集（`return_tops.zip(freed_candidates)`，definite-only，跨路径合并自然收窄）；`allocation_sites` 拆出 `sites.rs` 保 300 行棘轮。
- `trace.rs`：调用点结果回填 `produced`（returns_null → `NULL_ORIGIN`；returns_freed → `FREED_RETURN_ORIGIN`，互斥序）；`LoadPtrAt`/`StorePtrAt` 基址条件并置 `freed.contains || == 哨兵` 报既有码；`FieldPtr` 基址新增哨兵级检查（freed 基址的 FieldPtr 不扩契约）。
- `HeapFreeAt` 对哨兵不扩契约：落入一般臂仅入 freed 集，无假阳性面。

## 红态（tests/p51d_ub_lifecycle.rs，日志 /tmp/p51d_red_2026-12-11.log）

- `t27_callee_returning_freed_param_poisons_caller_deref` → FAILED「expected a definite UB finding」（模块验证通过、无发现——缺口本体，非 fixture 形状被拒）
- `t29_callee_returning_self_freed_heap_site_poisons_caller_deref` → FAILED（同上）
- `t28_partially_freed_return_stays_clean` → ok（definite-only guard，红绿皆绿）
- 合计 **27 passed / 2 failed**

## 绿态门禁

- `cargo test --locked --workspace --test p51d_ub_lifecycle`：**29 passed / 0 failed**（t27/t29 由红转绿，t01–t26 无回归；日志 /tmp/p51d_green_2026-12-11.log）
- `cargo fmt --all` 绿。
- `cargo clippy --locked --workspace --all-targets -- -D warnings` 绿（18.93s Finished，无警告）。
- 300 行棘轮：summary.rs **279** / trace.rs **296** / origins.rs 37 / mod.rs 76 / sites.rs 49（新建）。
- 全仓回归（15:22 实测，/tmp/p51d_full_regression_2026-12-11.log）：107 套 734 passed / 0 failed 覆盖我会话全部范围；套件级红点（platform_cross_matrix 4 个 wasm32 rt C 编译失败）与 4 个编译中止经 git status 归属核对**全部来自另一会话在途改动**（`M crates/utiny-backend/resources/rt_core.c`、`?? tests/platform_cross_matrix.rs`），与本任务无交集。
- 15:11 全仓 clippy 曾全绿（18.93s Finished 无警告）；15:25 起红点仅在其后对方新落编辑的 `platform_cross_matrix` 目标（transient WIP）。
- crate 级门禁（本任务范围）：`cargo clippy --locked -p utiny-ir --all-targets -- -D warnings` 绿；`p51d_ub_lifecycle` 29 passed / 0 failed 复跑绿（15:26）。
- `bash scripts/self-check.sh`：PASS（llms 门 5 测绿）。

## Git 检查点

- `feat(miri): propagate definitely-freed returns to callers via freed summaries`（实现+测试）
- `docs(tasks): T30 契约与验证证据（returns_freed 跨函数悬垂返回）`（契约+证据）
