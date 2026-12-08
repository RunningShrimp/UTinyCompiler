# ADR-018 · P3.1ac — ABI-CC-05 导出方向互调变体（2026-12-08）

## 目标
白板「下一步」首项：补齐导出方向（C/外部代码调用 utiny 导出函数）的 ABI-CC-05 形状变体覆盖。侦察结论（SPEC-ABI-001 §10、crates/utiny-backend/src/codegen/export_abi.rs）：导出 wrapper 自 P3.1l/P3.1r 起复用 abi_aggregate::extern_sig，与导入方向共享同一套寄存器强转，既有测试只覆盖 >16B（S24）、12B（A12）与 C 往返；≤8B 聚合、不对称 9..16B（SysV { i64, iN }）、标量 signext/zeroext 在导出方向从未断言。本轮以测试锁定，不改实现。

## 实现（仅新增测试，零实现改动）
tests/abi_export_cc05.rs 追加 variant_module（A3=3×i8 size3 align1、A9=i64+i8 size9 align8、i8/u8/i16 标量）与 emit_variant_for 助手，新增 3 项：
- 04 SysV（x86_64-unknown-linux-gnu）：`define i24 @abi_export_a3(i24 %arg0_0)`（≤8B 参数宽度=返回宽度）、`define { i64, i8 } @abi_export_a9(i64 %arg0_0, i8 %arg0_1)`、标量 `signext i8`/`zeroext i8`/`signext i16` 形状、内部 hidden define 携同名 ext 属性。
- 05 AAPCS（aarch64）：`define i24 @abi_export_a3(i64 %arg0_0)`（参数一律 i64，返回按字节宽度）、A9 `[2 x i64]` 参数对、标量同 SysV、断言无 `byval(`。
- 06 host 真实互调：clang -x ir -c 编译 wrapper .ll，C main 以头文件声明调用 A3{2,3,4}/A9{7,8}/u8 200 并断言往返值，exit 0——证明导出形状与 clang 实互通。

## 红态
首轮（job bash-e08b105966314bfa）：5 passed / 1 failed。测试 04 缺 needle `define i24 @abi_export_a3(i64 %arg0_0)`（tests/abi_export_cc05.rs:220，完整日志 /tmp/utiny-p31ac-t04.log）。根因是**测试期望写错而非实现缺陷**：needle 误用了 aarch64 的「≤8B 参数一律 i64」规则；SysV ≤8B 参数宽度与返回同宽（3B→i24），与 P3.1j clang 21 基线（abi-clang-baseline-2026-12-07.md「x86_64 ≤8B 参数/返回同宽度」）一致。测试 05（AAPCS i64 参数）与 06（真实互调）首轮即绿，证明导出方向发射形状与 clang 互通正确。作废记录：本轮初稿对 SysV ≤8B 参数形状的预期（i64）作废，以基线与互调实测（i24）为准。

## 绿态
needle 修正后：cargo test --locked --test abi_export_cc05 → **6 passed / 0 failed**（2026-12-08 21:46）。

## 门禁
批次 JOB bash-ba0e92303edf411b → /tmp/utiny-p31ac-gates.log（2026-12-08 21:51，ALLDONE exit 0）：
- cargo fmt --all -- --check：OK
- cargo clippy --locked --workspace --all-targets -- -D warnings：OK
- tests/crate_file_layout：2 passed / 0 failed；tests/frontend_crate_layout：6 passed / 0 failed
- cargo test --locked --test abi_export_cc05：6 passed / 0 failed
- cargo test --locked --workspace --all-targets：121 结果块 / 781 passed / 0 failed / 1 ignored
- bash scripts/self-check.sh：PASS

## 提交
feat 62559f8：tests/abi_export_cc05.rs（variant_module/emit_variant_for 助手 + 3 变体测试，209 insertions）；docs 提交：docs/specs/SPEC-ABI-001-utiny-abi-v1.md、docs/specs/README.md（draft.26）与本证据文档。
