# ADR-018 P3.1i：ABI-CC-02 自动差分（declare / call 的 ABI 必需属性集合）

日期：2026-12-08
分支：refactor/driver-process-launcher（基线 HEAD 28afe5d）
规格：SPEC-ABI-001 draft.5 §4.6 / §10（TEST-ABI-CC-02）、AC-ABI-02

## 为什么

P3.1b 已让 utiny 在 native 签名上发射 signext/zeroext，P3.1e 补齐了 sret/byval；但此前只有手写断言（`tests/native_p31b_abi_cc_attrs.rs` 用 `contains` 检查固定字符串，`tests/native_p31e_extern_aggregates.rs` 检查 sret/byval 文本）。SPEC-ABI-001 §10 的 TEST-ABI-CC-02 要求的是自动差分：以 clang `-S -emit-llvm -O0` 为基准，比较 `define`/`declare`/call site 的 ABI 必需属性集合，而不是逐条手写期望。手写断言会在实现漂移时静默失效；差分把判断权交给真实的 C 编译器。

## 做了什么

新增 `tests/abi_cc_differential.rs`（约 470 行，3 个测试）：

1. `test_abi_cc_02_x86_64_attribute_sets_match_clang`
2. `test_abi_cc_02_aarch64_attribute_sets_match_clang`
3. `test_abi_cc_02_comparator_reports_a_removed_extension`（比较器自检）

- **参考侧**：写 `ext.c`，声明并调用 7 个 extern：`signed char`/`unsigned char`/`short`/`unsigned short`/`_Bool`/`int` 各一，外加 24 字节 `struct S24`（3 个 `long`）按值进出。用 `clang -target <triple> -S -emit-llvm -O0` 生成 LLVM IR，两个支持目标各跑一次。
- **被测侧**：手工构造 `minilang/0.1` 的 `ModuleIrV2`，`imports` 为同 7 个符号（`TypeTable::new_v2` 的 i8/u8/i16/u16/bool/i32 + `push_raw` 的 24/8 结构），`run` 依次 `ConstInt`/`ConstBool`/`MakeStruct` → `CallExtern` → `Drop`，经 `verify_module_ir_v2` 后 `emit_module`，`CodegenOptions.target_triple` 设为同一 triple。声明与调用点由 `abi_cc` + `abi_aggregate::extern_sig` 生成，与真实 native 链路同一段代码。
- **比较器**：逐行解析 `define`/`declare`/`call`，取函数名、返回段、参数段；参数按括号深度切分（sret/byval 的类型括号里有逗号）。只保留 ABI 必需属性：`signext`、`zeroext`、`sret`、`byval`、`align N`。`sret(%struct.S24)` 与 `sret({i64, i64, i64})` 归一为 `sret`（类型不同不是 ABI 差异），`noundef`/`noalias`/`writable`/`dead_on_unwind`/`dso_local` 一律忽略。按符号比较 declare 的返回/逐参集合与全部 call site。
- **比较器自检**：第三个测试先确认基线相等，再从 `declare signext i8 @utiny_ext_i8` 删掉 `signext`，要求差分报出该符号。没有这条，比较器退化成恒真断言也不会被发现。

为什么只比 extern 边界：utiny 自定义函数走内部约定（`emit_llvm_ir_text` 对函数自身的定义不套 C ABI），`utiny.abi.v1` 只在导入/导出边界生效。所以参考侧与测试侧都取“被调用的外部声明”，这也是混编时真正会崩的地方。

## 红 → 绿

红不是编译失败，而是把发射器改坏后的真实差分失败：把 `crates/utiny-backend/src/codegen/abi_cc.rs::ext_attr` 临时改成恒 `None`（`if true { return None; }`），跑测试得到 **0 passed / 3 failed**：

    ABI-CC-02 differential for x86_64-unknown-linux-gnu failed:
    declare of utiny_ext_b for x86_64-unknown-linux-gnu: clang/utiny (Some(Sig { ret: ["zeroext"], params: [["zeroext"]] }), Some(Sig { ret: [], params: [[]] }))
    declare of utiny_ext_i8 for x86_64-unknown-linux-gnu: clang/utiny (Some(Sig { ret: ["signext"], params: [["signext"]] }), Some(Sig { ret: [], params: [[]] }))
    ...
    call site of utiny_ext_u16 for aarch64-apple-darwin: clang/utiny (Some([Sig { ret: ["zeroext"], params: [["zeroext"]] }]), Some([Sig { ret: [], params: [[]] }]))

