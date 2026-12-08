# ADR-018 · P3.1z ABI-SYM-06 codegen 面（emit_module 导出冲突检查）

日期：2026-12-08 · 分支 refactor/driver-process-launcher · 基线 HEAD 825e9bd（P3.1y 后）

## 目标

ABI-SYM-06 的冲突检查此前只挂在三个发射面：`emit_abi_header`（abi_header.rs:42）、`emit_abi_header_for_modules`（abi_header/modules.rs:74）、`emit_abi_manifest`（abi_manifest.rs:27）。codegen 面 `emit_module`（crates/utiny-backend/src/codegen/emit_result.rs）在 `plan_export_wrappers` 前没有碰撞检查：`ModuleIrV2.exports` 是 `Vec<ExportFunc>`，同一模块的 public 导出可以重复声明同一 C 符号，此时 `plan_export_wrappers`（export_abi.rs:19-29）把两个 `local_fn_idx` 都改名为同一 `<symbol>.utiny_internal`，`emit_export_wrappers` 再发两个同名 wrapper——静默产出非法 LLVM IR，无任何诊断。整程序面 `ProgramIrV2::exports` 是 `BTreeMap<String, usize>`（utiny-ir/src/v2/inst.rs:179），天然无重复，不需修改。

## 缺陷实录（红态）

构造：minilang/0.1 fixture 模块 exports 含 `abi_dup` 两次（local_fn_idx 0/1，各带 `emit.mlang` span）。`emit_module` 返回 Ok，产出（/tmp/utiny-p31z-red.log panic 输出原文）：

- 两份完全相同的 `define hidden void @abi_dup.utiny_internal()` 定义；
- 两份完全相同的 `define void @abi_dup()` wrapper，各自 call 同一 `.utiny_internal`。

红态测试结果：2 passed/1 failed（`test_abi_sym_06_emit_module_rejects_duplicate_public_symbol` 以 expect_err panic 形式携带上述非法 IR）。

## 修复

crates/utiny-backend/src/codegen/emit_result.rs（emit_module 内、scan_closures 之后、plan_export_wrappers 之前，行 97-102）新增：

    crate::abi_symbol_collision::ensure_unique_public_exports(std::slice::from_ref(module))?;

与 abi_header.rs:42 的单模块调用形一致；hidden/private 豁免、双 span、双 module id 语义全部复用 P3.1s 的同一实现，不新增诊断码。

## 测试（tests/abi_sym06_codegen.rs，3 项）

1. `test_abi_sym_06_emit_module_rejects_duplicate_public_symbol`：同模块同名双导出 → Err；code=E-ABI-SYMBOL-COLLISION、category=project_config、stage=link；message 含 ABI-SYM-06 与 module id；`related` 两个 span（(5,9) 与 (20,24)）。
2. `test_abi_sym_06_emit_module_allows_unique_public_symbols`：唯一 public 导出正常发射（防过度拒绝哨兵）。
3. `test_abi_sym_06_emit_module_hidden_duplicate_is_exempt`：同名一公开一 hidden 不冲突（豁免哨兵）。

红态：2 passed/1 failed → 绿态：3 passed/0 failed。

## 回归（emit_module 全部调用方）

abi_cc_differential、native_p31e_extern_aggregates（3 passed）、abi_export_cc05（3 passed）、abi_symbol_visibility（2 passed）、native_p31b_abi_cc_attrs（3 passed）、abi_symbol_collision（4 passed）、abi_header（10 passed）、abi_manifest（4 passed）、abi_explain_matrix（3 passed）——cargo 按序执行且后续套件照常完成，无失败。

## 门禁

- cargo fmt --all -- --check：PASS（过程中修正 tests/abi_sym06_codegen.rs:147 一处换行后复绿）。
- cargo test --locked --test crate_file_layout：2 passed（emit_result.rs 274 行 ≤ cap，abi_sym06_codegen.rs 155 行）。
- cargo clippy --locked --workspace --all-targets -- -D warnings：EXIT=0，零警告（2m06s，/tmp/utiny-p31z-clippy.log）。
- cargo test --locked --workspace --all-targets：119 结果块 ok/0 failed，合计 769 passed/1 ignored（P3.1y 基线 766+3 新增；FULL-EXIT=0，/tmp/utiny-p31z-full.log）。
- bash scripts/self-check.sh：SELFCHECK-EXIT=0，PASS（/tmp/utiny-p31z-selfcheck.log）。

## 提交

- ca57352 feat(abi): reject duplicate public exports on the emit_module codegen face (P3.1z)
- 本提交 docs(abi): P3.1z evidence and SPEC draft.23