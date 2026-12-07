# ADR-018 P3.1n：模块对象符号可见性（ABI-SYM-04）

日期：2026-12-08
分支：refactor/driver-process-launcher（基线 HEAD 95728c9）
规格：SPEC-ABI-001 draft.10 §6.4 / §10（TEST-ABI-SYM-04）
实现提交：caf99e6（feat(abi): hide non-exported module definitions behind C ABI symbols）

## 为什么

P3.1l/P3.1m 之后，导出符号已经会发 C ABI wrapper，符号名也在模块验证层被约束，但**除导出外的所有定义仍是 LLVM default external**：模块对象链接成 `.dylib`/`.so` 后，`nm -gU` 能把 `__imthunk_*`、闭包 impl、`utiny_dyn_call_dispatch`、`__eq_N`、spawn stub 以及 `__itab_*` 全部列出来，动态导出集合远大于 `utiny abi dump` 的 `symbols`。ABI-SYM-04 要求导出集合与 manifest 完全一致，因此需要给非导出定义加限制。

直接用 `internal`/`private` linkage 会切断 hidden 编译器 helper 的跨模块静态链接（stdlib helper 在另一个对象里定义、由本模块调用）。采用 LLVM `hidden`：保留 external linkage 供静态链接解析，但在 Mach-O 上是 private external、在 ELF 上带 `STV_HIDDEN`，链接后的动态符号表不再包含它。模块级常量（itable/idesc/registry）不需要跨模块链接，改用 `private`。

范围限定在独立模块对象（`emit_module`）。整程序 `emit_program` 的输出被大量 native oracle 与既存 IR 夹具逐字节比较，本轮不改其可见性。

## 做了什么

- `crates/utiny-backend/src/codegen/emitter.rs`：`Emitter` 新增 `abi_module: bool` 与 `visible_export_symbols: BTreeSet<String>`；新增 `fn_visibility(name)`（`abi_module && name != "main" && !visible_export_symbols.contains(name)` → `"hidden "`）与 `table_visibility()`（`abi_module` → `"private "`）。
- `crates/utiny-backend/src/codegen/export_abi.rs`：`plan_export_wrappers` 在插入内部重命名之前，把每个将发 wrapper 的 public、非 hidden、非 `main` 导出登记进 `visible_export_symbols`。
- `crates/utiny-backend/src/codegen/emit_result.rs`：`emit_module` 在 `plan_export_wrappers` 之后置 `em.abi_module = true`；`emit_program` 不置。
- 函数定义点统一套用：`emit_function.rs`（IR 函数与 `$clo` 闭包 impl）、`emit_itables.rs`（`__imthunk_i_j` 与四类模块级常量）、`emit_dyn_call_dispatch.rs`（`utiny_dyn_call_dispatch`、`utiny_iface_deep_eq`、`__eq_N`）、`fn_ref_name.rs`（`__closure_stub`、`__gostart_N`）。入口包装 `@main` 与导出 wrapper `@<symbol>` 保持 default。
- 布局：可见性改动让 `emitter.rs`（329 行）与 `emit_function.rs`（303 行）越过 300 行上限。拆出 `crates/utiny-backend/src/codegen/emit_itables.rs`（146 行，method tables/identity descriptors/registries）与 `crates/utiny-backend/src/codegen/string_globals.rs`（32 行，字符串字面量全局与 intern）；`emitter.rs` 降到 193 行、`emit_function.rs` 降到 278 行。

## 测试

新增 `tests/abi_symbol_visibility.rs`（2 项）：

1. `test_abi_sym_04_non_exported_definitions_are_hidden`：模块含 public 导出 `abi_vis_add`/`abi_vis_sub`、hidden 导出 `abi_hidden_helper`、private 导出 `abi_private_export`，以及未被导出的 `internal_helper`。断言 wrapper `define i32 @abi_vis_add` 为 default，`.utiny_internal` 与所有非导出定义为 `define hidden`；hidden/private 导出不产 wrapper，IR 中不存在 `@abi_hidden_helper`/`@abi_private_export`。
2. `test_abi_sym_04_dynamic_exports_match_the_manifest`：以 `emit_abi_manifest` 的符号集为期望（`{abi_vis_add, abi_vis_sub}`），`clang -x ir -c` 编出对象再 `clang -shared` 链接为 `libmodule.dylib`/`.so`，用 `nm -gU --defined-only`（darwin）或 `nm -D --defined-only`（linux）取动态导出集合，去前导下划线后断言与 manifest 完全相等。

## 红 → 绿

临时给 `fn_visibility`/`table_visibility` 加 `UTINY_P31N_RED` 环境钩子，令两者恒返回空串后跑测试：0 passed / 2 failed（`/tmp/utiny-p31n-red.log`）。失败信息显示动态导出集合为 `{abi_vis_add, abi_vis_add.utiny_internal, abi_vis_sub, abi_vis_sub.utiny_internal, hidden_helper, internal_helper, private_export}`，而 manifest 只有 `{abi_vis_add, abi_vis_sub}`。恢复实现后 2 passed / 0 failed（`/tmp/utiny-p31n-green.log`）；临时钩子已删除（`grep UTINY_P31N_RED` 无命中）。

`tests/abi_export_cc05.rs` 的三处内部定义断言随契约更新为 `define hidden ... @<symbol>.utiny_internal`；wrapper 断言不变。聚焦运行：`abi_export_cc05` 3 passed、`abi_symbol_visibility` 2 passed。

## 聚焦与门禁

- 聚焦：`cargo test --locked --test abi_symbol_visibility --test abi_export_cc05` 5 passed / 0 failed。
- `cargo fmt --all -- --check` exit 0（提取后先跑 `cargo fmt --all`）。
- `cargo clippy --locked --workspace --all-targets -- -D warnings` exit 0（`/tmp/utiny-p31n-clippy.log`）。
- 布局：`crate_file_layout` 2 passed、`frontend_crate_layout` 6 passed（首次失败：`emitter.rs` 329 行、`emit_function.rs` 303 行；拆分后通过）。
- 全量：106 结果块 / 693 passed / 0 failed / 1 ignored，RC=0（`/tmp/utiny-p31n-full.log`）。

## 边界（未覆盖项）

- 只在 `emit_module`（独立模块对象）施加；`emit_program`（整程序）仍全部 default，因此 whole-program 产物不满足 ABI-SYM-04 的 nm 断言。
- hidden 只约束动态符号表；静态链接仍靠 external linkage 解析，符合“跨 TU 内部符号”的用途，但不是 `internal` 语义。
- hidden 导出的 `export.symbol` 与 IR 函数名可以不同（hidden 不产 wrapper，也不改名）；跨模块 import 按 symbol 解析时这是一个既存风险，本轮未处理。
- 未生成显式 `internal`/`private` linkage 分层，也未做 ELF `.hidden` 与 Mach-O `private_extern` 的逐目标目标文件级断言（测试走链接后 nm）。

## DAG 位置

Phase 3 / P3.1n（ADR-018 §Phase 3 的导出可见性）。前序 P3.1m（导出名与保留前缀），后续 P3.1o 待定（ABI-SYM-06 双 span、over-aligned 槽建模、ABI-CC-07 变参、ABI-CC-12 并行属性字节一致）。
