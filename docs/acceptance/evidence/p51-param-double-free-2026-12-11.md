# P51 参数直释放的二次 free 检查 · T31 验证证据（2026-12-11）

## 任务与裁决

- T31（T30 相邻缺口 B）：被调方对同一参数直接 `HeapFreeAt` 两次，静态验证报既有 `E-UB-DOUBLE-FREE`（零新诊断码）。三线裁决第③线「过程间分析深化」第 5 个增量，承接 T30（`docs/acceptance/evidence/p51-returns-freed-2026-12-11.md`）。
- 用户动作：2026-12-11 T30 闭环后对话框裁决「缺口 B 立项 T31 立即做，继续深化③线」。
- 对应规格：roadmap 维度 2「战略前移行为门禁」（Miri 级语义对齐）。

## 契约（docs/tasks.md T31）

1. 被调方对同一参数直接 `HeapFreeAt` 两次报既有 `E-UB-DOUBLE-FREE`（definite-only：仅单路径释放经合并不报）。
2. 单次释放不报（t01/t14 回归哨兵）。
3. `FREED_RETURN_ORIGIN` 哨兵（`PARAM_SITE_BASE - 2`，< `PARAM_SITE_BASE`）不进 param 臂，t27/t29 不回退。
4. 存量 t01–t29 保持绿，300 行棘轮绿。
5. fmt/clippy/self-check 绿。

## 红态（缺口本体）

- 命令：`cargo test --locked --workspace --test p51d_ub_lifecycle`（日志 `/tmp/p51d_t31_red_2026-12-11.log`）。
- 结果：**29 passed / 1 failed**——新增 `t30_callee_double_freeing_its_param_directly_is_rejected` 断言 `E-UB-DOUBLE-FREE` 得 `()`（无 finding），t01–t29 全绿。

## 实现

- `crates/utiny-ir/src/v2/verify/ub_lifetime/trace.rs` param 臂（`is_param_origin` 分支）插入 report 态检查：`if state.freed.contains(&known) && report { return Err(double_free(func, known, Some(source))); }`，随后照旧 `state.freed.insert(known); state.last_loaded_from = None;`。非 report 态（收敛迭代）零行为变化；哨兵 origin（`FREED_RETURN_ORIGIN < PARAM_SITE_BASE`）不满足 `is_param_origin`，不进本臂。
- 行数棘轮：trace.rs **298**（< 300，未拆分）；summary.rs 279 / origins.rs 37 / mod.rs 76 / sites.rs 49 不变。
- 测试：`tests/p51d_ub_lifecycle.rs` 追加 t30（callee `free_param_twice` 单块两次 `LoadLocal(0)`→`HeapFreeAt`；caller alloc→`CallDirect`→void 返回；断言 `first_finding_code == "E-UB-DOUBLE-FREE"`）。

## 绿态

- 命令：同上（日志 `/tmp/p51d_t31_green_2026-12-11.log`）。
- 结果：**30 passed / 0 failed**（t30 转绿，t01–t29 无回归，t27/t28/t29 哨兵绿）。
- fixture 排错留痕（与缺口无关）：t30 初稿 caller 返回数/栈形与签名不符两轮 `E-IR-SHAPE`（`return value count does not match function signature` → `operand stack does not match the instructions or terminator`），终态 caller = `results: vec![]` + `Return { count: 0 }`；教训：`first_finding_code` 在 `verified()` 阶段即 panic，fixture 形状错会先于断言失败。

## 门禁

- `cargo fmt --all -- --check`：绿。
- `cargo clippy --locked -p utiny-ir --all-targets -- -D warnings`：绿。
- `bash scripts/self-check.sh`：PASS（5 passed）。
- 300 行棘轮：trace.rs 298 / summary.rs 279，均 < 300。

## 全仓回归与归属

- 15:44 全仓 `--all-targets` 实测：81 套 520 passed / 1 failed，唯一红点 `m3_memory_pointers::test_m3_c11_union_byte_view_provenance_and_vla`（`vla_dangle` 期望 `E-VM-DANGLING-PTR` 得 ok [77]）。
- 归属实验：暂存本会话两文件（trace.rs + p51d 测试）后该套件 11 passed 全绿；恢复后复跑再次 11 passed 全绿。两轮复跑均绿 ⇒ 该红点为并发会话在途编辑（runtime.rs / parse_block.rs / loops.rs 等 15:44–15:47 间变动）造成的瞬时干扰，非 T31 回归。`vla_dangling_trap` 无任何堆释放，机制上与 `verify/ub_lifetime` 无交集。
- git status 归属：本任务改动仅 trace.rs、tests/p51d_ub_lifecycle.rs、docs/tasks.md（T31 块 9 行新增，diff 全归属本会话）；其余脏文件（.gitignore、process.rs、runtime.rs、c11 前端、platform_cross_matrix.rs、acceptance/ 等）归属并行会话平台线（HEAD 8ff84c9），不 stage。

## 结论

T31 契约五项验收全部满足；红→绿证据链完整，门禁全绿，全仓无 T31 归属回归。
