# ADR-018 P3.1l：导出方向的 C ABI wrapper（ABI-CC-05）

日期：2026-12-08
分支：refactor/driver-process-launcher（基线 HEAD 7241bca）
规格：SPEC-ABI-001 draft.8 §5 ABI-CC-05 / §10（TEST-ABI-CC-05）

## 为什么

P3.1j 把 `extern` 方向的小聚合强转做完了，但导出方向仍没有 ABI-CC-05。更前面的问题是：`emit_module` 根本不发射 `is_public` 的导出符号——IR v2 的 `ModuleIrV2::exports` 只在 manifest 里被读取，后端没有为它生成任何 define。于是用 C 写的 `main` 链接 utiny 产物时，链接器直接报：

```
Undefined symbols for architecture arm64:
  "_abi_export_s24", referenced from: _main in main.o
  "_abi_export_a12", referenced from: _main in main.o
```

这既是 ABI-CC-05 的缺口，也是「导出符号不可用」的可用性缺陷。本轮把两件事一起解决：给每个公开导出发射宿主 C ABI wrapper，并把原始实现改名成内部符号。

## 做了什么

新增 `crates/utiny-backend/src/codegen/export_abi.rs`（160 行），四两拨千斤地复用已有 ABI 基础设施：

- `plan_export_wrappers`：遍历 `module.exports`，跳过非 public 与 `main`，把 `fn_name_overrides.entry(local_fn_idx)` 设为 `<symbol>.utiny_internal`（已存在则不覆盖）。内部名统一由 `llvm_fn_name` 解析，递归/间接/spawn/itables 引用自动跟随。
- `emit_export_wrappers` / `emit_export_wrapper`：用 `abi_aggregate::extern_sig` 得到与 `extern` 声明完全相同的 `ExternSig`，因此导出与导入的形状不会各写一套：
  - 参数 `Plain`：`abi_cc::typed` 形参，原值传入；
  - 参数 `Pointer`：`ptr [byval(<ty>) align 8]`（SysV）或裸 `ptr`（AAPCS），wrapper 内 `load` 后传入；
  - 参数 `Split`：形参是各 chunk 的 llvm 宽度，wrapper 分配 `[2 x i64]` 槽，按 chunk offset store（offset > 0 用 `getelementptr i8`），再 `load` 回聚合类型；
  - 结果 `RetAbi::Coerced`：调用原始聚合后 store 到 `%wret` 槽，load 成寄存器类形状后 `ret`；
  - 结果 sret（> 16 字节）：`call` 原始实现后 `store` 到 `%sret`，`ret void`；
  - 结果 `Plain`：直接 `ret` 原始聚合，签名用 `sig.ret` 保留 signext/zeroext。
- 接入点：`emit_result.rs` 在 `scan_closures` 之后调用 `plan_export_wrappers`，函数体循环后调用 `emit_export_wrappers`；`Emitter` 增加 `fn_name_overrides: BTreeMap<usize, String>`，`llvm_fn_name` 首查覆盖表。
- 公开符号形状（以 24 字节 `S24` 与 12 字节 `A12` 为例）：
  - x86_64：`define void @abi_export_s24(ptr sret({i64, i64, i64}) align 8 %sret, ptr byval({i64, i64, i64}) align 8 %arg0)`、`define { i64, i32 } @abi_export_a12(i64 %arg0_0, i32 %arg0_1)`；
  - aarch64：`define void @abi_export_s24(ptr sret({i64, i64, i64}) align 8 %sret, ptr %arg0)`、`define [2 x i64] @abi_export_a12([2 x i64] %arg0_0)`。

## 测试

新增 `tests/abi_export_cc05.rs`（313 行，3 项）：

1. `test_abi_export_cc05_01_sysv_export_shapes`：两目标之一 SysV 的完整形状——sret + byval 入参、`{i64, i32}` 的 A12、内部实现的 `<symbol>.utiny_internal` 定义与 call、`store ... ptr %sret`、`ret { i64, i32 }`。
2. `test_abi_export_cc05_02_aapcs_export_shapes`：AAPCS 的 sret + 裸指针入参、`[2 x i64]` 出参、chunk 槽 store，并负向断言整份 IR 不出现 `byval(`。
3. `test_abi_export_cc05_03_c_interop_roundtrip`：fixture 模块的 `abi_export_s24`/`abi_export_a12` 函数体只做 LoadLocal + Return；utiny `--emit llvm-ir` 得到的 .ll 由 clang `-x ir -c` 编成 .o，与 C 写的 `main` 链接运行，断言结构体字段往返（退出 0）。不是字符串比对，是真的跨语言链接。

## 红 → 绿

实现前跑 `cargo test --test abi_export_cc05`：0 passed / 3 failed。失败是实质的——IR 里根本没有 `abi_export_s24`/`abi_export_a12`，互调测试在链接阶段挂掉。

实现后：3 passed / 0 failed。02 的断言初稿与实测 wrapper 形状有偏差，按 clang 实际形状修正断言后通过（负向的 `byval` 禁令保留，没有放宽）。

## 聚焦与门禁

- 聚焦：`abi_export_cc05` 3 passed。
- 布局：`crate_file_layout` 2 passed、`frontend_crate_layout` 6 passed（`export_abi.rs` 160 行 ≤ 300）。
- `cargo fmt --all -- --check` exit 0；`cargo clippy --locked --workspace --all-targets -- -D warnings` exit 0。
- 全量：`cargo test --locked --workspace --all-targets` 104 结果块 / 686 passed / 0 failed / 1 ignored，RC=0（日志 /tmp/utiny-p31l-full.log）。
- 提交：实现与测试为 28145d0 `feat(abi): emit C ABI wrappers for exported symbols (P3.1l)`；本文档与 SPEC-ABI-001 draft.8、README 为后续 docs 提交。

## 边界（未覆盖项）

- 只有整数类聚合与 > 16 字节 sret/byval；含浮点字段的导出仍按值拒绝（`E-ABI-CC-UNSUPPORTED`），over-aligned 同样拒绝。
- 导出 wrapper 复用 `extern_sig`，因此变参导出仍不可表达（ABI-CC-07）。
- 符号可见性与保留前缀检查（ABI-SYM-01/02/04）未做；wrapper 目前默认外部可见，内部实现名依赖 `.utiny_internal` 约定而非 hidden 属性。
- utiny↔utiny 内部调用仍走内部约定（out-pointer 提升），不在本轮 ABI 边界内。

## DAG 位置

Phase 3 P3.1 的第十一块：TEST-ABI-CC-05 从 TODO 变为已实现，SPEC-ABI-001 升 draft.8（§4 两行状态、§5 ABI-CC-05 规则文本、§10 行、§16 登记），并顺带修正「调用属性发射」「聚合返回」两张已过时的现状表。剩余 P3.1 项：ABI-CC-07 变参、ABI-CC-12 并行属性字节一致、ABI-SYM-01/02、ABI-SYM-04 的 `nm` 断言、BOUND 正负例、over-aligned 槽建模；manifest schema v2 仍等 §15 DECISION-2 的 M0 决策。
