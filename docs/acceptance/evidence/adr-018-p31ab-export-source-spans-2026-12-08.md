# P3.1ab — 编译器生成导出补 source span（ADR-018 Phase 3）

日期：2026-12-08 · 分支：refactor/driver-process-launcher · 基线 HEAD：8cd65fa（SPEC-ABI-001 draft.24）

## 目标

`ExportFunc.source: Option<SourceSpan>`（crates/utiny-ir/src/v2/module/module_format_v1.rs）是链接诊断携带定义侧 related span 的唯一来源：签名不匹配的 "definition exported here"（crates/utiny-ir/src/v2/linker/imports.rs）与 E-ABI-SYMBOL-NOT-EXPORTED 的 "private definition here" 都只在 source=Some 时附加。此前三类编译器生成的导出仍是 `source: None`，针对它们的签名/可见性诊断丢失定义侧定位。本阶段把公开 ABI 面上的生成导出全部补上 span；私有编译器 helper（内部链接，当前无面向用户的 ABI 面）保持 None 并在此留痕。

## 实现

1. crates/utiny-stdlib/src/c11_stdlib/build_libc_builtins_module_fn.rs：`add_fn` 闭包内 `exports.push` 的 `source: None` → `Some(span.clone())`（span 为模块内既有 "libc_builtins.c" 0..1）；同文件第 243 行 `CastAt` 的 `source: span` 改为 `span.clone()`（闭包共享借用 span 期间不得移动，E0505）。
2. crates/utiny-stdlib/src/cpp20_stdlib/build_cpp20_builtins_module_fn/context.rs：`add_fn` 与 `add_blocks` 两处 `exports.push` 的 `source: None` → `Some(ctx.span.clone())`（ctx.span 为 "cpp20_stdlib.cpp"）。
3. crates/utiny-frontend-cpp/src/lower/lowerer.rs `register_functions`：用户函数导出 `source: None` → `Some(utiny_core::diagnostic::SourceSpan { file: self.unit.file.clone(), start: f.span.start, end: f.span.end })`（CheckedFunc.span / CheckedUnit.file，见 crates/utiny-frontend-cpp/src/types/sanitize_mangle_seg_fn.rs）。

保持 None（有意取舍）：7 个 cpp 私有 helper 产出点全部 is_public:false、内部链接（vtable_thunk.rs:54、stl_dtor_thunk.rs:284、gen_copy_fn.rs:138、drop_expr_result.rs:177、lambda_env_ptr_ty.rs:96、map_zip_helper.rs:174、emit_shared_ctrl_load.rs:196），仅 SYM-07 私有导入路径可能引用，当前无面向用户的 ABI 面；留待需要时再补。

注意：补 span 会改变 .utmod/.utlib 序列化字节与相应摘要输入；stdlib 归档在每次编译时重建，无持久化 fixture 受影响（全量门禁验证）。

## 红态（真实红：producer 修复经 git checkout 临时回退后取得，/tmp/utiny-p31ab-red.log）

tests/abi_export_source_spans.rs：1 passed / 2 failed ——
- test_abi_p31ab_01_stdlib_export_signature_reports_definition_span：panic "definition side must carry the libc_builtins.c span: []"
- test_abi_p31ab_03_cpp_export_signature_reports_definition_span：panic "definition side must carry the C++ source span: []"

02 控制组通过。另注：首版 fixture `long malloc(long size);` 未调用 malloc，检查零诊断——C 未引用的 extern 声明不产生导入；fixture 改为实际调用 malloc(4) 后红态成立。

## 绿态与测试

恢复 producer 后同测试全绿（/tmp/utiny-p31ab-green.log）：3 passed / 0 failed。
- 01：c11/0.3 stdlib 工作区，`long malloc(long);` 且 main 调用 malloc(4) → E-LINK-SIGNATURE-MISMATCH，related 含 libc_builtins.c 定义侧 span。
- 02：控制组，`void *malloc(unsigned long size);` + 调用 → check 干净通过（证明 01 的拒绝来自签名差异而非声明本身）。
- 03：c11+cpp20 混编，app.c 以双参签名导入单参 `extern "C" int add2(int)` → E-ABI-SIGNATURE-MISMATCH，related 含 impl.cpp 定义侧 span。

## 门禁

门禁批次（/tmp/utiny-p31ab-gates.log，2026-12-08）：`cargo fmt --all -- --check` OK；`cargo clippy --locked --workspace --all-targets -- -D warnings` OK（零警告）；`cargo test --locked --test crate_file_layout` OK；`cargo test --locked --test frontend_crate_layout` OK（三处 producer 文件 297/266/83 行，均低于 300 且无登记 cap）；`cargo test --locked --test abi_export_source_spans` OK（3 passed）；`cargo test --locked --test abi_cc10_unwind` OK（6 passed）；全量 `cargo test --locked --workspace --all-targets` **125 结果块 / 795 passed / 0 failed / 1 ignored**；`bash scripts/self-check.sh` PASS。批次脚本含每步 OK/FAIL 标记与末行 ALLDONE。首次批次失败于 fmt（tests/abi_export_source_spans.rs:136 长 assert 折行），`cargo fmt --all` 后重跑全绿。

## 提交

feat：`51d11ce`（4 文件，164 insertions / 5 deletions：3 处 producer + tests/abi_export_source_spans.rs）。docs：SPEC-ABI-001 升 draft.25（状态行、§6.4 P3.1s 口径作废留痕、changelog）、README 索引行、本证据文档。
