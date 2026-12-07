# ADR-018 P3.1r：整程序 C ABI 导出面与 ABI-CC-12 并行确定性

日期：2026-12-08
分支：refactor/driver-process-launcher（基线 HEAD 79293f4）
规格：SPEC-ABI-001 draft.13 §5 ABI-CC-05/ABI-CC-12 / §6.4 / §10（TEST-ABI-CC-05、TEST-ABI-CC-12）
实现提交：c959030（feat(abi): emit C ABI exports for whole-program builds and pin jobs parity (P3.1r)）

## 为什么

ABI-CC-12 要求同一 IR 在 `--jobs 1` 与 `--jobs 4` 下发射的 ABI 签名与属性逐字节一致。做确定性探针时发现更严重的问题：整程序 native 构建（CLI `build --target native`）**完全不发射 C ABI 导出面**。

复现（`/tmp/utiny-p31r-probe`，c11/0.3 四模块工程，导出 `struct S24 abi_export_s24(struct S24)`、`struct A12 abi_export_sum(struct A12)`）：

- `build --emit llvm-ir` 的 `.ll` 只有模块前缀内部名：`define {i64,i64,i64} @__m0_abi_export_s24(...)`、`define i32 @__m0_abi_export_sum(...)`，没有 `@abi_export_s24` / `@abi_export_sum`。
- `nm -gU` 只有 `___m0_abi_export_s24` 等内部符号，没有承诺的 `_abi_export_s24`。
- 原因是 P3.1l 的 wrapper 只接在 `emit_module`（独立模块对象）上；整程序 `emit_program` 从不调用 `plan_export_wrappers`。用 C 调用方链接该产物会 undefined。

决定：P3.1r 同时补整程序导出面（ABI-CC-05 缺口）与 ABI-CC-12 的确定性测试。

## 做了什么

1. `crates/utiny-ir/src/v2/inst.rs`：`ProgramIrV2` 新增 `#[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub exports: BTreeMap<String, usize>`（符号 → 函数索引）。空表不进入序列化 payload，既有无导出程序的 artifact 字节不变；文件 703→710 行，`tests/crate_file_oversize` 的 cap 同步为 710。
2. `crates/utiny-ir/src/v2/linker/symbols.rs`：`GlobalExport` 记录 `is_hidden`；`crates/utiny-ir/src/v2/linker/entry.rs` 在 `build_symbol_map` 之后把非 hidden 的 public 导出填入 `exports`，再构造 `ProgramIrV2`。`BTreeMap` 顺序即符号序，wrapper 发射顺序确定。
3. `crates/utiny-backend/src/codegen/export_abi.rs`：`emit_export_wrapper` 从 `&ExportFunc` 泛化为 `(symbol, fn_idx, params, results, ir)`；新增 `plan_program_export_wrappers`（跳过 `main`，登记 `visible_export_symbols`，内部定义改名 `<symbol>.utiny_internal`）与 `emit_program_export_wrappers`（缺函数索引 → `E-ABI-CC-UNSUPPORTED`）。模块路径改为传 export 字段，规则与整程序完全共用。
4. `crates/utiny-backend/src/codegen/emit_result.rs`：`emit_program` 在 `ir.exports` 非空时调用 plan/emit wrappers 并置 `abi_module = true`，使 P3.1n 的 `hidden`/private 可见性同样生效；`exports` 为空时行为与字节保持原样（c11/0.2 等整项目前端不填 exports）。
5. 尺寸副作用：`ProgramIrV2` 增加 24 字节后，`FrontendProgram`（`spi.rs`）与 `AnalyzedProgram`（`outcomes.rs`）触发 `clippy::large_enum_variant`。两处按仓库既有先例（`CompiledProgram` 等 5 处）加 `#[allow(clippy::large_enum_variant)]` 并写明理由：每次编译产出一个值、非热路径，Box 会改 SPI 契约。

## 测试

新增 `tests/abi_cc12_parallel_determinism.rs`（2 项）：

1. `test_p31r_01_whole_program_emits_c_abi_wrappers_deterministically`：同一 c11/0.3 四模块工程对 aarch64-apple-darwin 与 x86_64-unknown-linux-gnu 各跑 `--jobs 1/4 --emit llvm-ir`，断言两跑字节相同；断言 24B 导出 `define void @abi_export_s24(ptr sret({i64, i64, i64}) align 8 %sret`、内部定义 `define hidden {i64, i64, i64} @abi_export_s24.utiny_internal(...)`、`store {i64, i64, i64} %r0, ptr %sret, align 8`；12B 导出按目标断言 AAPCS64 `define [2 x i64] @abi_export_sum([2 x i64] %arg0_0)` 与 SysV `define { i64, i32 } @abi_export_sum(i64 %arg0_0, i32 %arg0_1)`；并负向断言不得出现 `define double @ceil(`/`@pow(`/`define ptr @malloc(`/`define i32 @putchar(`——libc-utiny 是编译器支持代码，不进 C ABI 面。
2. `test_p31r_02_object_symbol_tables_match_across_jobs`：主机目标 `--emit obj --jobs 1/4`，断言 `.o` 字节相同、`nm` 输出相同，且符号表里 `abi_export_s24`/`abi_export_sum` 为 `T`（精确名比较，macOS 允许前导 `_`）；同时断言 `ceil`/`malloc`/`putchar`/`puts` 不在导出集合。

