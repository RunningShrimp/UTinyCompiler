# ADR-018 / P3.1g：utiny.abi.v1 布局差分（TEST-ABI-LAYOUT-01/02/03）

- 日期：2026-12-08
- 分支：`refactor/driver-process-launcher`，基线 `c03c76c`（P3.1f）
- 规格：SPEC-ABI-001 §4.5 ABI-LAYOUT-01/02/03、§10 测试矩阵
- 关联验收：AC-ABI-01（与 clang 的布局差分）；ADR-018 Phase 3 M1 DoD

## 1. 为什么做

ABI-LAYOUT-01/02/03 此前只有文字规则与 2026-12-07 的 clang 基线记录（`abi-clang-baseline-2026-12-07.md`），§10 对应行仍是 `TODO`：没有任何可执行断言把 utiny 自己算出的布局与 clang 对齐。AC-ABI-01 要求“布局差分”，这是 Phase 3 M1 的验收项之一，因此在继续做 `utiny abi dump` / P3.2 之前先把它变成会失败的测试。

## 2. 做法

新增 `tests/abi_layout_conformance.rs`（3 个测试）：

1. 用 `c11/0.3` 模块化 profile 构建一个 C fixture（`struct Mixed`、`struct Nested`、`union Wide`），`Session::new()` 先于 `ProjectInput::from_manifest_file`，让 c11 前端完成 workspace-manifest 能力注册。
2. 从已验证 IR v2 程序（`CompiledProgram::V2`）的 `type_table` 里取出 C 前端计算出的 `size`/`align`/`StructFieldDef.byte_offset` —— 这是 utiny 的布局事实，不是 clang 的。
3. 把同一组声明与本组数字回写成 C11 探针：`_Static_assert(sizeof(struct X) == N, ...)`、`_Static_assert(_Alignof(...) == A, ...)`、`_Static_assert(__builtin_offsetof(struct X, f) == O, ...)`。
4. 对 `utiny_core::abi::SUPPORTED_TARGET_TRIPLES` 的每个 triple 跑 `clang -std=c11 -fsyntax-only -target <triple>`。任一数字不一致，clang 会拒绝探针，测试失败并打印探针源码与 stderr。
5. 测试同时把期望值钉在代码里（来自 2026-12-07 基线），即使 clang 缺失也不会静默漂移：`Mixed` 24/8（a=0，b=8，c=16）、`Nested` 32/8（m=0，tail=24）、`Wide` 8/8。

`ABI-LAYOUT-03`（`size % align == 0`）另做纯 Rust 断言，遍历 fixture 内所有聚合。

## 3. 红 → 绿

本轮没有发现布局缺陷：首次运行 `01`/`03` 即通过，`02` 失败在测试自己的计数断言（`Mixed` 3 个字段 + `Nested` 2 个字段 = 5，断言写成了 6）。修正为 5 后三测全绿。这条记录是为了避免把“测试作者笔误”误记为编译器修复。

```
running 3 tests
test test_abi_layout_03_size_is_a_multiple_of_align ... ok
test test_abi_layout_01_size_and_align_match_clang ... ok
test test_abi_layout_02_field_offsets_match_clang ... ok
test result: ok. 3 passed; 0 failed; 0 ignored;
```

clang 版本：Apple clang 21.0.0（clang-2100.4.1.1）。两目标均实际执行（`--nocapture` 无 skipping 输出）。

## 4. 全量门禁

（见提交前门禁记录：`cargo test --locked --workspace --all-targets`、fmt、clippy `-D warnings`、`crate_file_layout`、`frontend_crate_layout`、`scripts/self-check.sh`。）

## 5. 边界

- 只覆盖一组 fixture（嵌套 struct、union、标量混合）；packed、位域、HFA、over-aligned、数组按值、C++/Go/Rust 侧布局均未覆盖。
- 两个已支持目标都是 LP64，`long`=8 的结论不适用于未支持目标（§12 非目标）。
- clang 不在 PATH 时测试打印 skipping 并通过；门禁环境必须保证 clang 存在（CI 需显式检查）。
- 布局数字来自 C 前端；Go/Rust/C++ 前端各自的结构布局仍未与本差分对齐（P3.2 混编前需补）。
- `TEST-ABI-LAYOUT-05`（over-aligned 拒绝）与 `TEST-ABI-CC-02`（属性集合双向比较）仍为 `TODO`。

## 6. DAG 位置

Phase 3 第三块验收地基（P3.1g）完成：ABI 身份表 → 边界检查 → 头文件 → 属性发射 → sret/byval → header CLI → **布局差分**。AC-ABI-01 由此具备可执行证据；下一步是 `utiny abi dump`（ABI-SYM-09/SYM-04）与 TEST-ABI-CC-02 的双向互调。
