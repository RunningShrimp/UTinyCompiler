# ADR-018 P3.1j：小整型类聚合的寄存器类强转（ABI-CC-03）

日期：2026-12-08
分支：refactor/driver-process-launcher（基线 HEAD e1cb1c5）
规格：SPEC-ABI-001 draft.7 §5 ABI-CC-03 / §10（TEST-ABI-CC-03）

## 为什么

P3.1e 只处理了 > 16 字节聚合的 sret/byval；≤ 16 字节的聚合一直作为 LLVM 聚合值直接越边界。clang 不这样做：它先把小聚合按目标 ABI 的寄存器类强转成整数宽度，再放进参数/返回寄存器。两侧对不上，真实互调就出错。

缺陷不是理论推演，是手工互调跑出来的：用 clang 编译 provider.c 并打成 libprovider.a，utiny 编译 consumer.c 链接它，然后按值进出以下两个结构：

- `struct M16 { long a; int b; int c; }`（24 字节布局中的 16 字节混合字段）：consumer 读到 `r.c` 错误，进程返回 43。
- `struct A3 { char a; char b; char c; }`（3 字节）：返回值字段错误，进程返回 54。

其余 8 字节以内的 `A1/A2/A4/A5/A8` 与 16 字节的 `A16`、指针参数、`i8/u8/i16/u16` 符号扩展、`_Bool`、24 字节 sret/byval 均正常；所以问题精确限定在“≤ 16 字节整数类聚合的寄存器类强转”。

## clang 基线（21.0.0）

用 `clang -target <triple> -S -emit-llvm -O0` 对每个形状取 declare/define，两个支持目标各一遍。整数类聚合的结论：

| 目标 | 参数 | 返回 |
|---|---|---|
| aarch64-apple-darwin | ≤ 8 字节一律 `i64`；9..16 字节 `[2 x i64]` | ≤ 8 字节按字节宽度 `i8/i16/i24/i32/i64`；9..16 字节 `[2 x i64]` |
| x86_64-unknown-linux-gnu | ≤ 8 字节按字节宽度；9..16 字节 `(i64, iN)` | ≤ 8 字节按字节宽度；9..16 字节 `{ i64, iN }` |

`N` 不是 `size-8`，而是第二个 eightbyte 实际占用的字节宽度：`struct A9 { long a; char b; }` 是 `i64 + i8`，`struct A12 { int a; int b; int c; }` 是 `i64 + i32`，`M16` 与 `A16` 是 `i64 + i64`，`char[9]` 是 `i64 + i8`。宽度必须从字段布局递归算出来，猜 size 会错。

浮点聚合不走整数类：`struct F2 { float x; float y; }` 在 aarch64 是参数 `[2 x float]`、返回 `%struct.F2`，`struct D2 { double x; double y; }` 在 x86_64 是参数 `(double, double)`、返回 `{ double, double }`。HFA/SSE 的强转本轮不实现，按值越边界一律 `E-ABI-CC-UNSUPPORTED`；over-aligned（align > 8）按值同样拒绝。

C 前端限制（踩到的，不是新问题）：多声明符 `long a, b, c;` 报 `E-C11-SYNTAX expected symbol ;`，测试源码必须一行一个声明；同一行写多个独立声明可以。

## 做了什么

`crates/utiny-backend/src/codegen/abi_aggregate.rs` 从 104 行涨到 353 行，超过 300 行布局上限，改为目录模块：

- `crates/utiny-backend/src/codegen/abi_aggregate/mod.rs`（170 行）：`ExternSig` 增加 `args: Vec<ArgAbi>` 与 `ret_abi: RetAbi`；`ArgAbi = Plain | Pointer { byval } | Split(Vec<Chunk { offset, llvm }>)`，`RetAbi = Plain | Coerced { llvm }`；保留 > 16 字节的 sret/byval 路径。
- `crates/utiny-backend/src/codegen/abi_aggregate/register_class.rs`（198 行）：`cc_id`（`abi_target` 命中两目标，否则按 arm64/aarch64 启发式——宿主 fallback `arm64-apple-macosx27.0.0` 不在身份表内）、`register_aggregate`（≤ 16 字节、align ≤ 8、不含浮点字段才强转）、`contains_float`、`width`、`arg_chunks`、`ret_chunk`、`second_eightbyte_width`、`mark_occupied`（Struct 按 `byte_offset` 递归、Array 按元素步长、Union 整块、bitfield 保守整块、Pointer 停）。
- `crates/utiny-backend/src/codegen/emit_inst/call.rs`（193 行）：`CallExtern` arm 按三种 `ArgAbi` 发射——Plain 直接传，Pointer 分配槽并传指针（SysV 带 byval），Split 分配 `[2 x i64]` 槽、store 聚合后逐 chunk load（offset > 0 用 `getelementptr i8`）；结果 `Coerced` 时 call 得到 llvm 值，store 到 16 字节槽，再按聚合类型 load 并 push。
- declare 行由 `emit_result.rs` 里已有的 `extern_sig` 循环统一生成，因此 declare 与 call site 自动一致。
- `crates/utiny-driver/src/diagnostics/abi.rs` 的 `E-ABI-CC-UNSUPPORTED` explain 文本同步：由“头文件无法表达”扩为“头文件或 codegen 拒绝（浮点寄存器类/over-aligned）”。

