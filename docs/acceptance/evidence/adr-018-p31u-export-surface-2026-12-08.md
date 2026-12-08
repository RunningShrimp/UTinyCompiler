# P3.1u 证据：导出方向 C ABI 类型面校验（ABI-BOUND-10 / SLICE-02 / ABI-LAYOUT-07 / ABI-CC-06 / ABI-LAYOUT-05）

- 日期：2026-12-08
- 分支：refactor/driver-process-launcher
- 基线：74211aa（P3.1t 完成后）
- 规格：docs/specs/SPEC-ABI-001-utiny-abi-v1.md draft.16
- 实现提交：09d49af
- 全量：112 结果块 / 724 passed / 0 failed / 1 ignored，RC=0（/tmp/utiny-p31u-full3.log；首轮 full.log 与第二轮 full2.log 分别因 cpp20 与夹具分层问题中止，见 §4b/§4c）

## 1. 为什么做

模块验证（verify_module_ir_v2）此前只对 public 导出检查两件事：符号名文法/保留前缀（P3.1m）与 over-aligned 按值（P3.1o）。其余类型面约束散落在更晚的阶段：

- Slice 按值、TaggedEnum 按值、多值结果（ABI-CC-06）只在 `utiny abi header` / manifest 生成时被拒（abi_header.rs、abi_manifest.rs）；
- 句柄逃逸（Map/Chan/Interface/Closure）只在链接器的 **import** 侧 `linker/abi_boundary.rs` 被拒；
- 结果是 `utiny check` 能接受一个 public 导出，而随后 header/manifest/链接期才失败，同一个形状在导入侧被拒、导出侧却通过。

ABI 契约要求同一套类型面规则在两侧对称生效，且诊断阶段是 check（SPEC §9 对 E-ABI-TYPE-UNSUPPORTED / E-ABI-HANDLE-ESCAPE 的阶段标注）。P3.1u 把导入侧谓词抽成共享实现，并在模块验证期对导出执行。

## 2. 实现

- 新增 `crates/utiny-ir/src/v2/types/abi_surface.rs`（118 行）：`TypeTable::handle_escape` / `slice_by_value` / `tagged_by_value`，用 visited 集合防递归；`handle_escape` 跟进 Pointer/Array/Struct/Union/Named/TaggedEnum，Slice/TaggedEnum 判定在 Pointer 处停止（指针目标不按值布局）。`types.rs` 注册 `mod abi_surface;`。
- 新增 `crates/utiny-ir/src/v2/module/verify_exports.rs`（170 行）：`check_export_surface(table, export)` 顺序为保留前缀（E-ABI-SYMBOL-RESERVED）→ 符号名文法（E-ABI-SYMBOL-INVALID）→ 多值结果（E-ABI-TYPE-UNSUPPORTED，ABI-CC-06）→ 参数/结果句柄逃逸（E-ABI-HANDLE-ESCAPE，ABI-BOUND-10）→ TaggedEnum 按值（E-ABI-TYPE-UNSUPPORTED，ABI-LAYOUT-07）→ Slice 按值（E-ABI-TYPE-UNSUPPORTED，SLICE-02）→ over-aligned 按值（E-ABI-TYPE-UNSUPPORTED，ABI-LAYOUT-05）。message 带 parameter/result 下标与规则 ID。
- `verified_module_ir_v2.rs`（300 → 248 行）：导出循环改为 `if exp.is_public && !exp.is_hidden { check_export_surface(&module.local_type_table, exp)?; }`，删除本地符号检查内联块。
- `linker/abi_boundary.rs`（251 → 166 行）：三个本地谓词删除，改调 `TypeTable` 的共享方法；导入侧行为不变。

## 3. 测试与红绿

新增 `tests/abi_export_surface.rs`（292 行，8 项，utiny-compiler 包）：