完整日志 `/tmp/utiny-p31i-red-full.txt`（两目标各 6 个标量符号的 declare+call 全部报出；s24 的 sret/byval 不受此次变异影响，符合预期——它们来自 `abi_aggregate` 而非 `ext_attr`）。随后 `git checkout -- crates/utiny-backend/src/codegen/abi_cc.rs` 恢复，工作树无残留。

绿：`cargo test --locked -p utiny-compiler --test abi_cc_differential` → **3 passed, 0 failed**（两目标基线相等 + 变异被捕获）。基线相等记录的属性值：i8/i16 有符号 `signext`、u8/u16 与 `_Bool` `zeroext`；x86_64 的 24 字节参数 `byval ... align 8`，aarch64 为裸 `ptr`；返回 24 字节结构两目标都是隐藏 `sret ... align 8` 且被调返回 `void`。这与 P3.1b/P3.1e 的实测和 clang 基线文档一致。

## 测试自身的一处竞态

首版把临时目录定为 `utiny-abi-cc-{triple}-{pid}`，而 `test_abi_cc_02_x86_64_...` 与比较器自检 `test_abi_cc_02_comparator_...` 都会对同一 triple 取同一目录：并行执行时后者的 `remove_dir_all` 会删掉前者正在写入的目录，于是出现 `read clang ir: Os { code: 2, ... }`，而单独跑该目标又全绿。修复是在目录名里加入进程内 AtomicUsize 序号（每次 `Scratch::new` 唯一）。这类“单跑绿、并行红”的失败必须定位到共享临时路径，不能靠重跑掩盖。

## 聚焦与门禁

- 聚焦：`abi_cc_differential` 3、`native_p31b_abi_cc_attrs` 3、`native_p31e_extern_aggregates` 3、`abi_header` 10、`abi_boundary` 10、`native_m4_cli_target` 12。
- 全量（2026-12-08 01:25:50–01:42:41，HEAD 28afe5d + 本轮改动）：`cargo test --locked --workspace --all-targets` exit 0，**102 结果块 / 680 passed / 0 failed / 1 ignored**（`/tmp/utiny-p31i-full.log`）；`cargo fmt --all -- --check` exit 0；`cargo clippy --locked --workspace --all-targets -- -D warnings` exit 0；`crate_file_layout` 2 passed；`frontend_crate_layout` 6 passed；`bash scripts/self-check.sh` PASS。

## 边界（未覆盖项）

- 只比 extern 边界；utiny 自身函数的 define 仍用内部约定，不与 clang 的 sret/byval 对齐，这是 v1 的既定范围。
- 结构体字段类型被擦除，`{i64,i64,i64}` 与 `%struct.S24` 视为同一布局；布局本身由 P3.1g 的 `_Static_assert` 差分负责。
- 未覆盖：8 字节与 16 字节聚合的 coerce/寄存器分类、HFA、over-aligned、位域、变参、函数指针参数、返回多值（ABI-CC-06 已单独拒绝）。
- 解析器在测试内，不是产品级 IR 解析器；只认本轮 fixture 的形状。
- clang 缺席时两个基线测试打印跳过并放行（与 P3.1g 同一约定），CI 必须保证 clang 存在。
- `noundef` 等 ABI 中性属性不比较；若 clang 版本对必需属性集合有变，差分才会失败，这是期望行为。

## DAG 位置

Phase 3 P3.1 的第九块：TEST-ABI-CC-02 从 TODO 变为已实现。剩余 P3.1 项：ABI-CC-05 互调（sret 结构跨 clang 产物真实调用）、ABI-CC-07 变参码、ABI-CC-12 并行属性字节一致、ABI-SYM-01/02、ABI-SYM-04 的 `nm` 断言、BOUND 正负例；manifest schema v2 仍等 §15 DECISION-2 的 M0 决策。
