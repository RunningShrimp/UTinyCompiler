# 证据 · 跨函数参数越界（param_reach）· 2026-12-11

- 提交：`fc0b8a3` feat(verify): reject interprocedural out-of-bounds parameter reach（前序 `c6a67c8` 单函数内 OOB）。
- 机制：`FuncSummary.param_reach` 记录每参数在全部可达 Return 路径上的确定最小算术 byte reach（per-path map 按 key 取 min 交集）；调用点比对——实参 origin 的 `alloc_len` < callee `param_reach[k]` 即在调用点报 `E-UB-PTR-OUT-OF-BOUNDS`。
- C 语义边界：`p + len` 一过尾位置的形成不报警，仅解引用 UB（t10 存量守卫）。
- 测试（tests/p51d_ub_lifecycle.rs，24 测全绿）：
  - t22 `const_offset_past_alloc_len_is_rejected`：单函数内 ConstInt(16) 偏移入 8 字节分配 → 报警。
  - t24 `offset_at_zero_with_explicit_free_is_clean`：offset 0 + 显式 free → 清洁。
  - t23 `callee_reach_exceeds_caller_alloc_len_is_rejected`：callee 在 +16 解引用参数，caller 分配 8 字节 → 调用点报警（新增）。
- 门禁：宿主全仓 **952 passed / 0 failed**；容器 aarch64 podman **GATE55 952 passed / 0 failed**；fmt / clippy -D warnings / `bash scripts/self-check.sh` PASS / m3_feedback_quality_audit 4 passed。
- 棘轮：summary.rs 322→297 行（doc 合并、candidates 声明重构、Return 重放循环折行），守 TEST-LAYOUT-07 300 行上限。
- 教训留痕：t23 fixture 三坑（HeapAllocAt 返回值须经 StoreLocal 落槽；诊断必须走 verified() 真实路径，绕过 register_minilang 会假报 E-MOD-FORMAT；调试 helper 与真实路径结论不可混用）。
- 范围：跨函数四类 UB 检测（空指针/free/别名/越界）全部闭环；CFG/尺寸流/指向图摘要属需裁决规模大项，未动。