新增测试 `tests/native_p31j_abi_coerce.rs`（378 行，3 个测试）：

1. `test_p31j_01_host_interop_coerces_small_aggregates`：clang 编 `provider.c` + `ar rcs` 成库，utiny consumer 经 `NativeBuildRequest.link_dirs/link_libs` 链接，按值互调 11 个结构（A1/A2/A3/A4/A5/A8/A9/A12/A16/M16/N16），provider 改字段、consumer 校验，失败码 51..73；断言进程退出 0。
2. `test_p31j_02_declarations_match_clang_register_classes`：两个 `--target-triple` 各跑一次 `--emit llvm-ir`，断言 declare 与 call 的形状（例如 x86_64 `declare { i64, i32 } `utiny_ext_a12(i64, i32)`、aarch64 `declare [2 x i64] `utiny_ext_a12([2 x i64])`），并负向断言不存在 `declare %struct.A12 `utiny_ext_a12` 这种裸聚合声明。
3. `test_p31j_03_float_aggregates_are_rejected_at_the_boundary`：浮点聚合按值越边界，断言构建失败且诊断含 `E-ABI-CC-UNSUPPORTED`。此测试用 `EmitKind::LlvmIr` 而不是 `Executable`：`Executable` 会先在链接阶段报 `E-NATIVE-LINKER-FAILED`，测不到 codegen 的拒绝。

## 红 → 绿

实现前（测试已写）跑 `cargo test -p utiny-compiler --test native_p31j_abi_coerce`：0 passed / 3 failed。

- 01 第一个失败码是 `Some(54)`，对应 3 字节 `A3` 的返回字段，而不是 16 字节的 `M16`——说明 ≤ 8 字节的返回路径同样错。
- 02 实际发射仍是 `call {i32} `utiny_ext_a4({i32} ...)`、`{i64, i8}`、`{i32, i32, i32}` 这类裸聚合。
- 03 当时用 `Executable`，拿到的是 `E-NATIVE-LINKER-FAILED`，与 codegen 拒绝无关；改为 `EmitKind::LlvmIr` 后红态才是“构建成功但应失败”。

实现后同一条命令：3 passed / 0 failed。互调测试不是字符串断言，它真的把 clang 产物和 utiny 产物链接在一起跑。

## 聚焦与门禁

- 聚焦：`native_p31j_abi_coerce` 3；同一轮 ABI 电池全绿——`abi_header`、`abi_header_cli`、`abi_layout_conformance`、`abi_manifest`、`abi_dump_cli`、`abi_cc_differential`、`native_p31b_abi_cc_attrs`、`native_p31d_target_triple`、`native_p31e_extern_aggregates`。
- 布局：`cargo test --test crate_file_layout` 2 passed（新模块 170/198 行 ≤ 300）。
- 全量：103 结果块 / 683 passed / 0 failed / 1 ignored，退出码 0（日志 `/tmp/utiny-p31j-full2.log`，最终树第二次运行；首轮 `/tmp/utiny-p31j-full.log` 数字相同，但编译早于 `diagnostics/abi.rs` 的 explain 文本修改，故重跑取最终树证据）；`cargo fmt --all -- --check` exit 0；`cargo clippy --locked --workspace --all-targets -- -D warnings` exit 0。
- 提交：实现与测试 `269956e`；本文档与 SPEC-ABI-001 draft.7、README 的文档提交紧随其后。

## 边界（未覆盖项）

- 浮点寄存器类（HFA/SSE）未实现：含 `float`/`double` 字段的 ≤ 16 字节聚合按值越边界被拒绝，按指针可以。
- over-aligned（align > 8）按值拒绝；ABI-LAYOUT-05 的槽建模仍未做。
- bitfield 结构的第二个 eightbyte 宽度采用保守整块占用，与 clang 的位域分类可能不同；packed 未测。
- 只覆盖 extern 边界；utiny 自身函数的 define 仍用内部约定，导出方向的 ABI-CC-05 互调测试仍为 TODO。
- 变参、函数指针参数、多值返回（ABI-CC-06 已单独拒绝）不在本轮范围。
- 强转只对整数类聚合；`String` 作为 16 字节 ABI 文本仍走 `Plain`（两个指针/整数寄存器），不受本轮影响。

## DAG 位置

Phase 3 P3.1 的第十块：TEST-ABI-CC-03 从 TODO 变为已实现，SPEC-ABI-001 升 draft.7（ABI-CC-03 规则文本按实测细化、§10 新增行、§16 登记）。剩余 P3.1 项：ABI-CC-05 导出方向互调、ABI-CC-07 变参码、ABI-CC-12 并行属性字节一致、ABI-SYM-01/02、ABI-SYM-04 的 `nm` 断言、BOUND 正负例、over-aligned 槽建模；manifest schema v2 仍等 §15 DECISION-2 的 M0 决策。