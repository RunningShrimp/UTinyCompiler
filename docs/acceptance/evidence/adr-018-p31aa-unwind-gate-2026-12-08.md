# ADR-018 · P3.1aa ABI-CC-10 静态 unwind 校验（导出边界双面）

日期：2026-12-08 · 分支 refactor/driver-process-launcher · 基线 HEAD 63d7161（P3.1z 后）

## 目标

ABI-CC-10（SPEC-ABI-001 §7.6）规定异常/panic 不得跨越 `utiny.abi.v1` 导出边界。`E-ABI-UNWIND-UNSUPPORTED` 此前只是 ExplainRegistry 的占位注册（`abi_planned.rs` 兜底行，rule 文本还误引 ABI-CC-08），编译器没有任何静态检查：导出函数体内 `ThrowAt` 在活跃 handler 深度 0 可达时被静默链接并发射，异常会在运行期穿透 C 调用方（未定义行为）。本阶段把规则接入两个面：模块 verify（主门，`verify_module_ir_v2`）与链接 verify（档案来源导出的纵深防御，`verify_ir_v2`）。

## 实现

- `crates/utiny-ir/src/v2/unwind_scan.rs`（新增）：CFG handler 深度传播扫描。以函数各基本块入口的「活跃 handler 嵌套深度」为状态：`TryPush` 正常边深度 +1，其异常边把提升后的深度带入 `catch_block`（handler 在 catch 体内仍活跃）；`TryPop{count}` 递减；多前驱在块入口合并取 max（保守少报方向：宁可放过不误报）。`ThrowAt`/`RethrowAt` 在深度 0 到达 → 该函数含静态可判定的越界 unwind 出口。
- `crates/utiny-ir/src/v2/module/verify_exports.rs`（新增 `check_export_unwind_surface`）：模块 verify 面对每个 `is_public && !is_hidden` 导出函数跑扫描，命中 → `E-ABI-UNWIND-UNSUPPORTED`（category `project_config`、stage `link`、anchor `check:abi:unwind:<symbol>`、携带导出 span）。
- `crates/utiny-ir/src/v2/linker/abi_boundary.rs`（新增 `check_export_unwind`）：链接面对导出保留同一规则作纵深防御，`linker/entry.rs` 在 `verify_ir_v2` 主流程挂载。
- `crates/utiny-driver/src/diagnostics/abi.rs`：UNWIND 精确注册从 `abi_planned.rs` 兜底迁入，rule 文本修正为引用 ABI-CC-10 而非 CC-08；`tests/abi_explain_matrix.rs` 的 `(code,category,stage)` 快照同步为 `("E-ABI-UNWIND-UNSUPPORTED","user_source","link")`。

已知保守缺口（测试钉住，非缺陷）：编译器自身「未匹配 catch」生成的 rethrow 尾在活跃 handler 内运行（深度 ≥1），静态不可判定为跨边界 → 保持接受；运行期守卫留 TODO（SPEC §7.6）。

## 缺陷实录（红态）

- 程序面（`link_modules_v2_bag_extern`）：exports 含 `escape_probe`（函数体 `ConstInt; ThrowAt`，无任何 TryPush/TryPop）→ 链接 Ok，零诊断。
- e2e（c11/0.3 app + cpp20/0.1 plugin 混编工程）：app 导出裸 throw 函数 → `Session::build` Ok，静默通过。
- 红态测试：4 passed/2 failed（/tmp/utiny-p31aa-red-*.log）。失败的两项正是目标缺口：`test_abi_cc10_01_exported_bare_throw_is_rejected`（e2e）与导出 `ThrowAt`@depth0 的程序面用例；其余 4 项是防过度拒绝哨兵，实现前即绿。首跑曾 1 passed/5 failed，其中 4 项失败为 fixture 笔误（E2E_MODULES 常量开头多一个 `#`），修正后进入上述稳定红态。

## 测试（tests/abi_cc10_unwind.rs，6 项）

1. `test_abi_cc10_01_exported_bare_throw_is_rejected`：e2e 导出裸 throw → `E-ABI-UNWIND-UNSUPPORTED`。
2. `test_abi_cc10_02_try_catch_wrapped_export_is_accepted`：导出函数 try/catch 包裹 → Ok。
3. `test_abi_cc10_03_internal_throw_with_clean_export_is_accepted`：仅内部 throw + 干净导出 → Ok。
4. `test_abi_cc10_04_unmatched_catch_rethrow_is_accepted`：未匹配 catch 的 rethrow 尾 → Ok（保守缺口哨兵，运行期守卫 TODO）。
5. `test_abi_cc10_05_module_verify_rejects_exported_throw_at_depth_zero`：模块 verify 直接拒绝导出 `ThrowAt`@depth0（code/stage/message 含 ABI-CC-10 与 escape_probe span 断言）。实现过程中发现模块面先于链接面拦截，断言位置相应定在 `verify_module_ir_v2`。
6. `test_abi_cc10_06_internal_throw_program_links`：无导出的内部 throw 程序正常链接（防误伤哨兵）。

红态 4 passed/2 failed → 绿态 6 passed/0 failed（/tmp/utiny-p31aa-green.log）。

## 门禁

- cargo fmt --all -- --check：PASS（过程中修正 `crates/utiny-ir/src/v2/linker/entry.rs:1` import 排序与 `tests/abi_cc10_unwind.rs` 三处 `ConstInt` 单行字面量后复绿）。
- cargo clippy --locked --workspace --all-targets -- -D warnings：exit 0，零警告。
- cargo test --locked --test crate_file_layout：2 passed；cargo test --locked --test frontend_crate_layout：6 passed。
- cargo test --locked --test abi_cc10_unwind：6 passed/0 failed；cargo test --locked --test abi_explain_matrix：3 passed/0 failed。
- cargo test --locked --workspace --all-targets：120 结果块/775 passed/0 failed/1 ignored（/tmp/utiny-p31aa-final-full.log）。
- bash scripts/self-check.sh：PASS（/tmp/utiny-p31aa-final-selfcheck.log）。

以上为最终树单一后台批次 bash-4247077d54094f4e 的分步结果（fmt/clippy/布局/前端布局/cc10/explain/全量/self-check 全部 exit 0）。

## 提交

- `e7fd68d` feat(abi): statically reject unwind escapes across utiny.abi.v1 exports (P3.1aa)：10 文件 +506/−13（新增 `crates/utiny-ir/src/v2/unwind_scan.rs`、`tests/abi_cc10_unwind.rs`；修改 `verify_exports.rs`、`abi_boundary.rs`、`linker/entry.rs`、`verified_module_ir_v2.rs`、`v2/mod.rs`、`diagnostics/abi.rs`、`diagnostics/abi_planned.rs`、`tests/abi_explain_matrix.rs`）。
- 本证据文档随 docs 提交入库：docs(abi): P3.1aa evidence and SPEC draft.24（SPEC-ABI-001 §7.6 规则条/§9 诊断表 stage/§10 矩阵行/changelog draft.24、docs/specs/README.md 版本行、本文件）。