## 红 → 绿

临时把 `emit_result.rs` 两处 `if !ir.exports.is_empty()` 改成 `if false && !ir.exports.is_empty()`，跑 `cargo test --locked -p utiny-compiler --test abi_cc12_parallel_determinism`：0 passed / 2 failed，失败信息显示 nm 只有 `___m0_abi_export_s24` 等内部符号、无 `_abi_export_s24`（`/tmp/utiny-p31r-red.log`）。恢复后 2 passed / 0 failed（`/tmp/utiny-p31r-green.log`）。

## 聚焦与门禁

- 聚焦（回归修复后复跑）：`abi_cc12_parallel_determinism` 2、`backend_spi_contract` 9、`v03_m4_virtual_stdlib` 5、`abi_export_cc05` 3、`native_p31j_abi_coerce` 3、`abi_symbol_visibility` 2，全部 0 failed，RC=0（`/tmp/utiny-p31r-targeted2.log`）。
- `cargo fmt --all -- --check` exit 0（`/tmp/utiny-p31r-fmt.log`）。
- `cargo clippy --locked --workspace --all-targets -- -D warnings` exit 0（`/tmp/utiny-p31r-clippy3.log`）。
- 布局：`crate_file_layout` 2 passed、`frontend_crate_layout` 6 passed（`/tmp/utiny-p31r-layout.log`）。
- 全量：109 结果块 / 706 passed / 0 failed / 1 ignored，RC=0（`/tmp/utiny-p31r-full4.log`，06:34:40–06:43:04 约 8m24s；第三次全量的 `native_p31b_abi_cc_attrs` 期望已按新导出名更新，见下节）。

## 回归：`ceil` 重定义（P3.1r 首次全量门禁）

首次全量在 `backend_spi_contract` 的 `test_backend_p2_4_06_native_request_selects_the_backend` 中止（26 结果块 143 passed 1 failed，RC=101，`/tmp/utiny-p31r-full.log`），clang 报 `<stdin>:4387:16: error: invalid redefinition of function 'ceil'`。

根因两层：① libc-utiny 的 `fabs/floor/ceil/sqrt/sin/cos` 等 utiny 层函数（`build_libc_builtins_module_fn.rs:154-175`）体内通过 `BuiltinAt MathCeil` 调用宿主 `@ceil`（`emit_builtin.rs:88-96`）；② P3.1r 让 linker 把模块全部 public 导出（含 libc-utiny 的 `ceil`/`malloc`/`putchar`）填入 `ProgramIrV2::exports`，`emit_program` 因此为 `ceil` 改名 `@ceil.utiny_internal` 并发射 `define double @ceil` wrapper，wrapper 内部又调用宿主 `@ceil`；同时 `Emitter::decl` 缓存的 `declare double @ceil(double)` 被排到 wrapper 之后 → clang 解析为 redefinition。即使调整声明顺序，宿主调用也会解析到 wrapper 形成自递归，因此只能从导出面解决。

修复：`crates/utiny-frontend-c/src/c11/stdlib_archive.rs` 的 `hide_stdlib_helpers` 改名 `hide_stdlib_surface`，不再只按保留前缀筛选，而是把 libc-utiny 四个模块（`libc.string`/`libc.ctype`/`libc.stdlib_core`/`libc.builtins`）的全部导出 `is_hidden = true`。`build_symbol_map` 不看 `is_hidden`，所以模块间链接与既有 stdlib 功能不受影响；`ProgramIrV2::exports` 过滤 hidden，因此 `ceil` 等保留模块前缀名（`@__m2_ceil`）且无 wrapper。修复后探针 `out2.ll` 只剩 `declare double @ceil(double)` 与 `define hidden double @__m2_ceil(...)`，失败单测转绿。

教训：新增任何“程序导出面”都必须核对编译器支持代码（stdlib 归档）是否被卷入；`is_hidden` 是唯一既不破坏模块间链接、又能把符号挡在 C ABI 三面（header/manifest/wrapper）之外的开关。

## 回归：`putchar` 重定义（P3.1r 第二轮全量门禁）

第二轮全量（`/tmp/utiny-p31r-full2.log`，65 结果块 471 passed 1 failed 1 ignored，RC=101）在 `native_m3_go_poly_parallel` 的 `test_native_m3c_08_cpp_exceptions_raii` 中止，clang 报 `<stdin>:2124:13: error: invalid redefinition of function 'putchar'`，随后 `2124 | declare i32 @putchar(i32)`。

根因：cpp20 的标准库归档不是 frontend-c 的 `c11_stdlib_archive`，而是由 `crates/utiny-stdlib/src/cpp20_stdlib/cpp20_stdlib_archive_fn.rs` 调用 `build_cpp20_builtins_module()` 构造，未经过 `hide_stdlib_surface`；其中的 `putchar`（`build_cpp20_builtins_module_fn/io.rs`）是 public 导出，被整程序导出面包成 C ABI wrapper，wrapper 内又调用宿主 `@putchar`，同样造成重定义。

