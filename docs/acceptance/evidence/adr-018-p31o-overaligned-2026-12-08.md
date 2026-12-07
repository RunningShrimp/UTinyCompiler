# ADR-018 P3.1o：over-aligned 按值 ABI 校验（ABI-LAYOUT-05）

日期：2026-12-08
分支：refactor/driver-process-launcher（基线 HEAD 7a71fb9）
规格：SPEC-ABI-001 draft.11 §4 ABI-LAYOUT-05 / §5 ABI-CC-03 / §10（TEST-ABI-LAYOUT-05）
实现提交：989bec5

## 为什么

ABI-LAYOUT-05 的 v1 保守限制一直只有 codegen 兜底：over-aligned（align > 8）聚合按值穿过边界时，native 后端在 \`abi_aggregate::register_aggregate\` 里报 \`E-ABI-CC-UNSUPPORTED\`。这带来三个问题：

1. 发现太晚。\`utiny check\`/模块验证接受该签名，\`utiny abi header\` 与 \`utiny abi dump\` 也可能先把它写进 C ABI 面，直到 native codegen 才失败；错误码还是 \`E-ABI-CC-UNSUPPORTED\`（调用约定形态问题），与规格要求的 \`E-ABI-TYPE-UNSUPPORTED\`（类型不许跨界）不一致。
2. 覆盖不全。header/manifest 的纯元数据路径不经过 codegen，不会触发现有兜底；只有真正发射代码时才拒绝。
3. 规格自己写着“校验器接入为 \`TODO\`”（§4 ABI-LAYOUT-05）。

P3.1j 的证据也明确把 “over-aligned 槽建模/校验” 列为未覆盖项。

## 做了什么

- \`crates/utiny-ir/src/v2/types/layout.rs\`：新增 \`TypeTable::over_aligned_by_value(id) -> Option<(align, size)>\`。先 \`unwrap_named\`，只对 \`Struct\`/\`Union\`/\`Array\` 取 \`align_of\`/\`size_of\`；\`align > 8\` 才返回。指针/标量/句柄的 align 恒 ≤ 8，天然豁免；返回 \`(align, size)\` 让诊断能同时报出实测值。
- \`crates/utiny-ir/src/v2/module/verified_module_ir_v2.rs\`：导出循环里对 \`is_public && !is_hidden\` 的每个 \`ExportFunc\`，逐个检查 \`params\` 与 \`results\`，命中即 \`E-ABI-TYPE-UNSUPPORTED\`，消息含 \`parameter N\`/\`result N\`、\`align A > 8\` 与 \`ABI-LAYOUT-05\`。校验在函数体验证之前，签名不合法的模块不会进入 codegen。
- \`crates/utiny-ir/src/v2/linker/abi_boundary.rs\`：对 \`program.extern_imports\` 的每个参数/结果，在既有的 handle/tagged/slice 分支之后追加 over-aligned 分支，同样报 \`E-ABI-TYPE-UNSUPPORTED\`，anchor 为 \`link:abi:align:<symbol>:pN|rN\`，帮助文本要求改传指针。
- codegen 的 \`register_aggregate\` over-aligned 分支保留为纵深防御：ABI 校验阶段先拒绝，正常流水线不会走到它；它仍能兜住绕过模块验证/链接校验的内部路径。

## 测试

新增 \`tests/abi_layout05_overaligned.rs\`（6 项）：

1. \`test_abi_layout_05_01_rejects_over_aligned_import_param\`：16 字节 \`align(16)\` 结构作为 extern 参数，链接期报 \`E-ABI-TYPE-UNSUPPORTED\`，anchor \`link:abi:align:ext_over:p0\`，消息含 \`align 16 > 8\` 与 \`ABI-LAYOUT-05\`。
2. \`test_abi_layout_05_02_rejects_over_aligned_import_result\`：同一结构作为 extern 返回值，anchor \`...:r0\`，消息含 \`return value 0\`。
3. \`test_abi_layout_05_03_pointer_to_over_aligned_still_links\`：\`ptr\` 指向该结构作为参数，链接成功，import 参数保持指针类型。
4. \`test_abi_layout_05_04_rejects_over_aligned_export_param\`：public export 的按值参数被模块验证拒绝，消息含 \`parameter 0\`。
5. \`test_abi_layout_05_05_rejects_over_aligned_export_result\`：public export 的按值结果被拒绝，消息含 \`result 0\`。
6. \`test_abi_layout_05_06_hidden_and_pointer_exports_stay_accepted\`：\`is_hidden\` 编译器 helper 与指针参数导出均通过——hidden 不在 C ABI 面，指针是不透明地址。

## 红 → 绿

临时在 \`over_aligned_by_value\` 开头加 \`return None;\`（并 \`#[allow(unreachable_code)]\` 保住编译），跑目标测试：2 passed / 4 failed，恰好是四个负例；两个豁免正例照常通过，证明失败不是夹具问题（\`/tmp/utiny-p31o-red.log\`）。删除临时代码后 6 passed / 0 failed（\`/tmp/utiny-p31o-green.log\`），\`grep 'RED-EVIDENCE' crates/utiny-ir/src/v2/types/layout.rs\` 无命中。

## 聚焦与门禁

- 聚焦：\`cargo test --locked -p utiny-compiler --test abi_layout05_overaligned\` 6 passed / 0 failed。
- 邻近 ABI 电池：abi_boundary 10、abi_symbol_names 5、abi_header 10、abi_manifest 4、abi_export_cc05 3、native_p31j_abi_coerce 3、native_p31e_extern_aggregates 3，全部 0 failed（\`/tmp/utiny-p31o-abi-battery.log\`）。
- \`cargo fmt --all -- --check\` exit 0。
- \`cargo clippy --locked --workspace --all-targets -- -D warnings\` exit 0（\`/tmp/utiny-p31o-clippy.log\`）。
- 布局：crate_file_layout 2 passed、frontend_crate_layout 6 passed（\`/tmp/utiny-p31o-layout.log\`；新方法在既有 300 行内文件，测试不在布局规则内）。
- 全量：107 结果块 / 699 passed / 0 failed / 1 ignored，RC=0（`/tmp/utiny-p31o-full.log`）。

## 边界（未覆盖项）

- 只检查 \`Struct\`/\`Union\`/\`Array\` 的已解析 align。\`TaggedEnum\` 已由 ABI-LAYOUT-07 单独拒绝；标量无法在 v2 类型表里表达 align > 8；指针/函数/句柄的 align 恒 8，均不需要新分支。
- header/manifest 仍然只覆盖可表达的边界类型；本轮让 over-aligned by-value 更早被拒，但没有把 codegen 的 \`E-ABI-CC-UNSUPPORTED\` 分支删除——它继续兜住绕过校验的路径。
- 未实现“按 clang 的 over-aligned 槽建模”（align 16 的 aarch64 i128 / x86_64 i64 形态）。规格 v1 明确选择保守拒绝，建模留待 ABI v2 或 DECISION 变更。
- 未处理 by-value over-aligned 经 hidden 导出跨模块链接的布局一致性（hidden 不在 C ABI 面，但仍可跨模块链接）；与 P3.1n 记录的 hidden 导出名问题同属未覆盖项。
- ABI-CC-07 变参、ABI-CC-12 并行属性字节一致、ABI-SYM-06 双 span、BOUND 正负例仍为 \`TODO\`。

## 作废留痕

- SPEC-ABI-001 §4 ABI-LAYOUT-05 旧表述“违反报 \`E-ABI-TYPE-UNSUPPORTED\`（校验器接入为 \`TODO\`）”作废：自 P3.1o 起校验器已接入（模块验证 + 链接期边界检查），\`TODO\` 不再成立。
- 旧口径“over-aligned 按值只在 codegen 报 \`E-ABI-CC-UNSUPPORTED\`”作废：ABI 校验阶段现在先报 \`E-ABI-TYPE-UNSUPPORTED\`，codegen 分支仅作纵深防御。

## DAG 位置

Phase 3 / P3.1o（ADR-018 §Phase 3 的 ABI-LAYOUT-05 校验）。前序 P3.1n（模块对象可见性）；后续待做：ABI-SYM-06 双 span、ABI-CC-07 变参、ABI-CC-12 并行属性字节一致、BOUND 正负例。
