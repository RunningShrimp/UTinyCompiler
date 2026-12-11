# T33 证据：二级指针 cell 载荷链式传输（pointee_free_of 重导出）

- 日期：2026-12-11
- 任务：docs/tasks.md T33（三线裁决第③线第 7 增量；前置 T30/T31/T32）
- 分支：refactor/driver-process-launcher；T33 双提交：feat `c364e33` + docs（本文件与 tasks.md 回填随 docs 提交落盘）。
- 用户动作：2026-12-11 T32 闭环后用户裁决「继续」（引用候选「T33 二级指针 cell 载荷传输……立项继续」）。

## 缺口

单跳 cell→origin 传输已存在（p51e）：被调方解引用自身参数并释放 pointee 时，`heap_flow::release_via_last_load` 把参数下标记入 `summary.pointee_free_of`；调用点用 `state.site_content.get(arg)` 解析出调用方 cell 的内容记录并标记释放。链式场景（top 分配 cell C 并存入 X → 中间函数 M 原样转发 C → 叶子 L 解引用释放 pointee）中，M 的调用点 `site_content.get(param_site(k))` 为空 ⇒ 效果在第二跳丢弃 ⇒ `M.pointee_free_of` 为空 ⇒ 顶层解析不到，悬垂解引用静默漏报。

## 机制

调用点摘要效果块从 `trace.rs` 拆出为 `call_transport.rs`（trace.rs 298/300 达 300 行棘轮上限，拆分后 trace.rs 264 / call_transport.rs 74），并在 pointee-free 分支加入重导出：当释放的参数内容记录不可解析且实参为本函数参数时，把该效果写回 `state.pointee_free_of`（definite-only merge 取交集，天然只对每条路径都发生的链式释放生效）——与 T32 的 `returns_freed` 链式语义对称。零新诊断码。

已知边界（留后续候选）：M 若经自身参数存储建立了内容记录（`site_content[param_site(k)]`），沿用现单跳语义释放该记录、不重导出。

## 红态（实现前）

`cargo test --locked --test p51d_ub_lifecycle`：**33 passed / 1 failed**，仅 `t33_pointee_free_rides_through_passthrough_callers` 断言失败（期望 `E-UB-USE-AFTER-FREE`，实得非 UAF = 链式漏报缺口本体）；t34 单跳直传 guard 绿。日志 /tmp/p51d_t33_red_2026-12-11.log。

## 绿态（实现后）

同一命令：**34 passed / 0 failed**（t33 链式转绿、t34 guard 保持、t01–t32 存量无回归）。日志 /tmp/p51d_t33_green_2026-12-11.log。

## 门禁

- `cargo fmt --all -- --check`：绿。
- `cargo clippy --locked -p utiny-ir --all-targets -- -D warnings`：零告警。
- 棘轮：trace.rs **264**（298→264，拆出调用点效果块）/ call_transport.rs **74**（新文件）/ summary.rs 287——均 <300。
- `bash scripts/self-check.sh`：PASS（5 passed）。
- 全仓回归（HEAD=c364e33 上复跑实测，awk 聚合 /tmp/p51d_t33_full_2026-12-11.log）：154 套 **983** passed / 0 failed（T32 基线 981 + t33/t34 两测）。口径留痕：此前快照口述的「172 套」为粗 `grep -c "^test result"` 口径，自本行起统一采用 awk 聚合（suites/passed/failed 三数）。

## fixture 教训

`InstructionV2::LoadPtrAt.ptr_ty` 与 `StorePtrAt.ptr_ty` 均为**基指针自身的类型**（弹出 operand），加载/存储的值类型是其 target——leaf 解引用 cell（Pointer{target:ptr_ty}）须传 `cell_ty`，caller 经 cell 存储 X 须 `StorePtrAt{ptr_ty: cell_ty}`。字段初始化不能用简写（变量名≠字段名），两处 E-IR-TYPE 排错留痕于红态日志。

## 结论

③线「跨函数 UB 家族」新增第 7 增量闭环：pointee-free 效果可经任意层透传调用方 Riding-through，UB 家族现有已知缺口再次清零。
