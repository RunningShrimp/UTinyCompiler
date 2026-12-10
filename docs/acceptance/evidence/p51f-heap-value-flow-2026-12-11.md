# P5.1f 证据 · 堆别名值流（悬垂栈溯源深化）

- 日期：2026-12-11 · 分支 refactor/driver-process-launcher · 基线 HEAD 1fe1826
- 契约：用户裁决方向「堆别名值流」——callee 经自有堆 cell 中转存储/释放参数指针时，释放效应仍须回流到 caller 侧对象。

## 检测语义（definite-only）
- `*cell = <param>`：BlockState.heap_param_cells 记录 (cell site → param 位)——同 site 多路径存不同 param 值即清除（definite-only 交集，与 site_content 同纪律）。
- `*cell` 读取回读：site_content miss 时查 heap_param_cells，产物恢复 param origin（param_site(k)），后续 free/load 链自然按 param 语义归因。
- `free(*cell)`：操作数为 param origin ⇒ FuncSummary.freed 收集该参数位——调用点按既有 freed 摘要路径把 caller 侧实参对象标释放（复用 E-UB-USE-AFTER-FREE，零新码）。
- 语义裁决留痕：stash 释放与直接 free(param) 等价（都释放参数指向的对象），统一走 freed 摘要；不引入第三类摘要（首版 stash_release→pointee_free_of 方案被自家测试推翻——t08/t09 回归暴露语义混叠，见失败链）。

## 实现
- crates/utiny-ir/src/v2/verify/ub_lifetime/heap_flow.rs（新，58 行）：record_store / read_through / release_via_last_load。
- state.rs：heap_param_cells 字段 + definite-only merge 交集。
- trace.rs：LoadPtrAt 回读、StorePtrAt 记账委托 heap_flow::record_store、HeapFreeAt param 操作数进 freed（292 行守 300 棘轮）。

## TDD
- 红态：t26_callee_freeing_via_a_heap_stash_still_invalidates_the_callers_object FAILED（漏报 E-UB-USE-AFTER-FREE）。
- 失败链留痕：①首版 stash_release→pointee_free_of 拖红 t08/t09（free 自身参数被误归 pointee 释放，调用点释放对象错位报 UNINITIALIZED-READ）——推翻：stash 与 direct free 同归 freed 摘要 ②fixture 三修：cell 需 Pointer<Pointer<i64>> 类型（E-IR-TYPE）、callee 须释放 stash cell 本身（E-UB-LEAK 先行）、caller 需先写内容否则报 UNINITIALIZED-READ（caller 自身未初始化）。
- 绿态：26 passed / 0 failed（基线 25 + t26）。

## 门禁
- fmt OK；clippy -D warnings OK；300 行棘轮 trace.rs 292 / heap_flow.rs 58。
- 全仓回归：见提交时数字（后台 job 收集）。

## 门禁实测（2026-12-11 收口）
- `cargo fmt --all -- --check` OK；`cargo clippy --locked --workspace --all-targets -- -D warnings` OK。
- TEST-LAYOUT-07：heap_flow.rs 145 行、summary.rs 300 行压线（calloc 链单行化 + doc 头合并），3 passed。
- `cargo test --locked --workspace --all-targets`：**954 passed / 0 failed**（基线 953 + heap stash 哨兵 t26）。