1. Map+Chan 参数 → E-ABI-HANDLE-ESCAPE（ABI-BOUND-10，parameter 0）
2. closure 结果 → E-ABI-HANDLE-ESCAPE（result 0）
3. Slice 参数 → E-ABI-TYPE-UNSUPPORTED（SLICE-02）
4. TaggedEnum 结果 → E-ABI-TYPE-UNSUPPORTED（ABI-LAYOUT-07）
5. 双结果 → E-ABI-TYPE-UNSUPPORTED（ABI-CC-06、multi-value）
6. Struct{Map} 参数 → E-ABI-HANDLE-ESCAPE
7. 指针到标量 + String 按值、hidden Map、private Map 通过
8. over-aligned Struct（2×i64，size 16，align 16）参数 → E-ABI-TYPE-UNSUPPORTED（ABI-LAYOUT-05、align 16 > 8）

红态：临时在 `check_export_surface` 开头插入 `UTINY_ABI_RED` 环境钩子直接 `return Ok(())`，`cargo test -p utiny-compiler --test abi_export_surface` → 1 passed / 7 failed（仅豁免用例 7 通过），日志 /tmp/utiny-p31u-red.log。删除钩子（`grep -rn UTINY_ABI_RED crates tests` 零命中）后重跑 → 8 passed / 0 failed，/tmp/utiny-p31u-green.log。

首轮曾 7 passed / 1 failed：用例 7 最初用 pointer-to-Map 期望通过，但既有导入侧谓词刻意跟进 Pointer 目标（注释：指针指向的句柄在对方内存里仍是句柄），导出侧镜像同一语义；改为 pointer-to-scalar（Pointer{target: i64, allow_arithmetic: true}）后 8/8 绿。这条差异是本次把谓词抽成共享实现后暴露的，不是新行为。

## 4. 既有夹具的分层修正

类型面拒绝前移到模块验证后，两个既有测试的“假模块”在 `build_module` 的 verify 处就 panic，到不了原来的 header/manifest 断言：

- `tests/abi_header.rs` 05/06/07：新增 `expect_verify_code(table, specs, code)`，对 `build_module_raw` 的结果跑 `verify_module_ir_v2` 断言错误码与消息；slice、map/closure、multi-value 子例改走它。header 层的 aggregate `E-ABI-CC-UNSUPPORTED` 与 `abi_dup` 冲突子例仍走 header。closure 断言由 contains("closure") 改为 contains("runtime handle")（新消息措辞）。10/10 绿。
- `tests/abi_manifest.rs` 04：把 `build_module` 拆成 `build_module_raw`（返回 ModuleIrV2）与 `build_module`（verify 后返回 VerifiedModuleIrV2）；测试 04 改为对 raw 模块跑 verify 并断言 `E-ABI-TYPE-UNSUPPORTED`。4/4 绿。

相邻 ABI 电池 16 个测试二进制全绿（/tmp/utiny-p31u-battery3.log，BATTERY_RC=0）：abi_boundary 6、abi_symbol_names 5、abi_header 10、abi_manifest 4、abi_layout05_overaligned 2、abi_bound_01 3、abi_symbol_collision 4、abi_export_cc05 3、abi_export_surface 8、abi_header_cli 10、abi_dump_cli 5、abi_cc_differential 6、abi_cc07_varargs 4、native_p31j_abi_coerce 4、native_p31e_extern_aggregates 5、abi_cc12_parallel_determinism 3。

## 4b. 全量回归：C++ 链接名按 hidden 处理

首轮全量在 32 个测试二进制后中止（RC=101）：`tests/cpp20_frontend.rs` 三项失败，`tests/cpp20_frontend.rs:111` 的 build 报

```
[E-ABI-TYPE-UNSUPPORTED] link: public export "_Z9find_evenRKN3std15vector_3cint_3eE" result 0 is a tagged enum returned by value (ABI-LAYOUT-07)
```

根因是 cpp20 前端把每个自由函数都以 `is_public: true, is_hidden: false` 导出（`crates/utiny-frontend-cpp/src/lower/lowerer.rs` 的 `register_functions`），导出的符号是 Itanium 修饰名（`_Z...`）。这些函数并不是 C ABI 入口，P3.1u 的类型面校验因此在一个本不该出现在 C ABI 面的导出上触发。

修复：`register_functions` 按 C++ 链接判定可见性——`c_linkage = mangled == "main" || !mangled.starts_with("_Z")`，`is_hidden: !c_linkage`。语义：只有 `extern "C"`（未修饰）与 `main` 属于 `utiny.abi.v1` 导出面；C++ 修饰名导出标 hidden 后不进 header/manifest/wrapper、不参与类型面校验，但模块间链接不受影响（`build_symbol_map` 不看 `is_hidden`，P3.1r 已确立）。

