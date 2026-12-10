# P5.1e 证据 · 跨函数别名释放（frees_pointee_of）

- 日期：2026-12-11 · 分支 refactor/driver-process-launcher · 基线 HEAD 861e45a
- 契约：白板「过程间静态分析深化」第五类——别名经由 callee 间接释放。设计定稿见交接账本 handoff-20261211-003523.md（definite-only 最小切口；may-points-to 全图因与 definite 报警面冲突被排除，留痕）。

## 检测语义
- callee 内 `LoadLocal(k)→LoadPtrAt→HeapFreeAt` 全链出现 ⇒ `FuncSummary.pointee_free_of` 含 k（所有 Return 路径交集，同 freed/deref 语义）。
- 调用点：实参 origin 已知且命中 pointee_free_of ⇒ 释放对象从「实参本身」改为「caller site_content 实参项指向的堆 site」（definite-only）；该 site 已 freed 即报 E-UB-USE-AFTER-FREE（复用既有码，零新码）。

## 实现
- crates/utiny-ir/src/v2/verify/ub_lifetime/{state.rs,summary.rs,trace.rs}：BlockState +pointee_free_of/+last_loaded_from；FuncSummary +pointee_free_of；LoadPtrAt 记录来源、HeapFreeAt 收集参数位、CallDirect 二态释放回写。

## TDD
- 红态：t25_callee_freeing_the_pointee_of_a_param_invalidates_the_callers_object FAILED（1 failed，红态输出随 cargo test 首跑留痕）；绿态 25 passed / 0 failed。
- fixture 关键形态：StorePtrAt 栈序 base 先推 value 后推；caller results=vec![i64_ty] + Return{count:1} 保栈平衡（E-IR-TYPE/E-IR-SHAPE 二分定位）。

## 门禁
- p51d_ub_lifecycle 25 passed；全仓 `cargo test --locked --workspace --all-targets` **953 passed / 0 failed**（基线 952 + t25）。
- `cargo fmt --all -- --check` OK；`cargo clippy --locked -p utiny-ir --all-targets -- -D warnings` OK（for_kv_map 顺手修复）。
- 300 行棘轮：trace.rs 296 / summary.rs 300（fmt 后实测）。