修复：在该文件内新增同语义的 `hide_stdlib_surface(mut module: ModuleIrV2)`，对 `libcpp20-utiny` 的全部导出置 `is_hidden = true`，`cpp20_stdlib_archive()` 改为 `verify_module_ir_v2(hide_stdlib_surface(build_cpp20_builtins_module()))`。修复后 `native_m3_go_poly_parallel` 整文件 23 passed / 0 failed（含 `test_native_m3c_08`）；`v03_m4_virtual_stdlib` 5、`abi_cc12_parallel_determinism` 2、`native_p31j_abi_coerce` 3 仍全绿。

教训：编译器支持代码现在有两个归档来源（`libc-utiny` 与 `libcpp20-utiny`），任何新增“程序导出面”都必须同时核对两者；只处理 frontend-c 的归档会漏掉 cpp20 构建链。

附注（既有测试顺序依赖，与 P3.1r 无关）：用过滤器单跑 `test_native_m3c_08` 会在 `tests/native_m3_go_poly_parallel.rs:1038` 报 `E-PROJECT-MANIFEST`（`cpp20/0.1` manifest 含 `stdlib`），因为 manifest 校验依赖 `FrontendRegistry::builtin()` 懒加载注册的 profile 目录；整文件运行时更早的测试已初始化该目录，故通过。该顺序依赖在 P3.1r 之前就存在（`manifest_loader.rs` 与 `registry.rs` 本轮均未改），全量套件不受影响。

## 夹具更新：`native_p31b_abi_cc_attrs`（P3.1r 第三次全量）

第三次全量在 71 个结果块后中止（RC=101，`/tmp/utiny-p31r-full3.log`）：`cargo test --locked -p utiny-compiler --test native_p31b_abi_cc_attrs` 为 1 passed / 2 failed。原因不是产品回归，而是 P3.1r 让 c11/0.3 的 public 导出（`f_i8` 等）进入 `ProgramIrV2::exports`，整程序发射时改名 `f_i8.utiny_internal` 并包 C ABI wrapper，旧断言里的模块前缀名 `@__m0_f_i8` 不再存在。

实测新形状：内部定义 `define hidden signext i8 @f_i8.utiny_internal(i8 signext %arg0)`，wrapper 定义 `define signext i8 @f_i8(i8 signext %arg0)`，内部调用点 `call signext i8 @f_i8.utiny_internal(i8 signext %v2)`（wrapper 转发时参数不带扩展属性）。

更新 `tests/native_p31b_abi_cc_attrs.rs`：测试 01 同时断言六个 wrapper 定义与六个 hidden 内部定义的扩展属性；测试 02 断言内部调用点的扩展属性；i32 不带 `signext`/`zeroext` 的负向断言保留。改后该测试 3 passed / 0 failed（`/tmp/utiny-p31r-p31b.log`），ABI-CC-02 的验收意图不变。

## 边界（未覆盖项）

- 整程序 wrapper 只从 `ProgramIrV2::exports` 驱动。c11/0.2 整项目前端直接构造 `ProgramIrV2` 且不填 exports，因此其可执行产物行为不变；模块化 profile（c11/0.3 等）才获得 C ABI 导出面。
- 测试 02 的 `.o` 字节一致只在主机目标验证；跨目标 `.o`（aarch64 交叉用宿主 clang）仍由测试 01 的 `.ll` 形状间接覆盖，未做跨目标对象字节断言。
- 含浮点字段聚合仍按 `E-ABI-CC-UNSUPPORTED` 拒绝；over-aligned 按值仍由 ABI-LAYOUT-05 拦截。
- `exports` 进入 payload 会改变有导出程序的 artifact `payload_digest`（缓存键随之变化）；无导出程序不受影响。
- `ProgramIrV2` 的 `exports` 校验只保证索引存在；函数签名与导出表的一致性仍由 `verify_ir_v2` 的既有签名检查承担。

## 作废留痕

- SPEC-ABI-001 §2.1 旧口径「导出边界 wrapper 仅模块对象有，整程序 `emit_program` 保持 default」作废：P3.1r 起整程序在 `exports` 非空时同样发射 wrapper 并启用 hidden 可见性；空导出程序仍保持原字节。
- §2.2 旧结论「当前链路不存在任何 ABI 属性发射」作废为历史基线：signext/zeroext、sret/byval、寄存器类强转自 P3.1b/P3.1e/P3.1i/P3.1j/P3.1l 起已落地。
- 旧假设「ABI-CC-12 只是测试项、导出面只需模块对象」作废：整程序不填 exports 时链接 C 调用方会 undefined，ABI-CC-12 的探针因此暴露了 ABI-CC-05 的真实缺口。

## DAG 位置

Phase 3 / P3.1r。前序 P3.1q（ABI-CC-07）；后续待做：ABI-SYM-06 双 span、BOUND 正负例，然后 Phase 4 utiny-query/frontends-common、Phase 5。
