# T34 · c11-emit `#line` 映射证据（2026-12-11，裁决第 ② 项）

## 交付
- `LirBlock.source: Option<SourceSpan>`（serde skip None，None 不序列化保工件字节稳定）；lowerer program.rs 块循环以 `instruction_span` 取首条带 span 指令填块锚，passes/trap_block 填 None。
- `instruction_span` 访问器独立为 `crates/utiny-ir/src/v2/inst_span.rs`（inst.rs 744 行超 TEST-LAYOUT-07 登记 710，拆出后 712 行回归预算内）。
- `c11-emit`：`emit_lir_module_to_c11` 由 `opts.sources` 建 `LineIndex` 表；块循环经 `emit_line_anchor`（funcgen.rs）在块标签前发射 `#line N "file"`；锚点跨函数连续，解析失败（未知文件/越界 offset）静默跳过——错锚比无锚更糟。
- 已知边界（作废留痕见正文）：本次只接入 **c11-emit** 发射面；llvm-ir 后端与 VM 不消费 `#line`（不在本项范围）。

## 测试（tests/backend_c11_line_map.rs，红→绿）
- t01 spanned 块发 `#line 3 "src/main.c"`（fixture 三行源，offset 30 落行 3；第一版 offset 21 落行 1 的教训：行号由 LineIndex.location 实算，不数注释行）。
- t02 无 span 块（模拟优化器重建）保持干净、无 `#line`。
- t03 同一模块两次发射字节相同（确定性不被锚点状态破坏）。

## 门禁（实测）
- fmt OK；clippy -D warnings OK（emit_function_body 10 参数加 `#[allow(clippy::too_many_arguments)]`——发射器签名整体注入，不改统一管线）。
- 全仓 `cargo test --locked --workspace --all-targets`：**962 passed / 0 failed**（959 基线 + T34 三测；14 处手写 `LirBlock` 字面量补 `source: None`）。
- 棘轮：crate_file_layout 6 passed（inst_span.rs 拆分后无新登记）。