验证：`cargo test --locked -p utiny-compiler --test cpp20_frontend` 12 passed / 0 failed（/tmp/utiny-p31u-cpp.log）。

## 4c. 夹具分层修正：polyglot_ir_v2 与 v03_m3_modules_linker

第二次全量在 80 个结果块后中止（RC=101）：`tests/polyglot_ir_v2.rs:1157` 的 `verify mod_a` panic，

```
[E-ABI-TYPE-UNSUPPORTED] link: public export "make_some" result 0 is a tagged enum returned by value (ABI-LAYOUT-07)
```

该夹具（`test_ir_v2_extended_builtins_and_linker_relocation`）用 `make_some` 只是为了携带 tagged enum 穿过链接器做重定位，并不承诺 C ABI 导出；按 P3.1m 的既有语义把它标为 `is_hidden: true`（附注释），模块间链接不受影响。

主动扫描其余夹具后发现 `tests/v03_m3_modules_linker.rs:831` 的 `sig_carrier` 导出同样携带 slice/closure/map/interface/chan（该测试用全类型载体验证重定位），一并标 `is_hidden: true`。修复后 `polyglot_ir_v2` 7 passed、`v03_m3_modules_linker` 4 passed。

其余含句柄类型的测试文件（`native_m1_spi_toolchain`、`native_m2_c_llvm_ir`）导出只有 `main`；`abi_boundary`/`abi_manifest`/`abi_bound_01`/`abi_layout05_overaligned` 等 ABI 测试的公开导出均为标量或结构体，已在相邻电池中验证。

## 5. 门禁

- cargo fmt --all -- --check：FMT=0（先跑 cargo fmt --all）
- cargo clippy --locked --workspace --all-targets -- -D warnings：CLIPPY=0（/tmp/utiny-p31u-clippy2.log，cpp20 修复后重跑）
- tests/crate_file_layout 2 passed、tests/frontend_crate_layout 6 passed（/tmp/utiny-p31u-layout3.log）；新文件 118/170 行与改后 248/166 行均 ≤300
- 全量：112 结果块 / 724 passed / 0 failed / 1 ignored，RC=0（/tmp/utiny-p31u-full3.log）

## 6. 边界（未覆盖项）

- BOUND-06（借用指针/栈对象逃逸）与 BOUND-09（分配器混用）仍是 TODO；本包只落 BOUND-10 导出方向（导入方向在 `tests/abi_boundary.rs`）。
- 浮点寄存器类聚合（HFA/SSE）按值导出仍在 codegen 的 `E-ABI-CC-UNSUPPORTED` 拒绝，模块验证期不预检；与 P3.1j 的“暂不实现、只拒绝”一致。
- 异常/panic 跨边界（E-ABI-UNWIND-UNSUPPORTED）仍无静态判定。
- 变参由 C 前端在 lowering/装配期拒绝（P3.1q），导出面不重复检查。
- `ProgramIrV2` 整程序路径的 exports 来自 linker（P3.1r），模块验证的这条规则不覆盖整程序前端直接构造的 ProgramIrV2。

## 7. 作废留痕

旧口径作废：「导出侧只需要在模块验证里检查符号名与 over-aligned，其余类型面约束可以在 header/manifest/codegen 阶段兜底」。作废原因：这些阶段晚于 check，诊断阶段与 SPEC §9 不符；同一形状在导入侧被链接器拒绝、导出侧却通过，两侧不对称。现统一在模块验证期执行，谓词与导入侧共享同一实现。

## 8. DAG 位置

Phase 3（utiny.abi.v1）→ P3.1 边界校验面。P3.1u 关闭 BOUND-10 的导出方向，并把 SLICE-02 / ABI-LAYOUT-07 / ABI-CC-06 / ABI-LAYOUT-05 的执行点提前到 check。后续仍余 BOUND-06/09 负例、ABI-VER-01..07 矩阵、TEST-ABI-EXPLAIN、ABI-SYM-06 codegen 面的双 span 补全。
