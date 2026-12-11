# P5.1d UB Lifecycle · T34 被调方 cell 写穿失效摘要（p51e 语义精确化）

- 日期：2026-12-11
- 任务：T34（`docs/tasks.md`，三线裁决第③线第 8 增量；goal-0b94bcbd「继续直到没有任何候选」授权连续推进）
- 状态：✅ 已闭环

## 契约

- **机制**：`record_store`（`crates/utiny-ir/src/v2/verify/ub_lifetime/heap_flow.rs`）对被调方自身 cell 参数（`is_param_origin(base)`）的任意写穿记入 `state.cell_writes`（union 语义，区别于 definite 事实的交集合并）；`FuncSummary.cell_writes` = 各 Return 块 replay 的并集；调用点（`call_transport.rs`）对 cell_writes 实参清除 caller 侧 `site_content`/`heap_param_cells` 记录——被调方已覆写 cell 内容，旧 origin 无法再解析，后续经该 cell 的释放保持干净。
- **语义修正留痕**：T33 证据文档的「已知边界：M 经自身参数存储建的 site_content 记录沿用现单跳语义不重导出」实为**正确行为**（重导出会令 caller 误标其原始内容已释放）——本任务将该表述作废；写回精确内容需跨函数分配身份（site origin 跨函数不可翻译），明确不做。

## 红态（TDD 先红）

- 测试 `t35_callee_cell_overwrite_must_not_resurrect_stale_record`（`tests/p51d_ub_lifecycle.rs`）：M（overwrite_cell）写穿自身 cell 参数存入自分配 C_m 并释放之 → caller 分配 X、经 cell C 存 X、释放 X → 调用 M → 经 cell C 再次 `HeapFreeAt`。TDD 修复前该路径解析出过期 X 记录 → 假阳 `E-UB-DOUBLE-FREE`（span(77,84)，allocation site 0）。
- 红态：`34 passed / 1 failed`（仅 t35 缺口本体；t33/t34 守卫绿）——`/tmp/p51d_t34_red2_2026-12-11.log`。

## 实现（4 文件）

| 文件 | 变更 |
| --- | --- |
| `state.rs`（140→151） | `BlockState.cell_writes: BTreeSet<usize>` 字段 + merge union 子句 |
| `heap_flow.rs`（50→57） | `record_store` 头部：`is_param_origin(base)` → `cell_writes.insert(param_index(base))` |
| `summary.rs`（287→299） | `FuncSummary.cell_writes` 字段 + `cell_write_candidates` 并集聚合 + entry/Ok 字面量 |
| `call_transport.rs`（74→86） | 调用点失效循环：对 cell_writes 实参 `site_content.remove` + `heap_param_cells.remove` |

## 绿态

- `t35` 净（caller 经 cell 的第二次释放解析不到旧记录，无发现）→ `35 passed / 0 failed`（t01–t34 无回归）——`/tmp/p51d_t34_green_2026-12-11.log`。

## 门禁

- `cargo fmt --all -- --check` 绿；`cargo clippy --locked -p utiny-ir --all-targets -- -D warnings` 零告警；`bash scripts/self-check.sh` PASS（5/5）。
- 300 行棘轮：summary.rs **299**（贴上限，后续增量动它前先拆）/ state.rs 151 / heap_flow.rs 57 / call_transport.rs 86 / trace.rs 264。

## 全仓回归

- （终版数据见文末「终版回归」节）

## fixture 教训（沉淀）

- `StorePtrAt` 弹栈顺序先 VALUE 后 BASE（堆栈先推 base 再推 value）；`CallDirect` 从栈弹 callee 参数（调用前必须推实参）。
- fixture 二分定位：备份测试文件到 `/tmp` 后逐段剥离、按 panic 的函数名 note 定位；`E-IR-TYPE "operand has the wrong type"` 唯一来源 `helpers.rs:156 pop_expect`，abi 层只弹 origin（类型无关）。

## 终版回归

- HEAD dfa73bb（T34 feat 提交前基线）：全仓 `cargo test --locked --workspace --all-targets` **154 套 984 passed / 0 failed**（/tmp/p51d_t34_full_2026-12-11.log，awk 聚合口径）。
